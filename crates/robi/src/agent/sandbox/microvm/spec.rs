//! Share table + policy + config → a microsandbox builder.
//!
//! One of two files that name the SDK (the other is `mod.rs`). The inputs are
//! all plain Robi types, so everything that decides *what* the VM may touch has
//! already happened, and is tested, before this file runs.
//!
//! The builder never copies the host environment. The guest's environment is
//! the image's own `ENV` (microsandbox makes it the base), overridden by the
//! variables named here, and the `[env]` of `sandbox.toml` has already gone
//! through the same secret filter the container uses.

use std::path::Path;

use microsandbox::sandbox::{
    DiskImageFormat, HostPermissions, NetworkPolicy, PullPolicy, SandboxBuilder,
};

use crate::agent::sandbox::container::config::Config;

use super::disk::Disk;
use super::policy::{Denied, Egress, Policy};
use super::shares::{ShareMode, ShareTable};

/// Where the agent's `HOME` is: the per-session disk.
pub const GUEST_HOME: &str = "/root";

/// Everything one boot is made from.
pub struct Spec<'a> {
    pub name: &'a str,
    /// A registry reference or an imported archive's tag. Never a host path.
    pub image: &'a str,
    /// `false` for an imported archive: its tag must already be cached, and a
    /// registry is never asked for a name a workspace chose.
    pub may_pull: bool,
    pub shares: &'a ShareTable,
    pub policy: Policy,
    pub config: &'a Config,
    pub docker_disk: &'a Path,
    pub home_disk: &'a Path,
}

/// The guest's environment on top of the image's `ENV`. Never the host's.
///
/// `PATH` is deliberately absent: the image knows where it installed its tools
/// (`/opt/node24/bin`, `/usr/local/cargo/bin`, …), and a fixed value here would
/// hide every one of them. The scripts Robi runs itself (`dockerd`, the quiesce)
/// add the system directories they need. `[env]` may still set `PATH`.
pub fn guest_env(config: &Config) -> Vec<(String, String)> {
    let mut env = vec![
        ("HOME".to_owned(), GUEST_HOME.to_owned()),
        ("USER".to_owned(), "root".to_owned()),
        ("LOGNAME".to_owned(), "root".to_owned()),
        ("TMPDIR".to_owned(), "/tmp".to_owned()),
        // Git must not read a user's config the guest does not have.
        ("GIT_CONFIG_GLOBAL".to_owned(), "/dev/null".to_owned()),
        ("GIT_CONFIG_SYSTEM".to_owned(), "/dev/null".to_owned()),
        ("LANG".to_owned(), "C.UTF-8".to_owned()),
    ];
    // `DOCKER_HOST` stays unset so the guest daemon's default socket is used, and
    // no host Docker config (registry credentials) is ever shared or copied.
    for (key, value) in &config.env {
        if let Some(slot) = env.iter_mut().find(|(name, _)| name == key) {
            slot.1 = value.clone();
        } else {
            env.push((key.clone(), value.clone()));
        }
    }
    env
}

