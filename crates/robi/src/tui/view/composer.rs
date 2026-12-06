//! The composer band: the text field, on a raised surface.
//!
//! A band, not a box: a `--bg-surface` fill with no border and no rail. The text
//! starts at the band's first column, so a line typed here copies out with
//! nothing in front of it. The surface is what says where the field is, and the
//! rule above the band separates it from the transcript.
//!
//! Inside the band: a padding row, the attachments row when anything is attached,
//! the text, and a padding row. Nothing else —
//! the status a locked field used to print here is now on the strip above the
//! band, with every other transient status, so the terminal has one place to
//! look rather than two. The mode and model row lands where that strip is from
//! T4.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::tui::app::App;
use crate::tui::state::composer::{file_chip, image_chip, Pending};
use crate::tui::theme;
use crate::tui::view::facts;

/// Rows of padding above the text.
const PAD_TOP: u16 = 1;
/// Cells kept clear inside each edge of the band.
///
/// The left cell is the indent the transcript's own rows carry, so the field lines
/// up with the message it becomes. The right cell is the room the facts row needs:
/// the token meter is the rightmost thing in the frame, and against the terminal's
/// edge it read as clipped. The band's surface still runs to both edges; only its
/// contents stop short.
const PAD_X: u16 = 1;
/// The band's bottom: a blank row, the facts row, and a blank row under it.
///
/// The facts row is boxed in by a gap on both sides, so it reads as a caption on the
/// band rather than as the field's last line.
const FACTS_ROWS: u16 = 3;

pub fn draw(frame: &mut Frame, area: Rect, app: &App) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    // The whole band, so the surface is unbroken behind the text.
    frame.render_widget(Paragraph::new("").style(theme::composer_surface()), area);

    // The text sits one cell in from each edge: the left cell puts it on the same
    // column as the transcript's rows, the right one keeps the facts row's meter
    // off the terminal's edge. The surface is painted over the whole rect, so the
    // background still reaches the frame's edges either side of it.
    let content = Rect {
        x: area.x.saturating_add(PAD_X),
        width: area.width.saturating_sub(PAD_X * 2),
        ..area
    };

    // The attachments row: the band's first content row, above the text, because
    // the chips are what the message *carries* and the text is what it says. It
    // sits inside the band rather than above it so a chip cannot be mistaken for a
    // transcript row.
    let mut top = PAD_TOP;
    if !app.composer().attachments().is_empty() {
        let chips = Rect {
            y: area.y.saturating_add(PAD_TOP),
            height: 1,
            ..content
        };
        frame.render_widget(
            Paragraph::new(chip_lines(app, usize::from(chips.width))),
            chips,
        );
        top = top.saturating_add(1);
    }

    // The text: below the chips, and stopping three rows above the band's
    // bottom edge. Those three are a blank row, the facts row — the mode, model,
    // provider, effort and the token meter — and a blank row under it. The gap
    // above separates what the composer *is* from what it will send, so the mode
    // line does not read as part of the message being typed; the gap below keeps it
    // off the band's edge, so it is a caption rather than a last line.
    let body = Rect {
        y: area.y.saturating_add(top),
        height: area
            .height
            .saturating_sub(top)
            .saturating_sub(FACTS_ROWS)
            .max(1),
        ..content
    };
    // `&TextArea` is a `Widget`: it draws the buffer and the caret.
    frame.render_widget(app.composer().textarea(), body);

    // The empty field's prompt, drawn over the widget's blank cursor cell. The
    // widget would start it one cell in, and the first character of the field has
    // to sit in the frame's first column.
    if app.composer().text().is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                placeholder(),
                theme::faint().bg(theme::BG_SURFACE),
            ))),
            body,
        );
    }

    // The facts row: the band's second-to-last row, with a blank row under it.
    // Anchored to the band's bottom edge rather than to the text, so both gaps stay
    // put and the field can grow without moving it.
    let facts_area = Rect {
        y: area.y.saturating_add(area.height).saturating_sub(2),
        height: 1,
        ..content
    };
    if facts_area.y < area.y.saturating_add(area.height) {
        facts::draw(frame, facts_area, app);
    }

    // The real terminal cursor, only while the field owns the keyboard. A
    // second cursor drawn as text would sit still while the user typed.
    //
    // `cursor()` is a data coordinate. With `WrapMode::None` — the widget's
    // default, and the mode this field keeps — a data row is a screen row, so
    // the offset is exact.
    if app.focus().is_composer() && !app.composer().sending() {
        let cursor = app.composer().textarea().cursor();
        let x = body.x.saturating_add(cursor.1 as u16);
        let y = body.y.saturating_add(cursor.0 as u16);
        if x < body.x.saturating_add(body.width) && y < body.y.saturating_add(body.height) {
            frame.set_cursor_position((x, y));
        }
    }
}

/// The attachment chips, as one line cut to `width`.
///
/// `name (1-10)` for a text file and `[name, 1.2 MB]` for an image, two spaces
/// apart. Cut with an ellipsis rather than wrapped: a second row would move the
/// text being typed, and the band's height is decided once, by `Composer::height`.
fn chip_lines(app: &App, width: usize) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    for (index, attachment) in app.composer().attachments().iter().enumerate() {
        let chip = match &attachment.pending {
            Pending::File(file) => file_chip(&file.name, file.start_line, file.end_line),
            Pending::Image(image) => image_chip(&image.name, image.bytes.len()),
        };
        let cost = unicode_width::UnicodeWidthStr::width(chip.as_str());
        let gap = usize::from(index > 0) * 2;
        // One cell is held back for the ellipsis when anything would be dropped.
        if used + gap + cost + 1 > width {
            spans.push(Span::styled("\u{2026}".to_owned(), theme::faint()));
            break;
        }
        if index > 0 {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(chip, theme::code()));
        used += gap + cost;
    }
    Line::from(spans)
}

/// The placeholder the empty field shows.
///
/// Re-exported for the snapshot test, so the rendered string and the assertion
/// cannot drift.
pub fn placeholder() -> &'static str {
    crate::tui::state::composer::PLACEHOLDER
}
