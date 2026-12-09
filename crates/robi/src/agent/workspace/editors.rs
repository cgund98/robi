//! Find the editors on this machine.
//!
//! The ids and the Auto order are [`crate::domain::settings::editor::KNOWN`].
//! This module adds where each one lives. On macOS the app bundle is found
//! first, in `/Applications`, `~/Applications`, then by bundle id through
//! Spotlight, and the CLI inside the bundle is used, so an editor works without
//! its "install the shell command" step. Without a bundle, the CLI is looked up
//! on the login shell's `PATH`, which is the only lookup on Linux.
//!
//! Detection runs once per process, on first use, and [`refresh`] runs it
//! again. Every function here that touches the disk is blocking; callers go
//! through `agent::blocking::call`.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use crate::domain::settings::editor::{self, KnownEditor};

/// How an editor's CLI takes a folder, a file, and a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgStyle {
    /// VS Code and its forks: `<cli> <root> --goto <file>:<line>`.
    Goto,
    /// Zed: `<cli> <root> <file>:<line>`.
    Zed,
}

/// Where one known editor lives.
#[derive(Debug, Clone, Copy)]
pub struct EditorSpec {
    pub id: &'static str,
    /// Bundle directory names tried in each applications folder.
    pub app_names: &'static [&'static str],
    /// `CFBundleIdentifier`s Spotlight is asked for when no folder has the app.
    pub bundle_ids: &'static [&'static str],
    /// The CLI's path inside the bundle.
    pub bundle_cli: &'static str,
    /// The CLI's name on `PATH`.
    pub path_cli: &'static str,
    pub style: ArgStyle,
}

/// One row per [`editor::KNOWN`] id. Checked against real installs on
/// 2026-12-09.
pub const SPECS: &[EditorSpec] = &[
    EditorSpec {
        id: "zed",
        app_names: &["Zed.app"],
        bundle_ids: &["dev.zed.Zed"],
        bundle_cli: "Contents/MacOS/cli",
        path_cli: "zed",
        style: ArgStyle::Zed,
    },
    EditorSpec {
        id: "cursor",
        app_names: &["Cursor.app"],
        bundle_ids: &["com.todesktop.230313mzl4w4u92"],
        bundle_cli: "Contents/Resources/app/bin/cursor",
        path_cli: "cursor",
        style: ArgStyle::Goto,
    },
    EditorSpec {
        id: "vscode",
        app_names: &["Visual Studio Code.app"],
        bundle_ids: &["com.microsoft.VSCode"],
        bundle_cli: "Contents/Resources/app/bin/code",
        path_cli: "code",
        style: ArgStyle::Goto,
    },
    EditorSpec {
        id: "vscode-insiders",
        app_names: &["Visual Studio Code - Insiders.app"],
        bundle_ids: &["com.microsoft.VSCodeInsiders"],
        bundle_cli: "Contents/Resources/app/bin/code-insiders",
        path_cli: "code-insiders",
        style: ArgStyle::Goto,
    },
];

/// The spec for a known id.
pub fn spec(id: &str) -> Option<&'static EditorSpec> {
    SPECS.iter().find(|spec| spec.id == id)
}

/// An editor found on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    pub editor: &'static KnownEditor,
    /// The CLI to run.
    pub cli: PathBuf,
    pub style: ArgStyle,
}

/// Where detection looks. The real one is [`Probe::system`]; a test builds one
/// over a temp dir.
pub struct Probe {
    /// Folders that hold `.app` bundles. Empty off macOS.
    pub app_dirs: Vec<PathBuf>,
    /// A `PATH` value.
    pub path: String,
    /// Find a bundle by id. `None` skips the lookup.
    pub spotlight: Option<fn(&str) -> Option<PathBuf>>,
}

impl Probe {
    /// This machine: the applications folders and Spotlight on macOS, and the
    /// login shell's `PATH` everywhere.
    pub fn system() -> Self {
        let mut app_dirs = Vec::new();
        let mut spotlight: Option<fn(&str) -> Option<PathBuf>> = None;
        if cfg!(target_os = "macos") {
            app_dirs.push(PathBuf::from("/Applications"));
            if let Ok(home) = super::user_home() {
                app_dirs.push(home.join("Applications"));
            }
            spotlight = Some(mdfind);
        }
        Self {
            app_dirs,
            path: crate::agent::mcp::login_path(),
            spotlight,
        }
    }
}

