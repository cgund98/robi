//! The header: one row, `robi · workspace · session title` on the left, and on
//! the right the MCP summary and the session's branch.
//!
//! The terminal's peer of the desktop window bar. The left side is identity and
//! does not move; the right side is the state that changes: whether the
//! workspace's MCP servers are up, and which branch the session works on when it
//! has a worktree. The turn's own state is not here: it lives at the end of the
//! transcript, where the webview puts it.

use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use crate::domain::chat_session::model::WorktreeState;
use crate::tui::app::App;
use crate::tui::theme;

/// The separator between the three parts.
const SEPARATOR: &str = " \u{b7} ";

/// The Powerline branch symbol, in every Nerd Font and Powerline-patched font.
/// A terminal font without it draws an empty box; `\u{2387}` is the fallback
/// to swap in if that proves common.
pub const BRANCH_GLYPH: &str = "\u{e0a0}";

/// Cells kept between the left side and the right group.
const MIN_GAP: usize = 2;

/// The shortest a shortened branch may be before it is dropped instead.
const MIN_BRANCH: usize = 8;

pub fn draw(frame: &mut Frame, area: Rect, app: &App) {
    let mut line = Line::from(spans(app));
    let room = usize::from(area.width).saturating_sub(line.width());
    let right = right_side(room, summary_span(app), branch_span(app));
    let right_width: usize = right.iter().map(|span| span.content.width()).sum();
    if right_width > 0 {
        line.spans
            .push(Span::raw(" ".repeat(room.saturating_sub(right_width))));
        line.spans.extend(right);
    }
    frame.render_widget(Paragraph::new(line).style(theme::canvas()), area);
}

/// The rule under the header: one faint row of `\u{2500}` across the columns.
///
/// The frame draws no border anywhere else — a block is a band and a rail, not a
/// box — so this is one line and nothing more. It says what the row above is
/// (chrome) and where the page begins (the transcript), and it stops where the
/// header's own text stops, because `rule` is handed the content rect.
pub fn rule(frame: &mut Frame, area: Rect) {
    let cells = "\u{2500}".repeat(usize::from(area.width));
    let line = Line::from(cells).style(theme::divider());
    frame.render_widget(Paragraph::new(line).style(theme::canvas()), area);
}

fn spans(app: &App) -> Vec<Span<'static>> {
    let mut spans = vec![
        Span::styled("robi", theme::strong()),
        Span::styled(SEPARATOR, theme::faint()),
    ];
    if let Some(workspace) = app.active_workspace() {
        spans.push(Span::styled(workspace.name.clone(), theme::muted()));
        spans.push(Span::styled(SEPARATOR, theme::faint()));
    }
    spans.push(Span::styled(
        app.session_title().to_owned(),
        theme::strong(),
    ));
    // The sandbox the open session runs in. Fixed once the chat has a row, so it
    // belongs on the side that does not move, not beside the branch.
    if let Some(sandbox) = app.sandbox_mark() {
        spans.push(Span::styled(SEPARATOR, theme::faint()));
        spans.push(Span::styled(sandbox.to_owned(), theme::muted()));
    }
    spans
}

/// The right group, fitted into `room` cells.
///
/// The branch is the far right. When the row is too narrow the MCP summary goes
/// first, then the branch is shortened in the middle, then it goes too. The
/// title on the left is never cut for either.
fn right_side(
    room: usize,
    summary: Option<(String, Style)>,
    branch: Option<(String, Style)>,
) -> Vec<Span<'static>> {
    let avail = room.saturating_sub(MIN_GAP);
    let branch_text = branch
        .as_ref()
        .map(|(name, _)| format!("{BRANCH_GLYPH} {name}"));
    let summary_width = summary.as_ref().map_or(0, |(label, _)| label.width());
    let branch_width = branch_text.as_ref().map_or(0, |text| text.width());

    let mut spans = Vec::new();
    match (&summary, &branch, branch_text) {
        (Some((label, label_style)), Some((_, style)), Some(text))
            if summary_width + SEPARATOR.width() + branch_width <= avail =>
        {
            spans.push(Span::styled(label.clone(), *label_style));
            spans.push(Span::styled(SEPARATOR, theme::faint()));
            spans.push(Span::styled(text, *style));
        }
        (_, Some((name, style)), Some(text)) => {
            if branch_width <= avail {
                spans.push(Span::styled(text, *style));
            } else {
                let glyph = BRANCH_GLYPH.width() + 1;
                if let Some(short) = shorten(name, avail.saturating_sub(glyph)) {
                    spans.push(Span::styled(format!("{BRANCH_GLYPH} {short}"), *style));
                } else if let Some((label, label_style)) = &summary {
                    if summary_width <= avail {
                        spans.push(Span::styled(label.clone(), *label_style));
                    }
                }
            }
        }
        (Some((label, label_style)), _, _) if summary_width <= avail => {
            spans.push(Span::styled(label.clone(), *label_style));
        }
        _ => {}
    }
    spans
}

