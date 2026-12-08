//! The transcript region: the pre-wrapped rows, styled.
//!
//! No wrapping happens here. `state::transcript` produced one `Row` per visual
//! line, and `App` sliced the visible ones, so a scroll offset is row-exact.

use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::tui::app::App;
use crate::tui::state::tool_card;
use crate::tui::state::transcript::{display_width, wrap_text, Row, RowKind, Transcript, INDENT};
use crate::tui::state::Phase;
use crate::tui::theme;

pub fn draw(frame: &mut Frame, area: Rect, app: &App) {
    let transcript = app.transcript();
    if transcript.is_empty() {
        draw_empty(frame, area, app);
        return;
    }
    let paint = Paint {
        selection: transcript.selection(),
        dots: app.pending_dots(),
    };
    let mut lines: Vec<Line<'_>> = transcript
        .visible()
        .iter()
        .map(|row| line_for(row, area.width, paint))
        .collect();

    // A caret on the last row while the reply is arriving. It is appended to
    // the built line rather than drawn by the row builder, so the wrapped rows
    // and the scroll offset stay exactly what `state::transcript` computed.
    //
    // A band row already fills the width with its background, so the caret takes
    // the fill's last cell rather than being pushed past the frame: one space out,
    // one caret in, and the row's width never changes.
    if transcript.phase() == Phase::Responding {
        if let Some(line) = lines.last_mut() {
            if line.width() >= usize::from(area.width) {
                take_trailing_space(line);
            }
            if line.width() < usize::from(area.width) {
                line.spans.push(Span::styled(CARET_CHAR, theme::caret()));
            }
        }
    }

    frame.render_widget(Paragraph::new(lines).style(theme::canvas()), area);
    draw_scrollbar(frame, area, transcript);
}

/// `at`, pulled back to the nearest character boundary of `text`.
///
/// Span ranges are byte offsets that a wrap or a rebuild can leave past the end
/// of the row, and slicing a multi-byte character in half panics. Clamping to a
/// boundary turns a stale range into a shorter span rather than a crash.
fn boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// Drop one trailing space from `line`, so the line is a cell narrower.
fn take_trailing_space(line: &mut Line<'static>) {
    let Some(last) = line.spans.last_mut() else {
        return;
    };
    let Some(trimmed) = last.content.as_ref().strip_suffix(' ') else {
        return;
    };
    last.content = trimmed.to_owned().into();
}

/// The track and thumb glyphs of the transcript's scrollbar.
///
/// Two weights of the same box-drawing line: the cells line up exactly, so a
/// thumb moving changes only how much ink one column carries, and the eye reads
/// it as one bar rather than two.
pub const SCROLL_TRACK: &str = "\u{2502}";
pub const SCROLL_THUMB: &str = "\u{2503}";

/// The one-column scrollbar in the right gutter, drawn only when the transcript
/// overflows.
///
/// It sits in the gutter, outside the transcript's own width, so the wrapping,
/// the bands, and the scroll arithmetic stay exactly what `state::transcript`
/// computed: the bar is chrome beside the text, not a column of it. Nothing is
/// drawn when every row fits, so a short transcript has no bar to explain, and
/// the frame keeps the empty gutter it had before. `Ctrl-B` turns the bar off
/// entirely, and the rows get its column back.
fn draw_scrollbar(frame: &mut Frame, area: Rect, transcript: &Transcript) {
    let total = transcript.rows().len();
    let seen = transcript.visible().len();
    if total <= seen || area.height == 0 {
        return;
    }
    // A frame that ends at the terminal's edge has no gutter to draw in.
    let column = area.right();
    if column >= frame.area().right() {
        return;
    }

    let height = usize::from(area.height);
    // Proportional, and never shorter than one cell: a bar of no length says
    // nothing about where in the transcript the reader is.
    let thumb = (seen * height / total).clamp(1, height);
    let travel = height - thumb;
    // `total > seen` above, so the transcript has somewhere to scroll to.
    let limit = total - seen;
    let offset = transcript.offset().min(limit);
    let progress = offset * travel / limit;

    let lines: Vec<Line<'static>> = (0..height)
        .map(|row| {
            let lit = row >= progress && row < progress + thumb;
            let (glyph, style) = if lit {
                (SCROLL_THUMB, theme::scroll_thumb())
            } else {
                (SCROLL_TRACK, theme::scroll_track())
            };
            Line::from(Span::styled(glyph, style))
        })
        .collect();

    frame.render_widget(
        Paragraph::new(lines).style(theme::canvas()),
        Rect::new(column, area.y, 1, area.height),
    );
}

