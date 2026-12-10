//! The worktrees view: every session tree in the workspace, then the leftovers.
//!
//! Shaped like the workspaces view: a title row, the list, a hint row. Each tree
//! takes two rows, so the line a reader scans (title, branch, state) stays short
//! and the counts sit under it: `idle 3 days · +3 commits · 4 uncommitted`.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::domain::chat_session::model::WorktreeState;
use crate::tui::app::App;
use crate::tui::state::worktrees::{self, Row};
use crate::tui::theme;
use crate::tui::view::content_rect;
use crate::tui::view::header::BRANCH_GLYPH;
use crate::tui::view::rows;

/// The hint row, when there is nothing to answer.
pub const HINT: &str =
    "Enter open \u{b7} m merge \u{b7} x remove \u{b7} y path \u{b7} \u{2191}\u{2193} move \u{b7} Esc back";

pub fn draw(frame: &mut Frame, area: Rect, app: &App) {
    let inner = content_rect(area, false);
    let [top, _, list_area, _, bottom] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    let view = app.worktrees_view();
    let list = view.list();
    let mut title = vec![
        Span::styled("\u{2039} Esc", theme::muted()),
        Span::raw("  "),
        Span::styled("worktrees", theme::strong()),
    ];
    if let Some(list) = list {
        title.push(Span::styled(
            format!(" \u{b7} {}", worktrees::count_line(list)),
            if list.used as u64 >= u64::from(list.max) {
                Style::default().fg(theme::WARN)
            } else {
                theme::strong()
            },
        ));
        title.push(Span::styled(
            format!(" \u{b7} {}", worktrees::idle_sentence(list.idle_days)),
            theme::muted(),
        ));
    }
    frame.render_widget(
        Paragraph::new(Line::from(title)).style(theme::canvas()),
        top,
    );

    let lines = match list {
        None => vec![Line::from(Span::styled(
            "reading the worktrees\u{2026}",
            theme::faint(),
        ))],
        Some(list) if list.entries.is_empty() && list.orphans.is_empty() => {
            vec![Line::from(Span::styled(
                "no chat in this workspace has a worktree",
                theme::faint(),
            ))]
        }
        Some(list) => list_lines(app, list_area.width, list.host_branch.as_deref()),
    };
    // Keep the selection on screen: each tree is two rows, a leftover one, and
    // the heading before the leftovers one more.
    let selected_line = selected_line(app);
    let window = usize::from(list_area.height);
    let offset = (selected_line + 2).saturating_sub(window);
    let visible: Vec<Line<'static>> = lines.into_iter().skip(offset).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::canvas()), list_area);

    let footer = match app.notice() {
        Some(notice) if notice.is_error() => {
            Line::from(Span::styled(notice.text.clone(), theme::error()))
        }
        Some(notice) => Line::from(Span::styled(notice.text.clone(), theme::muted())),
        None => Line::from(Span::styled(HINT, theme::faint())),
    };
    frame.render_widget(Paragraph::new(footer).style(theme::canvas()), bottom);
}

/// The first line the selected row draws on, counted the way `list_lines` lays
/// the rows out.
fn selected_line(app: &App) -> usize {
    let view = app.worktrees_view();
    let Some(list) = view.list() else {
        return 0;
    };
    let entries = list.entries.len();
    if view.selected < entries {
        view.selected * 2
    } else {
        entries * 2 + 1 + (view.selected - entries)
    }
}

fn list_lines(app: &App, width: u16, host_branch: Option<&str>) -> Vec<Line<'static>> {
    let view = app.worktrees_view();
    let now = app.worktree_now();
    let mut lines = Vec::new();
    let mut heading_done = false;
    for (index, row) in view.rows().into_iter().enumerate() {
        let selected = index == view.selected;
        match row {
            Row::Entry(entry) => {
                let state = entry.worktree.state;
                let off_disk = !state.holds_a_worktree();
                let title = entry
                    .title
                    .clone()
                    .unwrap_or_else(|| crate::tui::state::sessions::UNTITLED.to_owned());
                let mut spans = vec![
                    Span::styled(format!(" {title}"), theme::prose()),
                    Span::styled(
                        format!("  {BRANCH_GLYPH} {}", entry.worktree.branch),
                        if off_disk {
                            theme::faint()
                        } else {
                            theme::muted()
                        },
                    ),
                    Span::styled(
                        format!("  {}", worktrees::state_label(state)),
                        state_style(state),
                    ),
                ];
                for tag in worktrees::tags(entry) {
                    spans.push(Span::styled(
                        format!("  {tag}"),
                        Style::default().fg(theme::WARN),
                    ));
                }
                lines.push(rows::row(width, selected, spans));
                // A removal in flight says how far it is, in place of the
                // counts of a tree that is going.
                let facts = match app.cleanup_text(entry.session) {
                    Some(step) if state == WorktreeState::Removing => step.to_owned(),
                    _ => worktrees::facts(entry, host_branch, now),
                };
                lines.push(rows::row(
                    width,
                    selected,
                    vec![Span::styled(format!("   {facts}"), theme::faint())],
                ));
            }
            Row::Orphan(orphan) => {
                if !heading_done {
                    heading_done = true;
                    lines.push(Line::from(Span::styled(
                        " leftover directories",
                        theme::muted(),
                    )));
                }
                lines.push(rows::row(
                    width,
                    selected,
                    vec![
                        Span::styled(format!(" {}", orphan.name), theme::prose()),
                        Span::styled(
                            format!("  {}", worktrees::orphan_label(orphan)),
                            theme::faint(),
                        ),
                    ],
                ));
            }
        }
    }
    lines
}

fn state_style(state: WorktreeState) -> Style {
    match state {
        WorktreeState::Ready => Style::default().fg(theme::SUCCESS),
        WorktreeState::SetupFailed => Style::default().fg(theme::DANGER),
        WorktreeState::Preparing | WorktreeState::AwaitingSetup | WorktreeState::Removing => {
            Style::default().fg(theme::WARN)
        }
        WorktreeState::Removed | WorktreeState::Merged | WorktreeState::Root => theme::faint(),
    }
}
