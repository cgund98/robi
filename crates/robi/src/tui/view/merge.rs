//! The merge view: the target and how the branch lands on it.
//!
//! A label column and its value, one row each, in the order the reader
//! decides: where it goes, where a new branch starts, how it lands, whether
//! the tree goes, and the message. Under them, what the preview found, and the
//! uncommitted files that stop the merge until they are committed.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::agent::worktree::merge::TargetStatus;
use crate::tui::app::App;
use crate::tui::state::merge::{self, Field};
use crate::tui::theme;
use crate::tui::view::content_rect;
use crate::tui::view::header::BRANCH_GLYPH;

/// The width of the label column.
const LABEL: usize = 10;
/// How many uncommitted or conflicting paths are listed before `…and N more`.
const MAX_PATHS: usize = 6;

pub fn draw(frame: &mut Frame, area: Rect, app: &App) {
    let Some(view) = app.merge_view() else {
        return;
    };
    let inner = content_rect(area, false);
    let [top, _, target_row, status_row, from_row, strategy_row, remove_row, message_row, _, body, _, bottom] =
        Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(inner);

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("\u{2039} Esc", theme::muted()),
            Span::raw("  "),
            Span::styled(
                format!("merge \u{201c}{}\u{201d}", view.title),
                theme::strong(),
            ),
            Span::styled(format!("  {BRANCH_GLYPH} {}", view.branch), theme::muted()),
        ]))
        .style(theme::canvas()),
        top,
    );

    let preview = view.current_preview();
    let label = |text: &str, focused: bool| {
        Span::styled(
            format!("{text:<LABEL$}"),
            if focused {
                theme::strong()
            } else {
                theme::muted()
            },
        )
    };

    field_row(
        frame,
        target_row,
        label("target", view.field == Field::Target),
        view.target_field(),
    );

    let status = match (preview, &view.error) {
        (_, Some(error)) if preview.is_none() => Span::styled(error.clone(), theme::error()),
        (None, _) => Span::styled("checking\u{2026}", theme::faint()),
        (Some(preview), _) => Span::styled(
            merge::target_line(preview),
            match preview.target_status {
                TargetStatus::Refused(_) => theme::error(),
                TargetStatus::New => Style::default().fg(theme::WARN),
                _ => theme::muted(),
            },
        ),
    };
    line(frame, status_row, vec![label("", false), status]);

    if let Some(preview) = preview.filter(|preview| preview.target_status == TargetStatus::New) {
        line(
            frame,
            from_row,
            vec![
                label("start", false),
                Span::styled(merge::from_line(preview, view.from), theme::prose()),
                Span::styled("  Ctrl-F", theme::faint()),
            ],
        );
    }
    line(
        frame,
        strategy_row,
        vec![
            label("strategy", false),
            Span::styled(view.strategy().as_str().to_owned(), theme::prose()),
            Span::styled("  Ctrl-S", theme::faint()),
        ],
    );
    line(
        frame,
        remove_row,
        vec![
            label("when done", false),
            Span::styled(
                if view.remove {
                    "remove the worktree \u{b7} sending another message recreates it"
                } else {
                    "keep the worktree"
                },
                theme::prose(),
            ),
            Span::styled("  Ctrl-R", theme::faint()),
        ],
    );
    field_row(
        frame,
        message_row,
        label("message", view.field == Field::Message),
        view.message_field(),
    );

    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(preview) = preview {
        if let Some(reason) = &preview.unavailable {
            lines.push(Line::from(Span::styled(reason.clone(), theme::error())));
        }
        lines.push(Line::from(Span::styled(
            merge::summary_line(preview),
            theme::prose(),
        )));
        paths(&mut lines, "conflicts", &preview.conflicts, theme::muted());
        if !preview.host_dirty.is_empty() {
            lines.push(Line::from(Span::styled(
                "the main checkout has uncommitted changes to files this merge changes:",
                Style::default().fg(theme::WARN),
            )));
            paths(&mut lines, "", &preview.host_dirty, theme::muted());
        }
        if !preview.tree_dirty.is_empty() {
            lines.push(Line::from(Span::styled(
                "uncommitted in the tree \u{2014} Ctrl-K commits them with the message:",
                Style::default().fg(theme::WARN),
            )));
            paths(&mut lines, "", &preview.tree_dirty, theme::muted());
        }
        if let Some(error) = &view.error {
            lines.push(Line::from(Span::styled(error.clone(), theme::error())));
        }
    }
    frame.render_widget(Paragraph::new(lines).style(theme::canvas()), body);

    let footer = match app.notice() {
        Some(notice) if notice.is_error() => {
            Line::from(Span::styled(notice.text.clone(), theme::error()))
        }
        Some(notice) => Line::from(Span::styled(notice.text.clone(), theme::muted())),
        None => {
            let target = preview
                .map(|preview| preview.target.clone())
                .filter(|target| !target.is_empty());
            let enter = match target {
                Some(target) => format!("Enter merge into {target}"),
                None => "Enter merge".to_owned(),
            };
            Line::from(Span::styled(
                format!(
                    "{enter} \u{b7} Tab complete \u{b7} \u{2191}\u{2193} field \u{b7} Esc back"
                ),
                theme::faint(),
            ))
        }
    };
    frame.render_widget(Paragraph::new(footer).style(theme::canvas()), bottom);
}

fn line(frame: &mut Frame, area: Rect, spans: Vec<Span<'static>>) {
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::canvas()),
        area,
    );
}

fn field_row(
    frame: &mut Frame,
    area: Rect,
    label: Span<'static>,
    field: &ratatui_textarea::TextArea<'static>,
) {
    let width = u16::try_from(LABEL).unwrap_or(0).min(area.width);
    let [label_area, field_area] =
        Layout::horizontal([Constraint::Length(width), Constraint::Min(1)]).areas(area);
    line(frame, label_area, vec![label]);
    frame.render_widget(field, field_area);
}

/// `paths` under a heading, at most [`MAX_PATHS`] of them.
fn paths(lines: &mut Vec<Line<'static>>, heading: &str, paths: &[String], style: Style) {
    if paths.is_empty() {
        return;
    }
    if !heading.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("{heading}:"),
            theme::muted(),
        )));
    }
    for path in paths.iter().take(MAX_PATHS) {
        lines.push(Line::from(Span::styled(format!("  {path}"), style)));
    }
    if paths.len() > MAX_PATHS {
        lines.push(Line::from(Span::styled(
            format!("  \u{2026}and {} more", paths.len() - MAX_PATHS),
            theme::faint(),
        )));
    }
}
