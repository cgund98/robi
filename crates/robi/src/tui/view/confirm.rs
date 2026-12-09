//! The confirmation, as a panel over the frame.
//!
//! A question that takes the keyboard should look like it takes the keyboard. It
//! used to be one row inserted between the composer and the footer, which read as
//! an annotation on the composer rather than as a decision the reader has to make —
//! and the row it took came out of the transcript, so asking about a compaction
//! moved the transcript under the reader's eyes.
//!
//! It is a panel for the reason the sessions list is: [`rows::panel`] gives it the
//! same border, fill and title as every other overlay, so `y` / `n` is answered on
//! a surface the reader has already met.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use crate::tui::app::App;
use crate::tui::theme;
use crate::tui::view::rows;

/// The panel's width: a question and its detail on one line needs no more.
const PANEL_WIDTH: u16 = 56;

pub fn draw(frame: &mut Frame, area: Rect, app: &App) {
    let Some(confirm) = app.confirm() else {
        return;
    };
    // The question and the detail wrap inside the border, so the panel is as
    // tall as they are: a detail that names a branch and what is kept is two or
    // three rows, and cutting it would hide the part that reassures.
    let text_width = usize::from(PANEL_WIDTH.min(area.width).saturating_sub(2)).max(1);
    let question_rows = wrapped_rows(&confirm.question, text_width);
    let detail_rows = confirm
        .detail
        .as_deref()
        .map_or(0, |detail| wrapped_rows(detail, text_width));
    let text_rows = question_rows + detail_rows;
    let height = 3 + u16::try_from(text_rows).unwrap_or(u16::MAX);
    let Some(inner) = rows::panel(frame, area, PANEL_WIDTH, height, "confirm") else {
        return;
    };
    let [question, _, keys] = Layout::vertical([
        Constraint::Length(u16::try_from(text_rows).unwrap_or(u16::MAX)),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(inner);

    let mut lines = vec![Line::from(Span::styled(
        confirm.question.clone(),
        theme::strong(),
    ))];
    if let Some(detail) = &confirm.detail {
        lines.push(Line::from(Span::styled(detail.clone(), theme::muted())));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: true })
            .style(theme::canvas()),
        question,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "y confirm \u{b7} n cancel",
            theme::faint(),
        )))
        .style(theme::canvas()),
        keys,
    );
}

/// Rows `text` takes when wrapped at word boundaries to `width` cells.
fn wrapped_rows(text: &str, width: usize) -> usize {
    let mut rows = 1;
    let mut used = 0;
    for word in text.split_whitespace() {
        let cells = word.width();
        if used == 0 {
            used = cells;
        } else if used + 1 + cells <= width {
            used += 1 + cells;
        } else {
            rows += 1;
            used = cells;
        }
        // A word longer than the row breaks across rows of its own.
        while used > width {
            rows += 1;
            used -= width;
        }
    }
    rows
}
