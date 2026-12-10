//! The preflight: can this machine run a microVM, and is the runtime the one
//! Robi pinned?
//!
//! A refused preflight never falls back to `os` or to the host. It says what is
//! missing and names the setting to change, as the container preflight does.
//!
//! The runtime is two files, `msb` and `libkrunfw`, in `~/.robi/microvm/runtime/`,
//! put there by `make microvm-runtime` (development) or bundled with the app.
//! `runtime.sha256` beside them lists their digests, and the preflight checks the
//! files against it on every first use. Robi never calls
//! `microsandbox::setup::ensure_runtime()`, which downloads.
//!
//! `msb` inherits the environment of the process that spawns it, provider keys
//! included (spike S5). The SDK has no option to clear it, so Robi points the SDK
//! at a generated wrapper that runs the real `msb` under `env -i` with an
//! allowlist.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use thiserror::Error;

use super::disk::{Layout, MAX_MSB_HOME_BYTES};

const SETTING_HINT: &str = "Set sandbox_mechanism to os or container to run without it.";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PreflightError {
    #[error(
        "the microvm sandbox needs Apple silicon: Hypervisor.framework does not give an Intel \
         Mac the virtual machine it uses. {SETTING_HINT}"
    )]
    IntelMac,
    #[error("the microvm sandbox runs on macOS and Linux only. {SETTING_HINT}")]
    UnsupportedPlatform,
    #[error(
        "the microvm sandbox needs /dev/kvm, and it is missing or not accessible to this user. \
         Load the kvm module and add the user to the kvm group, or set sandbox_mechanism to os \
         or container"
    )]
    NoKvm,
    #[error(
        "the microvm runtime is not installed: {0} is missing. Run `make microvm-runtime`, or \
         install the app bundle. {SETTING_HINT}"
    )]
    RuntimeMissing(PathBuf),
    #[error(
        "the microvm runtime does not match runtime.sha256: {0} changed after it was installed. \
         Run `make microvm-runtime` to replace it. {SETTING_HINT}"
    )]
    HashMismatch(PathBuf),
    #[error(
        "the bundled msb does not carry the com.apple.security.hypervisor entitlement, so macOS \
         will not start a virtual machine with it. Reinstall the runtime. {SETTING_HINT}"
    )]
    NoEntitlement,
    #[error(
        "the microvm state directory {path} is {len} bytes long and must stay under {max}: \
         microsandbox derives a Unix socket path from it and the kernel limits that to 104 \
         bytes. Move the home directory or shorten the path. {SETTING_HINT}"
    )]
    HomeTooLong {
        path: PathBuf,
        len: usize,
        max: usize,
    },
    #[error("the microvm runtime could not be prepared: {0}")]
    Io(String),
}

/// What the preflight looks at, so it can be tested without a Mac or a KVM box.
#[derive(Debug, Clone)]
pub struct Probe {
    pub macos: bool,
    pub linux: bool,
    pub arm64: bool,
    pub kvm: bool,
}

impl Probe {
    pub fn host() -> Self {
        Self {
            macos: cfg!(target_os = "macos"),
            linux: cfg!(target_os = "linux"),
            arm64: cfg!(target_arch = "aarch64"),
            kvm: kvm_usable(),
        }
    }

    /// The platform half of the preflight.
    pub fn check_platform(&self) -> Result<(), PreflightError> {
        if self.macos {
            return if self.arm64 {
                Ok(())
            } else {
                Err(PreflightError::IntelMac)
            };
        }
        if self.linux {
            return if self.kvm {
                Ok(())
            } else {
                Err(PreflightError::NoKvm)
            };
        }
        Err(PreflightError::UnsupportedPlatform)
    }
}

fn kvm_usable() -> bool {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/kvm")
        .is_ok()
}

/// The runtime files the SDK is pointed at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runtime {
    /// The env-scrubbing wrapper, which is what the SDK spawns.
    pub msb: PathBuf,
    pub libkrunfw: PathBuf,
}