/// One row, painted.
///
/// `selection` is the selected block. Its rows are marked so the keyboard's
/// target is visible: a heading carries a `\u{25b8}` in the accent tone, and the
/// rest of the block brightens. The row's width never changes, so the scroll
/// offset does not move when the selection does.
/// What the view needs that is not in the rows.
///
/// Both fields are time-varying or view-only, which is why they are painted here
/// and not stored: a row that changed every 250 ms would rebuild and rewrap the
/// whole transcript three times a second.
#[derive(Debug, Clone, Copy)]
struct Paint {
    selection: Option<crate::tui::state::transcript::BlockRef>,
    /// Dots after a waiting card's label. 1, 2, or 3.
    dots: usize,
}

fn line_for(row: &Row, width: u16, paint: Paint) -> Line<'static> {
    let selected = paint.selection.is_some() && row.block == paint.selection;
    let line = plain_line(row, width, paint);
    if selected {
        selected_line(line, width)
    } else {
        line
    }
}

/// Every row of the selected block, on the selection's own background.
///
/// One tone for every kind of row is the point: a marker on a heading is not
/// enough to say "this is the block the keys act on", and prose had no marker at
/// all. The foreground is kept, so a diff stays green and red and a heading stays
/// muted; only the background moves. The row is also filled to the full width, so
/// a paragraph highlights as one bar rather than stopping at its last glyph.
fn selected_line(mut line: Line<'static>, width: u16) -> Line<'static> {
    for span in &mut line.spans {
        span.style = span.style.bg(theme::BG_SELECTED);
    }
    let used: usize = line
        .spans
        .iter()
        .map(|span| display_width(&span.content))
        .sum();
    let fill = usize::from(width).saturating_sub(used);
    if fill > 0 {
        line.spans.push(Span::styled(
            " ".repeat(fill),
            theme::selected(theme::canvas()),
        ));
    }
    line
}

/// The caret drawn while a reply is still arriving: a solid bar, the same glyph
/// the composer's cursor would wear, in the accent tone.
const CARET_CHAR: &str = "\u{258d}";

/// Cells reserved for the animation, so the dots never move as they are added.
const DOT_CELLS: usize = 3;

/// A waiting card's heading, with `dots` of animation after the phrase and the
/// phrase itself in the accent tone.
///
/// The heading is where the card says it needs a decision — `# shell · requires
/// approval` — because it is the first line of the card and the one a reader's eye
/// lands on first. The dots go in a fixed three-cell field so the first dot is
/// always in the same column: adding one never moves the ones already there, and
/// `band_line` pads the row back to the frame's width, so the scroll offset and the
/// wrap never move while the marker does.
///
/// `None` for every other row: a card that is merely next in line, a card that has
/// run, and prose.
fn waiting_row(row: &Row, dots: usize) -> Option<Row> {
    if !row.attention || row.kind != RowKind::ToolHeading {
        return None;
    }
    let at = row.text.find(tool_card::REQUIRES_APPROVAL)?;
    let mut animated = row.clone();
    animated.text = format!(
        "{}{}{:<width$}",
        &row.text[..at],
        tool_card::REQUIRES_APPROVAL,
        ".".repeat(dots.min(DOT_CELLS)),
        width = DOT_CELLS
    );
    // The phrase keeps a tone of its own; the rest of the heading stays muted.
    animated.spans = vec![(
        at..at + tool_card::REQUIRES_APPROVAL.len(),
        theme::requires_approval(),
    )];
    Some(animated)
}

fn plain_line(row: &Row, width: u16, paint: Paint) -> Line<'static> {
    let selected = paint.selection.is_some() && row.block == paint.selection;
    // A waiting card's heading carries a tone of its own, because the phrase in it
    // is the one thing in the frame that is waiting on the reader.
    if let Some(animated) = waiting_row(row, paint.dots) {
        return band_line(&animated, width, theme::tool_card_heading());
    }
    if selected && row.kind == RowKind::ToolHeading {
        // `# heading` becomes `\u{25b8} heading`. Two cells for two cells, so the
        // row's width and the scroll offset do not move when the cursor lands.
        if let Some(marked) = marked_heading(row) {
            return band_line(&marked, width, theme::tool_card_heading());
        }
    }
    match row.kind {
        RowKind::User => band_line(row, width, theme::user_bubble()),
        RowKind::ToolHeading => band_line(row, width, theme::tool_card_heading()),
        RowKind::ToolCard => band_line(row, width, theme::tool_card()),
        RowKind::ToolHint => band_line(row, width, theme::tool_card_marker()),
        RowKind::DiffAdd => band_line(row, width, theme::diff_add()),
        RowKind::DiffDel => band_line(row, width, theme::diff_del()),
        // The band is the canvas, so a reply is plain prose with no surface under
        // it: the tone of the text is the only thing that separates it.
        RowKind::Assistant => band_line(row, width, theme::prose()),
        // The rule between two turns: one faint line across the frame, where the
        // band of the next turn begins.
        RowKind::Rule => Line::from(Span::styled(
            "\u{2500}".repeat(usize::from(width)),
            theme::divider(),
        )),
        // The closed turn's duration. Gray and unmarked, like the webview's:
        // it is a footnote to the turn, not another block in it. Indented to the
        // same column as the text it closes.
        RowKind::TurnFooter => Line::from(Span::styled(
            format!("{}{}", " ".repeat(INDENT), row.text),
            theme::muted(),
        )),
        // A failed turn's reason, at the same column as the turn it ended.
        RowKind::TurnError => Line::from(Span::styled(
            format!("{}{}", " ".repeat(INDENT), row.text),
            theme::error(),
        )),
        RowKind::Divider => Line::from(Span::styled(
            format!("\u{2014} {} \u{2014}", row.text),
            theme::divider(),
        ))
        .alignment(Alignment::Center),
        RowKind::Spacer => Line::default(),
    }
}

