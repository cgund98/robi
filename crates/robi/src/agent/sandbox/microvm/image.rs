//! The image a VM boots: a registry reference, or a local archive imported into
//! microsandbox's own cache.
//!
//! A workspace names an archive with `image_archive` in the `[microvm]` table of
//! `.robi/sandbox.toml`: a `docker save` tarball or an OCI-layout archive. Robi
//! never reads the host Docker daemon. The archive is imported under a tag
//! derived from its content, `robi-local/w<workspace>:<sha256 prefix>`, so a
//! rebuilt archive gets a new tag, changes the VM's identity, and reboots it on
//! the next call, while an unchanged one costs a `stat`.
//!
//! [`resolve`] is the part that needs no VM: canonical path, refusals, digest.
//! [`ensure_loaded`] names the SDK, the third file that does (with `mod.rs` and
//! `spec.rs`).
//!
//! **The path is a boundary, the contents are not.** The agent is root in the
//! guest whatever the image is, so an image cannot widen a host boundary. But
//! the archive is read on the host and its bytes become the guest's filesystem,
//! so the path goes through the same protected-tree list as the share table.

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::agent::sandbox::container::config::MicroVmImage;
use crate::agent::sandbox::profile::credential_dirs;

use super::disk::{self, Layout};
use super::policy;
use super::shares::{Protected, Refusal};

/// The repository every imported archive is tagged under, before the scope.
const LOCAL_REPOSITORY: &str = "robi-local/w";

/// Hex characters of the archive's SHA-256 kept in its tag.
const TAG_DIGEST_LEN: usize = 16;

/// What one boot uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootImage {
    /// A registry reference, pulled when it is not cached.
    Pull(String),
    /// A host archive, imported under `tag` before the boot. The VM boots the
    /// tag and never pulls.
    Archive {
        path: PathBuf,
        digest: String,
        tag: String,
    },
}

impl BootImage {
    /// What `SandboxBuilder::image` receives. Never a host path.
    pub fn reference(&self) -> &str {
        match self {
            BootImage::Pull(reference) => reference,
            BootImage::Archive { tag, .. } => tag,
        }
    }

    /// Whether a registry may be contacted for it.
    pub fn may_pull(&self) -> bool {
        matches!(self, BootImage::Pull(_))
    }
}

/// The configured image to what this boot uses. Blocking: canonicalises, and
/// hashes an archive the digest cache has not seen in this exact state.
pub fn resolve(
    image: &MicroVmImage,
    main: &Path,
    protected: &Protected,
    layout: &Layout,
) -> Result<BootImage, Refusal> {
    let archive = match image {
        MicroVmImage::Archive(path) => path,
        other => {
            let reference = other.reference().unwrap_or_default();
            policy::check_image(reference)?;
            return Ok(BootImage::Pull(reference.to_owned()));
        }
    };
    let path = archive
        .canonicalize()
        .map_err(|err| Refusal::ImageArchive {
            path: archive.clone(),
            reason: err.to_string(),
        })?;
    let meta = std::fs::metadata(&path).map_err(|err| Refusal::ImageArchive {
        path: path.clone(),
        reason: err.to_string(),
    })?;
    if !meta.is_file() {
        // A directory would be bound as the guest's root filesystem.
        return Err(Refusal::ImageArchive {
            path,
            reason: "it is not a regular file".to_owned(),
        });
    }
    check_location(&path, protected)?;
    let digest = digest(layout, &path, &meta).map_err(|err| Refusal::ImageArchive {
        path: path.clone(),
        reason: err.to_string(),
    })?;
    let tag = local_tag(main, &digest);
    Ok(BootImage::Archive { path, digest, tag })
}

/// Refuses an archive inside a tree the share table also refuses: the
/// credential directories, Robi's data, and the microVM's own state. Its bytes
/// would become the guest's filesystem.
fn check_location(path: &Path, protected: &Protected) -> Result<(), Refusal> {
    let mut trees = credential_dirs(&protected.home);
    trees.push(protected.microvm_state.clone());
    for tree in trees {
        let tree = tree.canonicalize().unwrap_or(tree);
        if path.starts_with(&tree) {
            return Err(Refusal::ImageArchiveProtected {
                path: path.to_path_buf(),
                tree,
            });
        }
    }
    Ok(())
}

/// `robi-local/w<workspace scope>:<digest prefix>`.
pub fn local_tag(main: &Path, digest: &str) -> String {
    let short = &digest[..digest.len().min(TAG_DIGEST_LEN)];
    format!("{}:{short}", local_repository(main))
}

