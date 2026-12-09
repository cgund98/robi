//! Which editor a clicked path opens in. Pure: detection is the caller's.
//!
//! The `editor` setting holds an id from [`KNOWN`], [`SYSTEM`], or [`CUSTOM`].
//! Unset is Auto, which [`resolve`] turns into the first detected editor in
//! the order of [`KNOWN`]. `agent::workspace::editors` finds the programs and
//! builds the argv.

/// The OS's own app for the file type: `open` on macOS, `xdg-open` on Linux.
pub const SYSTEM: &str = "system";

/// The `file_open_command` template.
pub const CUSTOM: &str = "custom";

/// An editor robi knows how to find and drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownEditor {
    pub id: &'static str,
    pub name: &'static str,
}

/// Every known editor, in Auto order.
pub const KNOWN: &[KnownEditor] = &[
    KnownEditor {
        id: "zed",
        name: "Zed",
    },
    KnownEditor {
        id: "cursor",
        name: "Cursor",
    },
    KnownEditor {
        id: "vscode",
        name: "VS Code",
    },
    KnownEditor {
        id: "vscode-insiders",
        name: "VS Code Insiders",
    },
];

/// The known editor with this id.
pub fn known(id: &str) -> Option<&'static KnownEditor> {
    KNOWN.iter().find(|editor| editor.id == id)
}

/// Refuse a stored `editor` value that is not a known id, `system`, or `custom`.
pub fn validate(value: &str) -> Result<(), String> {
    if value == SYSTEM || value == CUSTOM || known(value).is_some() {
        return Ok(());
    }
    let mut ids: Vec<&str> = KNOWN.iter().map(|editor| editor.id).collect();
    ids.push(SYSTEM);
    ids.push(CUSTOM);
    Err(format!("editor must be one of {}", ids.join(", ")))
}

/// What a click opens with, once the setting and detection are combined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// A known editor id, detected or not. The opener refuses one it did not find.
    Known(&'static KnownEditor),
    System,
    /// The `file_open_command` template. `None` when it is unset.
    Custom(Option<String>),
}

impl Choice {
    /// The id the API reports: a known id, `system`, or `custom`.
    pub fn id(&self) -> &'static str {
        match self {
            Self::Known(editor) => editor.id,
            Self::System => SYSTEM,
            Self::Custom(_) => CUSTOM,
        }
    }

    /// The name a button shows: "Open in Zed".
    pub fn name(&self) -> &'static str {
        match self {
            Self::Known(editor) => editor.name,
            Self::System => "System default",
            Self::Custom(_) => "Custom command",
        }
    }
}

/// Combine the `editor` setting, the `file_open_command` template, and the ids
/// detection found.
///
/// - A stored known id, `system`, or `custom` is used as stored.
/// - Unset with a template set is `custom`, so a user who set a command keeps it.
/// - Unset otherwise is the first detected id in [`KNOWN`] order, then `system`.
///
/// A stored value that no longer parses is treated as unset.
pub fn resolve(configured: Option<&str>, template: Option<&str>, detected: &[&str]) -> Choice {
    let template = template
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    match configured.map(str::trim) {
        Some(SYSTEM) => return Choice::System,
        Some(CUSTOM) => return Choice::Custom(template),
        Some(id) => {
            if let Some(editor) = known(id) {
                return Choice::Known(editor);
            }
        }
        None => {}
    }
    if template.is_some() {
        return Choice::Custom(template);
    }
    KNOWN
        .iter()
        .find(|editor| detected.contains(&editor.id))
        .map(Choice::Known)
        .unwrap_or(Choice::System)
}

/// Like [`resolve`], with `requested` (one open's override) taking the place
/// of the setting. `Err` names an override that is not a valid value.
pub fn resolve_override(
    requested: &str,
    template: Option<&str>,
    detected: &[&str],
) -> Result<Choice, String> {
    validate(requested)?;
    Ok(resolve(Some(requested), template, detected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_takes_zed_then_cursor_then_vs_code() {
        assert_eq!(
            resolve(None, None, &["vscode", "cursor", "zed"]).id(),
            "zed"
        );
        assert_eq!(resolve(None, None, &["vscode", "cursor"]).id(), "cursor");
        assert_eq!(resolve(None, None, &["vscode"]).id(), "vscode");
    }

    #[test]
    fn auto_with_nothing_detected_is_the_system_app() {
        assert_eq!(resolve(None, None, &[]), Choice::System);
    }

    #[test]
    fn a_set_template_with_no_editor_is_custom() {
        assert_eq!(
            resolve(None, Some("zed {file_path}"), &["vscode"]),
            Choice::Custom(Some("zed {file_path}".into()))
        );
        assert_eq!(resolve(None, Some("  "), &["vscode"]).id(), "vscode");
    }

    #[test]
    fn a_stored_choice_wins_over_detection() {
        assert_eq!(resolve(Some("vscode"), None, &["zed"]).id(), "vscode");
        assert_eq!(resolve(Some("system"), None, &["zed"]), Choice::System);
        assert_eq!(
            resolve(Some("custom"), None, &["zed"]),
            Choice::Custom(None)
        );
    }

    #[test]
    fn an_unknown_stored_value_is_auto() {
        assert_eq!(resolve(Some("emacs"), None, &["cursor"]).id(), "cursor");
    }

    #[test]
    fn validate_lists_every_value() {
        assert!(validate("zed").is_ok());
        assert!(validate("system").is_ok());
        assert_eq!(
            validate("vim").unwrap_err(),
            "editor must be one of zed, cursor, vscode, vscode-insiders, system, custom"
        );
    }
}