/// `row` with its `# ` label replaced by the cursor marker.
///
/// `None` when the row does not carry the label, which leaves the plain heading
/// rather than a row with a stray glyph in it.
fn marked_heading(row: &Row) -> Option<Row> {
    let at = row.text.find("# ")?;
    let mut text = row.text.clone();
    text.replace_range(at..at + 2, "\u{25b8} ");
    let mut marked = row.clone();
    marked.text = text;
    marked.spans = vec![(at..at + '\u{25b8}'.len_utf8(), theme::cursor_marker())];
    Some(marked)
}

/// One row of a band: the content and its fill, both on the band's background.
///
/// The row's spans are the byte ranges it wants painted in a finer tone — a
/// card's `$` marker — and are clamped so a stale range cannot panic. The text
/// starts at the row's first cell: nothing is drawn in front of it.
fn band_line(row: &Row, width: u16, band: ratatui::style::Style) -> Line<'static> {
    let body = row.text.as_str();
    let mut spans = Vec::new();
    let mut cursor = 0usize;
    for (range, style) in &row.spans {
        let start = boundary(body, range.start);
        let end = boundary(body, range.end);
        if start > cursor {
            spans.push(Span::styled(body[cursor..start].to_owned(), band));
        }
        if end > start {
            spans.push(Span::styled(body[start..end].to_owned(), *style));
        }
        cursor = cursor.max(end);
    }
    if cursor < body.len() {
        spans.push(Span::styled(body[cursor..].to_owned(), band));
    }

    // The fill to the full band width: `width` cells, minus what the text already
    // covers.
    let fill = usize::from(width).saturating_sub(display_width(body));
    if fill > 0 {
        spans.push(Span::styled(" ".repeat(fill), band));
    }
    Line::from(spans)
}

/// Why there is nothing to show, wrapped and centred.
///
/// A workspace list comes back empty for one of two reasons that look identical
/// from here: no workspace has ever been opened, or this process opened a
/// **different database** from the one the desktop app uses. The default
/// database is relative to the working directory, so starting the terminal in
/// another directory is enough to do it. Naming the database turns a puzzle
/// into a fact.
fn draw_empty(frame: &mut Frame, area: Rect, app: &App) {
    let lines = empty_lines(app, area.width);
    let height = (lines.len() as u16).min(area.height);
    let [_, middle, _] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(height),
        Constraint::Fill(1),
    ])
    .areas(area);
    frame.render_widget(
        Paragraph::new(lines).style(theme::canvas()).centered(),
        middle,
    );
}