/// Checks the machine and the runtime. Blocking: it reads and hashes files and
/// may run `codesign`.
pub fn preflight(layout: &Layout, probe: &Probe) -> Result<Runtime, PreflightError> {
    probe.check_platform()?;
    let home = layout.msb_home();
    let len = home.as_os_str().len();
    if len > MAX_MSB_HOME_BYTES {
        return Err(PreflightError::HomeTooLong {
            path: home,
            len,
            max: MAX_MSB_HOME_BYTES,
        });
    }
    let dir = layout.runtime_dir();
    let real = dir.join("msb");
    if !real.is_file() {
        return Err(PreflightError::RuntimeMissing(real));
    }
    let fw = find_libkrunfw(&dir)
        .ok_or_else(|| PreflightError::RuntimeMissing(dir.join("libkrunfw")))?;
    verify_hashes(&dir, &[&real, &fw])?;
    if probe.macos && !has_hypervisor_entitlement(&real) {
        return Err(PreflightError::NoEntitlement);
    }
    // The canonical path, so the wrapper does not depend on how the runtime was
    // reached. A runtime directory reached through a symbolic link (the leak
    // and image test suites link the real one into a scratch home) then writes
    // the same script as the real home does, and a scratch home deleted later
    // cannot leave the shared wrapper pointing at nothing. A long-running
    // process preflights once, so it would not repair such a wrapper.
    let real = real
        .canonicalize()
        .map_err(|err| PreflightError::Io(err.to_string()))?;
    let wrapper = write_wrapper(&dir, &real)?;
    Ok(Runtime {
        msb: wrapper,
        libkrunfw: fw,
    })
}

/// The firmware library keeps the name it shipped under, which carries its ABI
/// number (`libkrunfw.5.dylib`), so it is found rather than named.
fn find_libkrunfw(dir: &Path) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("libkrunfw"))
        })
        .collect();
    found.sort();
    found.into_iter().next()
}