/// The builder for one VM. Attached, never detached: the SDK then gives the
/// `msb` process a watchdog pipe, so the VM dies with Robi, `SIGKILL` included
/// (spike S7).
pub fn builder(spec: &Spec<'_>) -> Result<SandboxBuilder, String> {
    // `exec` refused this already; checked again because `image` turns a path
    // into a host export, and this is the last stop before it.
    super::policy::check_image(spec.image).map_err(|refusal| refusal.to_string())?;
    let mut builder = SandboxBuilder::new(spec.name)
        .image(spec.image)
        .pull_policy(if spec.may_pull {
            PullPolicy::IfMissing
        } else {
            PullPolicy::Never
        })
        .cpus(u8::try_from(spec.config.cpus).unwrap_or(u8::MAX))
        .memory(spec.config.memory_mb)
        .replace()
        .detached(false);

    for share in spec.shares.shares() {
        let source = share.source.clone();
        let read_only = share.mode == ShareMode::ReadOnly;
        builder = builder.volume(share.guest.to_string_lossy().into_owned(), move |mount| {
            // `Mirror` carries `chmod` and the executable bit to the host. The
            // default keeps modes in an overlay, which leaves `node_modules/.bin`
            // unrunnable on the host and commits scripts without the bit (S8).
            //
            // `nosuid` is not a hardening nicety here, it is what makes an ELF on
            // the share runnable. Since 0.7.16 the virtiofs passthrough backend
            // answers `EACCES` instead of `ENODATA` for the `security.capability`
            // xattr it hides, and `execve` reads that xattr to compute file
            // capabilities. Any error but `ENODATA` aborts the exec, so every
            // binary in `node_modules` fails with "permission denied" while a
            // script on the same mount runs, because a script's capabilities come
            // from its interpreter. On a `nosuid` mount the kernel skips that read
            // (`get_file_caps` returns early). microsandbox #2121.
            let mount = mount
                .bind(source)
                .host_permissions(HostPermissions::Mirror)
                .nosuid();
            if read_only {
                mount.readonly()
            } else {
                mount
            }
        });
    }

    // The VM's own disks. Never a share: overlayfs cannot use virtio-fs as its
    // upper directory, and a share would expose the layer store to other VMs.
    for (disk, path) in [
        (Disk::Docker, spec.docker_disk),
        (Disk::Home, spec.home_disk),
    ] {
        let path = path.to_path_buf();
        builder = builder.volume(disk.guest_path(), move |mount| {
            mount.disk(path).format(DiskImageFormat::Raw).fstype("ext4")
        });
    }

    builder = builder.envs(guest_env(spec.config));
    network(builder, spec.policy)
}

fn network(builder: SandboxBuilder, policy: Policy) -> Result<SandboxBuilder, String> {
    match policy.egress {
        // The device itself is removed, not just filtered.
        Egress::None => Ok(builder.disable_network()),
        Egress::Public => {
            let built = NetworkPolicy::builder()
                .default_deny()
                // The guest's resolver is the sandbox gateway, which
                // `Denied::Host` covers, so a deny-by-default policy has to
                // allow the DNS hop or every lookup answers NXDOMAIN. It gets
                // its own closure: `port(53)` sticks to the rule builder, and a
                // later rule committed in the same closure inherits it. Sharing
                // one closure ends with `allow_public()` meaning public on port
                // 53 only, and HTTPS fails with a reset while DNS still works.
                .egress(|rules| rules.udp().tcp().port(53).allow_host())
                .egress(|rules| {
                    // First match wins, so the denies come before the allow.
                    for group in policy.denied() {
                        match group {
                            Denied::Host => rules.deny_host(),
                            Denied::Loopback => rules.deny_loopback(),
                            Denied::Private => rules.deny_private(),
                            Denied::LinkLocal => rules.deny_link_local(),
                            Denied::Metadata => rules.deny_meta(),
                        };
                    }
                    rules.allow_public()
                })
                .build()
                .map_err(|err| format!("the network policy is invalid: {err:?}"))?;
            Ok(builder.network(|net| net.policy(built)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guest_environment_names_every_variable_and_never_the_hosts() {
        let env = guest_env(&Config::default());
        let names: Vec<&str> = env.iter().map(|(name, _)| name.as_str()).collect();
        assert!(names.contains(&"HOME"));
        // The image's PATH applies: a fixed one would hide its tools.
        assert!(!names.contains(&"PATH"));
        assert!(!names.contains(&"DOCKER_HOST"));
        for (name, _) in &env {
            assert!(
                !name.contains("KEY") && !name.contains("TOKEN") && !name.contains("SECRET"),
                "{name}"
            );
        }
    }

    #[test]
    fn project_env_adds_and_overrides() {
        let mut config = Config::default();
        config.env.insert("RUST_LOG".to_owned(), "debug".to_owned());
        config
            .env
            .insert("LANG".to_owned(), "en_GB.UTF-8".to_owned());
        let env = guest_env(&config);
        assert!(env.contains(&("RUST_LOG".to_owned(), "debug".to_owned())));
        let lang: Vec<_> = env.iter().filter(|(name, _)| name == "LANG").collect();
        assert_eq!(lang.len(), 1);
        assert_eq!(lang[0].1, "en_GB.UTF-8");
    }

    #[test]
    fn both_postures_build() {
        for egress in [Egress::None, Egress::Public] {
            let built = network(SandboxBuilder::new("t"), Policy { egress });
            assert!(built.is_ok(), "{egress:?}");
        }
    }
}