/// `robi-local/w<workspace scope>`: every tag this workspace's imports used.
fn local_repository(main: &Path) -> String {
    format!("{LOCAL_REPOSITORY}{}", disk::workspace_scope(main))
}

/// Whether `reference`, as microsandbox reports it, is `tag`. The cache may
/// report a normalised form with a registry host in front.
fn same_reference(reference: &str, tag: &str) -> bool {
    reference == tag || reference.ends_with(&format!("/{tag}"))
}

/// Whether `reference` is an earlier import of this workspace, not `tag`.
fn stale_local(reference: &str, main: &Path, tag: &str) -> bool {
    let repository = format!("{}:", local_repository(main));
    let ours = reference.starts_with(&repository) || reference.contains(&format!("/{repository}"));
    ours && !same_reference(reference, tag)
}

/// The host architecture as an OCI platform names it.
fn host_architecture() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "amd64",
        other => other,
    }
}

// ---------------------------------------------------------------------------
// The digest cache
// ---------------------------------------------------------------------------

/// `~/.robi/microvm/images.json`: the archive's SHA-256 by canonical path, kept
/// while its size, mtime, and inode are unchanged. A multi-gigabyte archive is
/// hashed once per change, not once per call.
#[derive(Debug, Default, Serialize, Deserialize)]
struct DigestCache {
    #[serde(default)]
    archives: BTreeMap<String, Fingerprinted>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Fingerprinted {
    #[serde(flatten)]
    fingerprint: Fingerprint,
    sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Fingerprint {
    size: u64,
    mtime_ns: u64,
    inode: u64,
}

impl Fingerprint {
    fn of(meta: &std::fs::Metadata) -> Self {
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|since| u64::try_from(since.as_nanos()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        Self {
            size: meta.len(),
            mtime_ns,
            inode: inode(meta),
        }
    }
}

#[cfg(unix)]
fn inode(meta: &std::fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::ino(meta)
}

#[cfg(not(unix))]
fn inode(_meta: &std::fs::Metadata) -> u64 {
    0
}

fn cache_path(layout: &Layout) -> PathBuf {
    layout.root().join("images.json")
}

/// The archive's SHA-256, from the cache when its fingerprint matches.
fn digest(layout: &Layout, path: &Path, meta: &std::fs::Metadata) -> io::Result<String> {
    let key = path.to_string_lossy().into_owned();
    let fingerprint = Fingerprint::of(meta);
    let mut cache = read_cache(layout);
    if let Some(hit) = cache.archives.get(&key) {
        if hit.fingerprint == fingerprint {
            return Ok(hit.sha256.clone());
        }
    }
    let started = std::time::Instant::now();
    let sha256 = hash_file(path)?;
    tracing::info!(
        archive = %path.display(),
        bytes = meta.len(),
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "hashed a microvm image archive (its size, mtime, or inode changed)"
    );
    // Hashing took time: if the file changed meanwhile, do not record a digest
    // under a fingerprint it does not belong to.
    if Fingerprint::of(&std::fs::metadata(path)?) == fingerprint {
        cache.archives.insert(
            key,
            Fingerprinted {
                fingerprint,
                sha256: sha256.clone(),
            },
        );
        // A cache that cannot be written only costs a hash next time.
        let _ = write_cache(layout, &cache);
    }
    Ok(sha256)
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// A missing or unreadable cache is an empty one.
fn read_cache(layout: &Layout) -> DigestCache {
    std::fs::read(cache_path(layout))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Written beside, then renamed over, so a concurrent reader never sees half.
fn write_cache(layout: &Layout, cache: &DigestCache) -> io::Result<()> {
    disk::private_dir(layout.root())?;
    let path = cache_path(layout);
    let partial = path.with_extension(format!("json.{}", std::process::id()));
    std::fs::write(&partial, serde_json::to_vec_pretty(cache)?)?;
    std::fs::rename(&partial, &path)
}

// ---------------------------------------------------------------------------
// The import (names the SDK)
// ---------------------------------------------------------------------------

/// Imports an archive into microsandbox's cache when its tag is not there yet.
/// Returns the notice for the tool result when it imported one. A `Pull` image
/// needs nothing here.
///
/// The SDK must already point at Robi's `MSB_HOME` (`init_sdk`).
pub async fn ensure_loaded(boot: &BootImage, main: &Path) -> Result<Option<String>, String> {
    let BootImage::Archive { path, digest, tag } = boot else {
        return Ok(None);
    };
    if microsandbox::Image::get(tag).await.is_ok() {
        tracing::debug!(%tag, "microvm image archive already imported");
        return Ok(None);
    }
    let started = std::time::Instant::now();
    let bytes = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    tracing::info!(archive = %path.display(), bytes, %tag, "importing a microvm image archive");
    let loaded = microsandbox::Image::load(path, vec![tag.clone()])
        .await
        .map_err(|err| {
            format!(
                "could not import the image archive {}: {err}",
                path.display()
            )
        })?;
    tracing::info!(
        %tag,
        bytes,
        references = loaded.len(),
        elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "imported a microvm image archive"
    );

    // The archive's own `RepoTags` were registered too. Untag them: an archive
    // tagged `robi/agent-docker:1` would otherwise replace the image every other
    // workspace boots. `force` untags while a running VM keeps its backing.
    for handle in &loaded {
        if !same_reference(handle.reference(), tag) {
            if let Err(err) = microsandbox::Image::remove(handle.reference(), true).await {
                tracing::warn!(reference = handle.reference(), %err, "could not untag an archive's own tag");
            }
        }
    }

    let ours = microsandbox::Image::get(tag).await.map_err(|err| {
        format!(
            "the image archive {} imported, but {tag} is missing: {err}",
            path.display()
        )
    })?;
    if let Some(arch) = ours.architecture() {
        if arch != host_architecture() {
            let _ = microsandbox::Image::remove(tag, true).await;
            return Err(format!(
                "the image archive {} is built for {arch}, and this machine runs {}. Rebuild it with \
                 `docker build --platform linux/{}` and save it again",
                path.display(),
                host_architecture(),
                host_architecture(),
            ));
        }
    }

    // Drop this workspace's earlier imports. Never `Image::prune`: it removes
    // every image no VM is using right now, the pulled default included.
    if let Ok(images) = microsandbox::Image::list().await {
        for handle in images {
            if stale_local(handle.reference(), main, tag) {
                if let Err(err) = microsandbox::Image::remove(handle.reference(), true).await {
                    tracing::warn!(reference = handle.reference(), %err, "could not remove an earlier import");
                }
            }
        }
    }

    let short = &digest[..digest.len().min(12)];
    Ok(Some(format!(
        "Imported {} (sha256 {short}) as the microVM image.",
        path.display()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::sandbox::masks::testing::scratch_dir;

    struct Fixture {
        root: PathBuf,
        layout: Layout,
        protected: Protected,
        main: PathBuf,
    }

    fn fixture(name: &str) -> Fixture {
        let root = scratch_dir(name).canonicalize().unwrap();
        let home = root.join("home");
        let state = home.join(".robi").join("microvm");
        std::fs::create_dir_all(&state).unwrap();
        let main = root.join("repo");
        std::fs::create_dir_all(&main).unwrap();
        Fixture {
            layout: Layout::at(state.clone()),
            protected: Protected {
                home,
                microvm_state: state,
            },
            main,
            root,
        }
    }

    fn archive(fx: &Fixture, image: &MicroVmImage) -> Result<BootImage, Refusal> {
        resolve(image, &fx.main, &fx.protected, &fx.layout)
    }

    #[test]
    fn a_reference_is_pulled_and_the_default_is_the_docker_image() {
        let fx = fixture("image-ref");
        assert_eq!(
            archive(&fx, &MicroVmImage::Default).unwrap(),
            BootImage::Pull("robi/agent-docker:1".to_owned())
        );
        let boot = archive(&fx, &MicroVmImage::Reference("acme/agent:3".to_owned())).unwrap();
        assert_eq!(boot.reference(), "acme/agent:3");
        assert!(boot.may_pull());
        assert_eq!(
            archive(&fx, &MicroVmImage::Reference("/".to_owned())),
            Err(Refusal::ImagePath("/".to_owned()))
        );
    }

    #[test]
    fn an_archive_boots_by_a_content_tag_and_never_pulls() {
        let fx = fixture("image-archive");
        let path = fx.main.join("agent.tar");
        std::fs::write(&path, b"one").unwrap();
        let boot = archive(&fx, &MicroVmImage::Archive(path.clone())).unwrap();
        let BootImage::Archive { tag, digest, .. } = &boot else {
            panic!("{boot:?}");
        };
        assert_eq!(digest, &hash_file(&path).unwrap());
        assert_eq!(tag, &local_tag(&fx.main, digest));
        assert!(tag.starts_with("robi-local/w"));
        assert!(!boot.may_pull());
        assert!(!crate::domain::settings::keys::looks_like_host_path(
            boot.reference()
        ));

        // Rebuilt: a new tag, so a new identity and a reboot.
        std::fs::write(&path, b"two").unwrap();
        let rebuilt = archive(&fx, &MicroVmImage::Archive(path)).unwrap();
        assert_ne!(boot.reference(), rebuilt.reference());
    }

    #[test]
    fn a_touched_archive_keeps_its_tag() {
        let fx = fixture("image-touch");
        let path = fx.main.join("agent.tar");
        std::fs::write(&path, b"same").unwrap();
        let first = archive(&fx, &MicroVmImage::Archive(path.clone())).unwrap();
        // Same bytes, new mtime: a cache miss that hashes to the same tag.
        std::fs::write(&path, b"same").unwrap();
        let second = archive(&fx, &MicroVmImage::Archive(path)).unwrap();
        assert_eq!(first.reference(), second.reference());
    }

    #[test]
    fn the_digest_cache_is_used_while_the_fingerprint_holds() {
        let fx = fixture("image-cache");
        let path = fx.main.join("agent.tar");
        std::fs::write(&path, b"bytes").unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        let real = digest(&fx.layout, &path, &meta).unwrap();

        // Plant a different digest under the same fingerprint: a hit returns it.
        let mut cache = read_cache(&fx.layout);
        let key = path.to_string_lossy().into_owned();
        cache.archives.get_mut(&key).unwrap().sha256 = "planted".to_owned();
        write_cache(&fx.layout, &cache).unwrap();
        assert_eq!(digest(&fx.layout, &path, &meta).unwrap(), "planted");

        // A different size misses and hashes again.
        std::fs::write(&path, b"longer bytes").unwrap();
        let meta = std::fs::metadata(&path).unwrap();
        assert_ne!(digest(&fx.layout, &path, &meta).unwrap(), "planted");
        assert_ne!(digest(&fx.layout, &path, &meta).unwrap(), real);
    }

    #[test]
    fn a_directory_or_a_missing_file_is_refused() {
        let fx = fixture("image-dir");
        let dir = fx.main.join("rootfs");
        std::fs::create_dir_all(&dir).unwrap();
        assert!(matches!(
            archive(&fx, &MicroVmImage::Archive(dir)),
            Err(Refusal::ImageArchive { .. })
        ));
        assert!(matches!(
            archive(&fx, &MicroVmImage::Archive(fx.main.join("missing.tar"))),
            Err(Refusal::ImageArchive { .. })
        ));
    }

    #[test]
    fn an_archive_in_a_protected_tree_is_refused_through_a_link() {
        let fx = fixture("image-protected");
        let ssh = fx.protected.home.join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        std::fs::write(ssh.join("backup.tar"), b"keys").unwrap();
        std::fs::write(fx.protected.microvm_state.join("x.tar"), b"state").unwrap();

        let link = fx.main.join("agent.tar");
        #[cfg(unix)]
        std::os::unix::fs::symlink(ssh.join("backup.tar"), &link).unwrap();
        #[cfg(unix)]
        assert!(matches!(
            archive(&fx, &MicroVmImage::Archive(link)),
            Err(Refusal::ImageArchiveProtected { .. })
        ));
        assert!(matches!(
            archive(
                &fx,
                &MicroVmImage::Archive(fx.protected.microvm_state.join("x.tar"))
            ),
            Err(Refusal::ImageArchiveProtected { .. })
        ));

        // Elsewhere under home is fine: a team may keep images in ~/images.
        let images = fx.protected.home.join("images");
        std::fs::create_dir_all(&images).unwrap();
        std::fs::write(images.join("agent.tar"), b"ok").unwrap();
        assert!(archive(&fx, &MicroVmImage::Archive(images.join("agent.tar"))).is_ok());
        let _ = std::fs::remove_dir_all(&fx.root);
    }

    #[test]
    fn only_this_workspaces_other_imports_are_stale() {
        let main = Path::new("/repo/a");
        let tag = local_tag(main, "aaaaaaaaaaaaaaaaaaaa");
        let older = local_tag(main, "bbbbbbbbbbbbbbbbbbbb");
        let other_workspace = local_tag(Path::new("/repo/b"), "bbbbbbbbbbbbbbbbbbbb");
        assert!(stale_local(&older, main, &tag));
        assert!(stale_local(&format!("docker.io/{older}"), main, &tag));
        assert!(!stale_local(&tag, main, &tag));
        assert!(!stale_local(&format!("docker.io/{tag}"), main, &tag));
        assert!(!stale_local(&other_workspace, main, &tag));
        assert!(!stale_local("robi/agent-docker:1", main, &tag));
    }

    #[test]
    fn the_host_architecture_uses_oci_names() {
        assert!(
            matches!(host_architecture(), "arm64" | "amd64") || !host_architecture().is_empty()
        );
        if cfg!(target_arch = "aarch64") {
            assert_eq!(host_architecture(), "arm64");
        }
    }
}