/// Every file must appear in `runtime.sha256` (`<hex>  <name>` lines) with the
/// digest it has now. A file the list does not name is refused: an unpinned
/// runtime is not a pinned one.
fn verify_hashes(dir: &Path, files: &[&PathBuf]) -> Result<(), PreflightError> {
    let list = dir.join("runtime.sha256");
    let text =
        std::fs::read_to_string(&list).map_err(|_| PreflightError::RuntimeMissing(list.clone()))?;
    for file in files {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let expected = text.lines().find_map(|line| {
            let (digest, listed) = line.split_once(char::is_whitespace)?;
            (listed.trim().trim_start_matches('*') == name).then_some(digest)
        });
        let bytes = std::fs::read(file)
            .map_err(|err| PreflightError::Io(format!("{}: {err}", file.display())))?;
        let actual: String = Sha256::digest(&bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if expected != Some(actual.as_str()) {
            return Err(PreflightError::HashMismatch((*file).clone()));
        }
    }
    Ok(())
}

fn has_hypervisor_entitlement(msb: &Path) -> bool {
    let Ok(output) = std::process::Command::new("/usr/bin/codesign")
        .args(["-d", "--entitlements", "-"])
        .arg(msb)
        .output()
    else {
        return false;
    };
    // `codesign` writes the entitlements to stdout, and its notes to stderr.
    String::from_utf8_lossy(&output.stdout).contains("com.apple.security.hypervisor")
}

/// The variables `msb` keeps. Everything else the host holds, `ANTHROPIC_API_KEY`
/// and the rest, stops at the wrapper.
pub const ENV_ALLOWLIST: &[&str] = &[
    "MSB_HOME",
    "MSB_LIBKRUNFW_PATH",
    "MSB_AGENTD_PATH",
    "MSB_PATH",
];

/// The wrapper script: runs `real` under `env -i` with [`ENV_ALLOWLIST`].
pub fn wrapper_script(real: &Path) -> String {
    let names = ENV_ALLOWLIST.join(" ");
    format!(
        "#!/bin/sh\n\
         # Generated by Robi. Runs msb with the host environment scrubbed.\n\
         set -- {real} \"$@\"\n\
         for name in {names}; do\n\
         \x20 eval \"value=\\${{$name-}}\"\n\
         \x20 if [ -n \"$value\" ]; then set -- \"$name=$value\" \"$@\"; fi\n\
         done\n\
         exec /usr/bin/env -i PATH=/usr/bin:/bin:/usr/sbin:/sbin \"$@\"\n",
        real = shell_quote(&real.to_string_lossy()),
    )
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn write_wrapper(dir: &Path, real: &Path) -> Result<PathBuf, PreflightError> {
    let path = dir.join("msb-robi");
    let script = wrapper_script(real);
    if std::fs::read_to_string(&path).is_ok_and(|current| current == script) {
        return Ok(path);
    }
    std::fs::write(&path, script).map_err(|err| PreflightError::Io(err.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .map_err(|err| PreflightError::Io(err.to_string()))?;
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::sandbox::masks::testing::scratch_dir;

    fn probe(macos: bool, arm64: bool, kvm: bool) -> Probe {
        Probe {
            macos,
            linux: !macos,
            arm64,
            kvm,
        }
    }

    #[test]
    fn an_intel_mac_is_refused() {
        assert_eq!(
            probe(true, false, false).check_platform(),
            Err(PreflightError::IntelMac)
        );
        assert_eq!(probe(true, true, false).check_platform(), Ok(()));
    }

    #[test]
    fn linux_without_kvm_is_refused() {
        assert_eq!(
            probe(false, false, false).check_platform(),
            Err(PreflightError::NoKvm)
        );
        assert_eq!(probe(false, false, true).check_platform(), Ok(()));
    }

    #[test]
    fn another_platform_is_refused() {
        let other = Probe {
            macos: false,
            linux: false,
            arm64: true,
            kvm: true,
        };
        assert_eq!(
            other.check_platform(),
            Err(PreflightError::UnsupportedPlatform)
        );
    }

    #[test]
    fn every_refusal_names_the_way_out() {
        let errors = [
            PreflightError::IntelMac,
            PreflightError::UnsupportedPlatform,
            PreflightError::NoKvm,
            PreflightError::RuntimeMissing(PathBuf::from("/x/msb")),
            PreflightError::HashMismatch(PathBuf::from("/x/msb")),
            PreflightError::NoEntitlement,
        ];
        for error in errors {
            let text = error.to_string();
            assert!(
                text.contains("sandbox_mechanism") || text.contains("make microvm-runtime"),
                "{text}"
            );
        }
    }

    /// A directory short enough for the socket-path budget. The scratch directory
    /// under `target/` is not.
    fn short_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(format!("/tmp/rmv-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn installed(name: &str) -> (Layout, PathBuf) {
        let layout = Layout::at(short_dir(name).join("m"));
        let dir = layout.runtime_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("msb"), b"msb bytes").unwrap();
        std::fs::write(dir.join("libkrunfw.so"), b"fw bytes").unwrap();
        let sums: String = [
            ("msb", &b"msb bytes"[..]),
            ("libkrunfw.so", &b"fw bytes"[..]),
        ]
        .iter()
        .map(|(name, bytes)| {
            let hex: String = Sha256::digest(bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            format!("{hex}  {name}\n")
        })
        .collect();
        std::fs::write(dir.join("runtime.sha256"), sums).unwrap();
        (layout, dir)
    }

    #[test]
    fn a_missing_runtime_is_named() {
        let layout = Layout::at(short_dir("missing").join("m"));
        assert!(matches!(
            preflight(&layout, &probe(false, false, true)),
            Err(PreflightError::RuntimeMissing(_))
        ));
    }

    #[test]
    fn a_pinned_runtime_passes_and_yields_the_wrapper() {
        let (layout, dir) = installed("ok");
        let runtime = preflight(&layout, &probe(false, false, true)).unwrap();
        assert_eq!(runtime.msb, dir.join("msb-robi"));
        assert_eq!(runtime.libkrunfw, dir.join("libkrunfw.so"));
        assert!(std::fs::read_to_string(&runtime.msb)
            .unwrap()
            .contains("env -i"));
    }

    #[cfg(unix)]
    #[test]
    fn a_runtime_reached_through_a_link_names_its_real_path() {
        let (_, dir) = installed("linked");
        let real = dir.canonicalize().unwrap();
        let scratch = short_dir("linkhome");
        let linked_root = scratch.join("m");
        std::fs::create_dir_all(&linked_root).unwrap();
        std::os::unix::fs::symlink(&real, linked_root.join("runtime")).unwrap();
        let linked = Layout::at(linked_root);

        let runtime = preflight(&linked, &probe(false, false, true)).unwrap();
        let script = std::fs::read_to_string(&runtime.msb).unwrap();
        assert!(
            script.contains(&shell_quote(&real.join("msb").to_string_lossy())),
            "{script}"
        );
        // The scratch home going away leaves the shared wrapper working.
        let _ = std::fs::remove_dir_all(&scratch);
        let script = std::fs::read_to_string(real.join("msb-robi")).unwrap();
        assert!(!script.contains("linkhome"), "{script}");
    }

    #[test]
    fn a_runtime_changed_after_install_is_refused() {
        let (layout, dir) = installed("tamper");
        std::fs::write(dir.join("msb"), b"swapped").unwrap();
        assert_eq!(
            preflight(&layout, &probe(false, false, true)),
            Err(PreflightError::HashMismatch(dir.join("msb")))
        );
    }

    #[test]
    fn a_file_the_hash_list_omits_is_refused() {
        let (layout, dir) = installed("unlisted");
        std::fs::write(dir.join("runtime.sha256"), "").unwrap();
        assert!(matches!(
            preflight(&layout, &probe(false, false, true)),
            Err(PreflightError::HashMismatch(_))
        ));
    }

    #[test]
    fn a_long_state_path_fails_before_create_does() {
        let long = "a".repeat(MAX_MSB_HOME_BYTES);
        let layout = Layout::at(PathBuf::from(format!("/{long}")));
        assert!(matches!(
            preflight(&layout, &probe(false, false, true)),
            Err(PreflightError::HomeTooLong { .. })
        ));
    }

    #[test]
    fn the_wrapper_keeps_only_the_allowlist() {
        let script = wrapper_script(Path::new("/r/it's/msb"));
        assert!(script.starts_with("#!/bin/sh\n"));
        // The real path is quoted, quotes included.
        assert!(script.contains(r"'/r/it'\''s/msb'"));
        for name in ENV_ALLOWLIST {
            assert!(script.contains(name), "{name}");
        }
        assert!(!script.contains("ANTHROPIC"));
        assert!(script.contains("exec /usr/bin/env -i PATH="));
    }

    #[cfg(unix)]
    #[test]
    fn the_wrapper_really_scrubs_the_environment() {
        use std::os::unix::fs::PermissionsExt;
        // A stand-in for msb that prints what it inherited.
        let dir = scratch_dir("microvm-wrapper-run");
        let real = dir.join("msb");
        std::fs::write(&real, "#!/bin/sh\nenv\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
        let wrapper = write_wrapper(&dir, &real).unwrap();
        let output = std::process::Command::new(&wrapper)
            .env("SENTINEL_API_KEY", "leak")
            .env("MSB_HOME", "/kept")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(!text.contains("SENTINEL_API_KEY"), "{text}");
        assert!(text.contains("MSB_HOME=/kept"), "{text}");
    }
}