/// `name` cut in the middle to `width` cells, keeping its start and its end,
/// which is where the prefix and the short session id are:
/// `robi/fix-lo\u{2026}-0193ab12`. `None` when even that does not fit.
pub(crate) fn shorten(name: &str, width: usize) -> Option<String> {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= width {
        return Some(name.to_owned());
    }
    if width < MIN_BRANCH {
        return None;
    }
    let keep = width - 1;
    // The whole last `-` segment when it fits beside a few leading characters:
    // that segment is the short session id the branch was made with.
    let tail = match name.rfind('-') {
        Some(dash) => (name[dash..].chars().count()).min(keep.saturating_sub(4)),
        None => keep / 2,
    };
    let head = keep - tail;
    let start: String = chars[..head].iter().collect();
    let end: String = chars[chars.len() - tail..].iter().collect();
    Some(format!("{start}\u{2026}{end}"))
}

/// The open session's branch and its style, while it has a worktree.
///
/// Muted while the tree is being made or waits on the reader, the header's
/// normal ink when it is ready, and the danger colour when its setup failed.
/// Faint once the tree is off disk, removed or merged: the branch is still the
/// chat's, and the next message recreates the tree.
fn branch_span(app: &App) -> Option<(String, Style)> {
    if app.landing() {
        return None;
    }
    let worktree = app.open_worktree()?;
    if worktree.branch.is_empty() {
        return None;
    }
    let style = match worktree.state {
        WorktreeState::Ready => theme::canvas(),
        WorktreeState::Preparing | WorktreeState::AwaitingSetup => theme::muted(),
        WorktreeState::SetupFailed => Style::default().bg(theme::BG_CANVAS).fg(theme::DANGER),
        WorktreeState::Removing | WorktreeState::Removed | WorktreeState::Merged => theme::faint(),
        WorktreeState::Root => return None,
    };
    Some((worktree.branch.clone(), style))
}

/// `MCP Online` at the right edge, or nothing when the workspace has no servers.
///
/// One word for the whole workspace, as the top bar's tray is: a terminal has no
/// hover and no icons, so a per-server mark would say less in more cells. The
/// per-server detail is a status surface's job, not a one-row header's.
fn summary_span(app: &App) -> Option<(String, ratatui::style::Style)> {
    let (label, kind) = app.status().summary()?;
    Some((label, ratatui::style::Style::default().fg(kind.color())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_separator_is_the_design_docs_middle_dot() {
        assert_eq!(SEPARATOR, " \u{b7} ");
    }

    fn text(spans: &[Span<'static>]) -> String {
        spans.iter().map(|span| span.content.as_ref()).collect()
    }

    fn summary() -> Option<(String, Style)> {
        Some(("MCP Online".to_owned(), theme::muted()))
    }

    fn branch(name: &str) -> Option<(String, Style)> {
        Some((name.to_owned(), theme::canvas()))
    }

    #[test]
    fn the_branch_sits_at_the_far_right_after_the_summary() {
        let spans = right_side(80, summary(), branch("robi/fix-login-0193ab12"));
        assert_eq!(
            text(&spans),
            format!("MCP Online \u{b7} {BRANCH_GLYPH} robi/fix-login-0193ab12")
        );
    }

    #[test]
    fn a_narrow_row_drops_the_summary_before_the_branch() {
        let spans = right_side(28, summary(), branch("robi/fix-login-0193ab12"));
        assert_eq!(
            text(&spans),
            format!("{BRANCH_GLYPH} robi/fix-login-0193ab12")
        );
    }

    #[test]
    fn a_narrower_row_shortens_the_branch_in_the_middle() {
        let spans = right_side(20, summary(), branch("robi/fix-the-login-form-0193ab12"));
        let shown = text(&spans);
        assert!(
            shown.starts_with(&format!("{BRANCH_GLYPH} robi/")),
            "{shown}"
        );
        assert!(shown.ends_with("\u{2026}-0193ab12"), "{shown}");
        assert!(shown.width() <= 18, "{shown}");
    }

    #[test]
    fn the_branch_outlasts_the_summary_until_it_cannot_be_shortened() {
        let shown = text(&right_side(
            13,
            summary(),
            branch("robi/a-very-long-branch-0193ab12"),
        ));
        assert!(shown.starts_with(BRANCH_GLYPH), "{shown}");
        assert!(right_side(9, summary(), branch("robi/a-very-long-branch-0193ab12")).is_empty());
    }

    #[test]
    fn a_session_without_a_branch_keeps_the_summary_alone() {
        assert_eq!(text(&right_side(40, summary(), None)), "MCP Online");
    }
}