fn empty_lines(app: &App, width: u16) -> Vec<Line<'static>> {
    let width = usize::from(width).max(1);
    let texts: Vec<(&str, ratatui::style::Style)> = if app.active_workspace().is_none() {
        vec![
            ("No workspaces in this database.", theme::muted()),
            ("database:", theme::faint()),
            (app.database_url(), theme::faint()),
            (
                "Open one in the desktop app, or point ROBI_DATABASE_URL at its database.",
                theme::faint(),
            ),
        ]
    } else {
        vec![("No messages yet.", theme::muted())]
    };

    let mut lines = Vec::new();
    for (text, style) in texts {
        for wrapped in wrap_text(text, width) {
            lines.push(Line::from(Span::styled(wrapped, style)));
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::persist::ViewState;
    use crate::tui::testing;

    #[test]
    fn the_empty_state_names_the_database_it_opened() {
        let mut app = App::new(
            ViewState::default(),
            "sqlite:///tmp/other.db",
            std::path::PathBuf::from("/tmp"),
            crate::tui::state::landing::Greeting::Morning,
            testing::memory_locks(),
        );
        app.resize(80, 24);
        let frame = testing::screen(&app, 80, 24);
        assert!(frame.contains("No workspaces in this database"), "{frame}");
        assert!(
            frame.contains("sqlite:///tmp/other.db"),
            "the database has to be named, or an empty list is a puzzle: {frame}"
        );
        assert!(frame.contains("ROBI_DATABASE_URL"), "{frame}");
    }
}

#[cfg(test)]
mod waiting_tests {
    use robi_core::message::Message;

    use crate::tui::app::Msg;
    use crate::tui::testing;

    use super::*;

    /// The pending card's heading, which is the row that carries the phrase.
    fn label(app: &App) -> String {
        let frame = testing::rows(app, 80, 24);
        frame
            .into_iter()
            .find(|row| row.contains(tool_card::REQUIRES_APPROVAL))
            .unwrap_or_default()
    }

    /// A paused turn with one waiting card, landed and ready to draw.
    fn waiting_app() -> App {
        let (mut app, _, session) = testing::booted(80, 24);
        let call = testing::pending_call("shell", serde_json::json!({ "command": "rm -rf x" }));
        app.update(Msg::Agent(testing::approval_frame(session, call.id)));
        testing::land(
            &mut app,
            session,
            vec![Message::assistant_with_tool_calls("", vec![call])],
        );
        app
    }

    /// The dots on the label row, counted from the end of the un-padded text.
    fn dots(app: &App) -> usize {
        label(app)
            .trim_end()
            .chars()
            .rev()
            .take_while(|cell| *cell == '.')
            .count()
    }

    #[test]
    fn the_dots_advance_once_a_second_not_once_a_tick() {
        let mut app = waiting_app();
        // One sample per dot step: four ticks of 250 ms.
        let mut seen = Vec::new();
        for _ in 0..6 {
            seen.push(dots(&app));
            for _ in 0..4 {
                app.update(Msg::Tick);
            }
        }
        assert_eq!(
            seen,
            vec![1, 2, 3, 1, 2, 3],
            "the dots cycle, once a second"
        );

        // A single tick is not a step: three quarters of a second later it has not
        // moved yet.
        let mut app = waiting_app();
        let first = dots(&app);
        app.update(Msg::Tick);
        app.update(Msg::Tick);
        app.update(Msg::Tick);
        assert_eq!(dots(&app), first, "three ticks is not yet a second");
        app.update(Msg::Tick);
        assert_ne!(dots(&app), first, "the fourth tick is");
    }

    #[test]
    fn the_band_keeps_its_right_edge_while_the_dots_move() {
        // The failure this replaced: the row grew past the frame, the paragraph
        // clipped it, and the band's fill vanished for the last two dots. Measured
        // on an *unselected* waiting card, so the tone is the band's own rather
        // than the selection's.
        let mut app = waiting_app();
        // `Esc` clears the selection, which also returns focus to the composer; the
        // card stays waiting, which is the state that matters here.
        app.update(Msg::Key(ratatui::crossterm::event::KeyEvent::new(
            ratatui::crossterm::event::KeyCode::Esc,
            ratatui::crossterm::event::KeyModifiers::NONE,
        )));
        assert_eq!(app.focus(), crate::tui::state::Focus::Composer);

        let row_y = |app: &App| -> u16 {
            testing::rows(app, 80, 24)
                .iter()
                .position(|row| row.contains(tool_card::REQUIRES_APPROVAL))
                .expect("the label row") as u16
        };
        let rows_before = app.transcript().rows().len();
        let offset_before = app.transcript().offset();
        for step in 0..6 {
            let y = row_y(&app);
            // The last content column, just inside the scrollbar's column.
            assert_eq!(
                testing::background(&app, 80, 24, 77, y),
                crate::tui::theme::BG_CARD,
                "the band reaches its right edge on step {step}"
            );
            for _ in 0..4 {
                app.update(Msg::Tick);
            }
        }
        // And nothing about the layout moved while it did: the marker animates in
        // the band's own padding, so no row is added and the offset is stable.
        assert_eq!(app.transcript().rows().len(), rows_before);
        assert_eq!(app.transcript().offset(), offset_before);
    }

    #[test]
    fn adding_a_dot_never_moves_the_ones_already_there() {
        // The complaint, encoded: the first dot must always sit in the same column,
        // so growing to two and three extends to the right instead of shifting.
        let mut app = waiting_app();
        let mut columns = Vec::new();
        for _ in 0..3 {
            let row = label(&app);
            columns.push(
                row.char_indices()
                    .filter(|(_, cell)| *cell == '.')
                    .map(|(index, _)| index)
                    .collect::<Vec<_>>(),
            );
            for _ in 0..4 {
                app.update(Msg::Tick);
            }
        }
        assert_eq!(columns[0].len(), 1);
        assert_eq!(columns[1].len(), 2);
        assert_eq!(columns[2].len(), 3);
        // Each step keeps the columns it had and appends one.
        assert_eq!(columns[0], columns[1][..1], "the first dot did not move");
        assert_eq!(columns[1], columns[2][..2], "nor the first two");
        // Evenly spaced: one cell apart.
        assert_eq!(
            columns[2],
            vec![columns[2][0], columns[2][0] + 1, columns[2][0] + 2]
        );
    }

    #[test]
    fn the_label_reads_with_its_dots() {
        // The phrase, then the marker, then the band's own fill.
        let (mut app, _, _) = testing::booted(80, 24);
        let call = testing::pending_call("shell", serde_json::json!({ "command": "rm -rf x" }));
        app.update(Msg::Agent(testing::approval_frame(
            app.open_session_id().expect("a session"),
            call.id,
        )));
        let session = app.open_session_id().expect("a session");
        testing::land(
            &mut app,
            session,
            vec![Message::assistant_with_tool_calls("", vec![call])],
        );
        let mut drawn = Vec::new();
        for _ in 0..3 {
            drawn.push(label(&app).trim_end().to_owned());
            for _ in 0..4 {
                app.update(Msg::Tick);
            }
        }
        // The heading's own prefix — the indent, `#`, and the tool's name — then
        // the phrase. The dot field is three cells wide, so it reads the same
        // however many dots are lit.
        let label = |dots: &str| {
            format!(
                "{}# shell \u{b7} {}{dots}",
                " ".repeat(INDENT),
                tool_card::REQUIRES_APPROVAL
            )
        };
        assert_eq!(
            drawn,
            vec![label("."), label(".."), label("...")],
            "{drawn:?}"
        );
    }

    #[test]
    fn a_settled_card_has_no_dots() {
        let (mut app, _, session) = testing::booted(80, 24);
        let mut ran = testing::pending_call("shell", serde_json::json!({ "command": "ls" }));
        ran.approval_status = robi_core::message::ApprovalStatus::Approved;
        ran.execution_status = robi_core::message::ExecutionStatus::Succeeded;
        testing::land(
            &mut app,
            session,
            vec![Message::assistant_with_tool_calls("", vec![ran])],
        );
        // The phrase does not appear at all once the call has run.
        assert!(
            testing::rows(&app, 80, 24)
                .iter()
                .all(|row| !row.contains(tool_card::REQUIRES_APPROVAL)),
            "{:?}",
            testing::rows(&app, 80, 24)
        );
    }
}

#[cfg(test)]
mod scroll_tests {
    use robi_core::message::Message;

    use crate::tui::app::Msg;
    use crate::tui::testing;

    use super::*;

    /// The scroll glyph a row carries at its right edge, if any.
    fn bar(row: &str) -> Option<&'static str> {
        if row.ends_with(SCROLL_THUMB) {
            Some(SCROLL_THUMB)
        } else if row.ends_with(SCROLL_TRACK) {
            Some(SCROLL_TRACK)
        } else {
            None
        }
    }

    /// The transcript's rows as drawn, one string per body row.
    fn body(app: &App) -> Vec<String> {
        let rows = testing::rows(app, 80, 24);
        let top = usize::from(testing::body_top());
        let height = app.transcript().visible().len();
        rows[top..top + height].to_vec()
    }

    /// A transcript four screens long, so the thumb is a small part of the bar.
    fn long_app() -> App {
        let messages = (0..40)
            .map(|n| Message::user(format!("message {n}")))
            .collect();
        testing::with_messages(80, 24, messages)
    }

    #[test]
    fn a_transcript_that_fits_has_no_bar() {
        // The bar is chrome in the gutter, so a transcript with nothing to point
        // at leaves the gutter empty rather than drawing a full-height thumb.
        let app = testing::with_messages(80, 24, vec![Message::user("one line")]);
        let body = body(&app);
        assert!(body.len() > 1, "{body:#?}");
        assert!(
            body.iter().all(|row| bar(row).is_none()),
            "a short transcript grows a scrollbar: {body:#?}"
        );
    }

    #[test]
    fn one_column_of_the_gutter_carries_the_bar_when_the_transcript_overflows() {
        let app = long_app();
        let body = body(&app);
        assert!(body.len() > 1, "{body:#?}");
        // Every body row: a bar is either lit or a track, never a gap, so the
        // column reads as one measure of the whole transcript.
        assert!(body.iter().all(|row| bar(row).is_some()), "{body:#?}");
        // It is the last column before the right gutter's spare cell, not a
        // column taken out of the text.
        assert_eq!(
            app.transcript().visible().len(),
            body.len(),
            "the bar must not cost the text a row"
        );
    }

    #[test]
    fn the_thumb_ends_at_the_bottom_while_following_and_starts_at_the_top_at_home() {
        let mut app = long_app();
        let rows = body(&app);
        assert_eq!(
            bar(rows.last().expect("a bar")),
            Some(SCROLL_THUMB),
            "following: the thumb ends on the last row: {rows:#?}"
        );
        assert_eq!(
            bar(&rows[0]),
            Some(SCROLL_TRACK),
            "following: the top of the bar is track: {rows:#?}"
        );

        app.update(Msg::Scroll(-1000));
        let rows = body(&app);
        assert_eq!(
            bar(&rows[0]),
            Some(SCROLL_THUMB),
            "at the top: the thumb starts on the first row: {rows:#?}"
        );
        assert_eq!(
            bar(rows.last().expect("a bar")),
            Some(SCROLL_TRACK),
            "at the top: the bottom of the bar is track: {rows:#?}"
        );
    }

    #[test]
    fn hiding_the_scrollbar_takes_the_column_back() {
        let mut app = long_app();
        assert!(
            body(&app).iter().any(|row| bar(row).is_some()),
            "the overflow draws a bar"
        );
        assert_eq!(
            app.transcript().width(),
            crate::tui::view::content_width(80, true),
            "the rows wrap short of the bar's column"
        );

        // `Ctrl-B`, the toggle's key.
        let ctrl_b = || {
            Msg::Key(ratatui::crossterm::event::KeyEvent::new(
                ratatui::crossterm::event::KeyCode::Char('b'),
                ratatui::crossterm::event::KeyModifiers::CONTROL,
            ))
        };
        app.update(ctrl_b());

        assert!(!app.scrollbar());
        let rows = body(&app);
        assert!(
            rows.iter().all(|row| bar(row).is_none()),
            "no bar is drawn: {rows:#?}"
        );
        // The column the bar held is given back, so the bands reach the terminal's
        // edge and the text re-wraps into it.
        assert_eq!(
            app.transcript().width(),
            crate::tui::view::content_width(80, false),
            "the rows take the bar's column back"
        );

        // And it comes back.
        app.update(ctrl_b());
        assert!(app.scrollbar());
        assert!(
            body(&app).iter().any(|row| bar(row).is_some()),
            "the bar is back"
        );
    }
}