/// Every known editor `probe` finds, in Auto order.
pub fn detect_with(probe: &Probe) -> Vec<Detected> {
    editor::KNOWN
        .iter()
        .filter_map(|known| {
            let spec = spec(known.id)?;
            let cli = find_cli(spec, probe)?;
            Some(Detected {
                editor: known,
                cli,
                style: spec.style,
            })
        })
        .collect()
}

fn find_cli(spec: &EditorSpec, probe: &Probe) -> Option<PathBuf> {
    for dir in &probe.app_dirs {
        for name in spec.app_names {
            let cli = dir.join(name).join(spec.bundle_cli);
            if cli.is_file() {
                return Some(cli);
            }
        }
    }
    if let Some(spotlight) = probe.spotlight {
        for id in spec.bundle_ids {
            if let Some(bundle) = spotlight(id) {
                let cli = bundle.join(spec.bundle_cli);
                if cli.is_file() {
                    return Some(cli);
                }
            }
        }
    }
    std::env::split_paths(&probe.path).find_map(|dir| {
        let cli = dir.join(spec.path_cli);
        cli.is_file().then_some(cli)
    })
}

/// `mdfind kMDItemCFBundleIdentifier == '<id>'`, first hit, killed after 3 s.
fn mdfind(bundle_id: &str) -> Option<PathBuf> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let mut child = Command::new("/usr/bin/mdfind")
        .arg(format!("kMDItemCFBundleIdentifier == '{bundle_id}'"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|line| line.ends_with(".app"))
        .map(PathBuf::from)
}

static CACHE: RwLock<Option<Arc<Vec<Detected>>>> = RwLock::new(None);

/// The editors on this machine, detected on the first call and cached.
pub fn detected() -> Arc<Vec<Detected>> {
    if let Some(found) = CACHE.read().ok().and_then(|cache| cache.clone()) {
        return found;
    }
    refresh()
}

/// Detect again and replace the cache.
pub fn refresh() -> Arc<Vec<Detected>> {
    let found = Arc::new(detect_with(&Probe::system()));
    if let Ok(mut cache) = CACHE.write() {
        *cache = Some(found.clone());
    }
    found
}

/// The ids in `found`, for [`editor::resolve`].
pub fn ids(found: &[Detected]) -> Vec<&'static str> {
    found.iter().map(|detected| detected.editor.id).collect()
}

/// The detected editor with this id.
pub fn find<'a>(found: &'a [Detected], id: &str) -> Option<&'a Detected> {
    found.iter().find(|detected| detected.editor.id == id)
}

/// True when `path` is a bundled CLI of a known editor.
#[cfg(test)]
fn is_bundled(path: &std::path::Path) -> bool {
    SPECS.iter().any(|spec| path.ends_with(spec.bundle_cli))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn temp() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "robi-editors-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    #[test]
    fn every_known_editor_has_a_spec() {
        for known in editor::KNOWN {
            assert!(spec(known.id).is_some(), "{} has no spec", known.id);
        }
        assert_eq!(SPECS.len(), editor::KNOWN.len());
    }

    #[test]
    fn a_bundle_is_found_before_the_path() {
        let root = temp();
        let apps = root.join("Applications");
        touch(&apps.join("Zed.app/Contents/MacOS/cli"));
        let bin = root.join("bin");
        touch(&bin.join("zed"));
        touch(&bin.join("code"));
        let probe = Probe {
            app_dirs: vec![apps.clone()],
            path: bin.display().to_string(),
            spotlight: None,
        };
        let found = detect_with(&probe);
        let ids: Vec<_> = found.iter().map(|d| d.editor.id).collect();
        assert_eq!(ids, vec!["zed", "vscode"]);
        assert!(is_bundled(&found[0].cli), "{:?}", found[0].cli);
        assert_eq!(found[1].cli, bin.join("code"));
        assert_eq!(found[1].style, ArgStyle::Goto);
    }

    #[test]
    fn nothing_installed_finds_nothing() {
        let root = temp();
        let probe = Probe {
            app_dirs: vec![root.join("Applications")],
            path: root.join("bin").display().to_string(),
            spotlight: None,
        };
        assert!(detect_with(&probe).is_empty());
    }
}
