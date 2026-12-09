//! The transcript as rows, and the follow lock.
//!
//! Everything here is a pure function of the messages and a width, so the
//! wrapping, the turn grouping, and the scroll arithmetic are unit-tested
//! without a terminal.
//!
//! **The rows are pre-wrapped.** [`ratatui::widgets::Paragraph`] counts rows
//! *after* it wraps, so a scroll offset expressed in its coordinates needs
//! `Paragraph::line_count`, which is behind `unstable-rendered-line-info`.
//! Wrapping here instead makes the offset exact, the follow lock trivial, and
//! the wrap itself testable.

use crate::tui::state::worktree::SetupItem;
use std::collections::{BTreeMap, BTreeSet};

use ratatui::style::Style;
use robi_core::ids::{MessageId, ToolCallId};
use robi_core::message::ExecutionStatus;
use robi_core::message::{Message, Role};
use unicode_width::UnicodeWidthChar;

use crate::tui::state::composer;
use crate::tui::state::markdown;
use crate::tui::state::tool_card::{self, CardLine, CardLineKind};
use crate::tui::state::Phase;
use crate::tui::theme;

/// What one row is, which decides its style and its alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    /// A line of a user message's band: a raised surface.
    User,
    /// Assistant prose.
    Assistant,
    /// The heading row of a tool call's card: the call's description, or the
    /// tool's name. Muted, so it does not compete with the assistant's prose.
    ToolHeading,
    /// One body or subject line of a tool call's card.
    ToolCard,
    /// A card line that points somewhere instead of showing content, such as a
    /// `retrieve` card's way to its page. Muted, like a heading: it is not output.
    ToolHint,
    /// A line an edit adds. Tinted so a diff reads as a change, not prose.
    DiffAdd,
    /// A line an edit removes.
    DiffDel,
    /// A full-width divider, such as **Context compacted**.
    Divider,
    /// A rule across the frame between one turn and the next.
    Rule,
    /// The gray `Worked for 2m 5s` line under a closed turn.
    TurnFooter,
    /// Why the last turn failed, such as a provider's `400`: `! <message>` in the
    /// danger tone, under the turn it ended.
    TurnError,
    /// A blank line between turns.
    Spacer,
}

/// One selectable unit of the transcript: a message's band, or one of its calls.
///
/// A block is what the arrow keys move over, and what a key acts on. It is
/// addressed by message id rather than by row offset so a selection survives a
/// rewrap, a reload, or a row arriving underneath it. `call` is `None` for the
/// message's own prose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BlockRef {
    pub message: MessageId,
    pub call: Option<ToolCallId>,
}

impl BlockRef {
    /// The prose band of a message.
    pub fn message(message: MessageId) -> Self {
        Self {
            message,
            call: None,
        }
    }

    /// One tool call's card inside its message.
    pub fn call(message: MessageId, call: ToolCallId) -> Self {
        Self {
            message,
            call: Some(call),
        }
    }
}

/// One visual line of the transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub kind: RowKind,
    /// The block this row belongs to, when it belongs to one.
    ///
    /// A block is many rows; the selection moves block to block, and `reveal`
    /// finds one by its id, so the association is kept on the row rather than
    /// recomputed from the messages.
    pub block: Option<BlockRef>,
    /// The call this row belongs to is waiting on the user.
    ///
    /// Painted as an orange rail down the card's left edge, so a pause is visible
    /// without a modal and without being selected. Not derived in the view: the
    /// decision is a fact about the call, and the row is where the card already
    /// knows it.
    pub attention: bool,
    /// The whole line, which is what the width arithmetic counts.
    pub text: String,
    /// Styled byte ranges of `text`, sorted and non-overlapping.
    ///
    /// Empty means the view paints the row in the one tone its `RowKind` names.
    /// A tool card's `$` marker and every markdown span set their own: the
    /// range is into `text`, not extra text, so the row's width is the same
    /// however it is painted.
    pub spans: Vec<(std::ops::Range<usize>, Style)>,
}

impl Row {
    fn new(kind: RowKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            block: None,
            attention: false,
            text: text.into(),
            spans: Vec::new(),
        }
    }

    /// Attach the row to the block it belongs to.
    fn in_block(mut self, block: BlockRef) -> Self {
        self.block = Some(block);
        self
    }

    /// Mark the row as part of a call that is waiting on the user.
    fn attention(mut self, attention: bool) -> Self {
        self.attention = attention;
        self
    }

    /// Paint this row's rail in the mode's ink, when the turn carries one.
    /// One styled row: the text and the runs of tone inside it.
    pub(crate) fn styled(
        kind: RowKind,
        text: String,
        spans: Vec<(std::ops::Range<usize>, Style)>,
    ) -> Self {
        Self {
            kind,
            block: None,
            attention: false,
            text,
            spans,
        }
    }

    /// A row with one span drawn in `style`. `start` is a byte offset into
    /// `text`, `len` the span's length: the marker's, on a card's subject line.
    fn with_span(
        kind: RowKind,
        start: usize,
        len: usize,
        style: Style,
        text: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            block: None,
            attention: false,
            text: text.into(),
            spans: vec![(start..start + len, style)],
        }
    }

    fn spacer() -> Self {
        Self::new(RowKind::Spacer, "")
    }

    /// The rule between two turns.
    ///
    /// The text is empty: the view draws it to whatever width the frame has, so a
    /// rule never has to be rebuilt when the terminal is resized.
    fn rule() -> Self {
        Self::new(RowKind::Rule, "")
    }
}

/// The label the compaction divider shows.
pub const COMPACTION_LABEL: &str = "Context compacted";

/// How close to the last row still counts as following it.
///
/// The GUI's `FOLLOW_THRESHOLD` is 48 pixels, about three lines of prose. In
/// cells it is three rows.
pub const FOLLOW_THRESHOLD: usize = 3;

/// How many output lines a collapsed tool card shows before it truncates.
///
/// The card is a summary, not a reader. Shell output and file bodies run to
/// thousands of lines, and the transcript has to stay scrollable; `retrieve`
/// is the way back to the whole thing.
pub const MAX_TOOL_OUTPUT_LINES: usize = tool_card::MAX_TOOL_OUTPUT_LINES;

/// The widest a card's line is drawn while the card is collapsed, as a multiple
/// of the frame's width.
///
/// A tool result is often one line — a JSON body, a minified bundle, a
/// base64 blob — of thousands of cells. Wrapped, that is dozens of rows of one
/// band, and the rest of the turn is a page of scrolling away. Two widths is
/// long enough to read the shape of the line and short enough that it cannot
/// own the transcript. The cut belongs to the collapsed card only: an opened
/// card draws the line whole, and the detail view shows the whole body.
pub const CARD_LINE_FACTOR: usize = 2;

/// The widest a card's line may be, for a frame `width` cells across.
pub fn card_line_limit(width: usize) -> usize {
    width.saturating_mul(CARD_LINE_FACTOR)
}

/// Cut `text` to `limit` cells, marking the cut with an ellipsis.
///
/// Cells, not chars, so a run of wide characters is measured the way the band
/// draws it. `limit` includes the ellipsis, so the result is never wider than
/// what was asked for.
pub fn truncate_line(text: &str, limit: usize) -> String {
    if display_width(text) <= limit {
        return text.to_owned();
    }
    let room = limit.saturating_sub(1);
    let mut cut = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let cell = ch.width().unwrap_or(0);
        if used + cell > room {
            break;
        }
        cut.push(ch);
        used += cell;
    }
    cut.push('\u{2026}');
    cut
}

/// Cells of indent at the left of a row, inside its band.
///
/// One space, so the text is off the terminal's edge but a copied line is only
/// one space in. The band's own background runs through it, from the first
/// column to the last: the indent is part of the row's text, so it is padded with
/// the same tone as the text beside it and the surface never breaks.
pub const INDENT: usize = 1;

/// The cells a row's text may use, once the indent has taken its share.
fn inner_width(width: usize) -> usize {
    width.saturating_sub(INDENT)
}

/// One row of a band: the indent, the text, then the fill to `inner` cells.
///
/// The background is what says a band is a band, so the row is filled to the
/// content width however long its text is. The indent is a real space rather
/// than a painted gap, because it is what keeps the text off the edge.
fn band_line(text: &str, inner: usize) -> String {
    let pad = inner.saturating_sub(display_width(text));
    let mut line = String::with_capacity(INDENT + text.len() + pad);
    line.extend(std::iter::repeat_n(' ', INDENT));
    line.push_str(text);
    line.extend(std::iter::repeat_n(' ', pad));
    line
}

/// What a user message's attachments read as, one per row.
///
/// The peer of the composer's chip row and of the GUI's `AttachmentChip`. A text
/// file shows the same `name (1-10)` chip it wore before it was sent, so the same
/// file reads the same in both places. An image can only show its media type: the
/// stored `ImageAttachment` is `{ id, media_type }` — the bytes live in the
/// session's blob file and the name lived in the composer — so a terminal already
/// unable to draw the picture also cannot repeat its filename.
fn attachment_lines(message: &Message, inner: usize) -> Vec<String> {
    let chips: Vec<String> = message
        .files
        .iter()
        .map(|file| composer::file_chip(&file.name, file.start_line, file.end_line))
        .chain(
            message
                .images
                .iter()
                .map(|image| format!("[image, {}]", image.media_type)),
        )
        .collect();
    if chips.is_empty() {
        return Vec::new();
    }
    // Wrapped rather than cut: prose is cut for a table's sake, and a chip has no
    // columns to keep aligned.
    wrap_text(&chips.join("  "), inner)
}

/// One assistant row: the indent, the prose, and the fill.
///
/// The markdown renderer draws to `inner` columns, so the row is already that
/// wide's worth of text; `band_line` adds the indent and the fill. `spans` are
/// byte ranges into the row's own text, so every one of them shifts by the
/// indent: without that, a table's border or a bold run would land a character to
/// the left of where it belongs.
fn filled(mut row: Row, inner: usize) -> Row {
    for (range, _) in row.spans.iter_mut() {
        *range = range.start + INDENT..range.end + INDENT;
    }
    row.text = band_line(&row.text, inner);
    row
}

/// What the transcript renders beyond the messages themselves.
///
/// The expansion set is the persisted half: `~/.robi/tui.json` holds one key per
/// opened call. The originals are not persisted — they are fetched when a card
/// opens, because the expanded shell card shows the uncapped output the model
/// did not read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Render {
    /// Opened cards, by call id. Shared with `ViewState`.
    pub expanded: BTreeSet<String>,
    /// The uncompressed body of a compressed result, once fetched.
    pub originals: BTreeMap<ToolCallId, String>,
    /// The pid of a process holding this session's blob file, when one does.
    ///
    /// A tool result lives in that file, so a call whose result is missing renders
    /// this instead of an empty body. Not persisted: it is true of this moment.
    pub result_holder: Option<u32>,
}

impl Render {
    pub fn is_expanded(&self, call: ToolCallId) -> bool {
        self.expanded.contains(&call.to_string())
    }

    pub fn set_expanded(&mut self, call: ToolCallId, expanded: bool) {
        let key = call.to_string();
        if expanded {
            self.expanded.insert(key);
        } else {
            self.expanded.remove(&key);
        }
    }

    pub fn toggle(&mut self, call: ToolCallId) -> bool {
        let expanded = !self.is_expanded(call);
        self.set_expanded(call, expanded);
        expanded
    }
}

/// The open transcript: messages, their rows, and where the reader is.
#[derive(Debug, Clone, Default)]
pub struct Transcript {
    messages: Vec<Message>,
    rows: Vec<Row>,
    width: u16,
    /// The first visible row.
    offset: usize,
    /// How many rows the view has for the transcript.
    viewport: usize,
    /// Follow the last row as it grows.
    pinned: bool,
    phase: Phase,
    /// The generation the next reload is issued at. A `Transcript` outcome
    /// from an older one is dropped.
    generation: u64,
    /// Expansion flags and fetched originals.
    render: Render,
    /// The block the keyboard has selected, if any.
    ///
    /// Not persisted: a selection is a gesture, not a fact about the session.
    selection: Option<BlockRef>,
    /// Whether the last turn was open when the rows were built.
    ///
    /// The turn footer depends on it, so a phase change that does not flip it
    /// — Thinking to Responding — must not rebuild the rows.
    open_turn: bool,
    /// Why the last turn ended `Failed`, drawn as the transcript's last rows.
    ///
    /// The store has no row for a failure: the provider refused before anything
    /// was written. So it is held here until the next turn starts or the reader
    /// leaves the session, and a reload of the same session keeps it.
    turn_error: Option<String>,
    /// The worktree setup the held instruction waits for, drawn as a card
    /// after the last message while the session's tree is being made.
    worktree_setup: Option<SetupItem>,
    /// An instruction the runtime holds until the worktree is ready, with the
    /// number of user messages the transcript had when it was held. Drawn as a
    /// user band after the last message until a newer user message is stored,
    /// which is the held one arriving.
    held: Option<(String, usize)>,
}

impl Transcript {
    pub fn new() -> Self {
        Self {
            pinned: true,
            ..Self::default()
        }
    }

    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn pinned(&self) -> bool {
        self.pinned
    }

    pub fn set_phase(&mut self, phase: Phase) {
        if self.phase == phase {
            return;
        }
        let was_open = self.open_turn;
        self.phase = phase;
        // Only the footer cares, and only when the last turn opens or closes:
        // a delta that moves Thinking to Responding leaves the rows untouched.
        if was_open != self.last_turn_open() {
            self.rebuild();
        }
    }

    /// Whether the last turn is still going: a busy phase, or a pause with a
    /// call waiting on a decision.
    ///
    /// The same predicate the webview uses for `turnStillOpen`: a closed turn
    /// gets its `Worked for …` footer, an open one gets the activity line and
    /// gets it when it closes.
    pub fn last_turn_open(&self) -> bool {
        self.phase != Phase::Idle || !pending_calls(&self.messages).is_empty()
    }

    /// Replace the messages and rebuild. Keeps the follow lock.
    pub fn set_messages(&mut self, messages: Vec<Message>) {
        self.messages = messages;
        self.rebuild();
    }

    /// One stored row arrived: replace it by id, or append it.
    ///
    /// This is what `message_added` and `message_updated` land as, so the
    /// transcript never has to be rebuilt from a delta. A row that is already
    /// here is replaced in place, which keeps its position; a row that is not
    /// is the newest, so it goes at the end.
    pub fn upsert(&mut self, message: Message) {
        match self.messages.iter_mut().find(|row| row.id == message.id) {
            Some(existing) => *existing = message,
            None => self.messages.push(message),
        }
        self.rebuild();
    }

    /// Why the last turn failed, while it is still the last turn.
    pub fn turn_error(&self) -> Option<&str> {
        self.turn_error.as_deref()
    }

    /// Show, or with `None` drop, the failure row under the last turn.
    pub fn set_turn_error(&mut self, error: Option<String>) {
        if self.turn_error == error {
            return;
        }
        self.turn_error = error;
        self.rebuild();
    }

    /// Show, or with `None` drop, the worktree setup card after the last message.
    pub fn set_worktree_setup(&mut self, item: Option<SetupItem>) {
        if self.worktree_setup == item {
            return;
        }
        self.worktree_setup = item;
        self.rebuild();
    }

    pub fn worktree_setup(&self) -> Option<&SetupItem> {
        self.worktree_setup.as_ref()
    }

    /// Show, or with `None` drop, a held instruction as the last user band.
    /// `users` is how many user messages were stored when it was held.
    pub fn set_held(&mut self, held: Option<(String, usize)>) {
        if self.held == held {
            return;
        }
        self.held = held;
        self.rebuild();
    }

    /// The held instruction, while it is still drawn.
    pub fn held(&self) -> Option<&str> {
        self.held.as_ref().map(|(text, _)| text.as_str())
    }

    /// User messages in the transcript, not counting compaction summaries.
    pub fn user_count(&self) -> usize {
        self.messages
            .iter()
            .filter(|message| message.role == Role::User && !message.compaction)
            .count()
    }

    /// Drop the messages, for a session switch.
    pub fn clear(&mut self) {
        self.messages.clear();
        self.rows.clear();
        self.turn_error = None;
        self.worktree_setup = None;
        self.held = None;
        self.offset = 0;
        self.pinned = true;
        self.phase = Phase::Idle;
    }

    /// The terminal width changed. Rewraps only when it actually moved.
    /// The width the rows were wrapped to.
    ///
    /// The frame's content width, which is the terminal less the scrollbar's
    /// column while the bar is drawn.
    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn set_width(&mut self, width: u16) {
        if width == self.width {
            return;
        }
        self.width = width;
        self.rebuild();
    }

    /// The view's height changed, which changes the largest offset.
    pub fn set_viewport(&mut self, viewport: usize) {
        if viewport == self.viewport {
            return;
        }
        self.viewport = viewport.max(1);
        self.follow();
    }

    /// The next reload's generation.
    pub fn next_generation(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    fn rebuild(&mut self) {
        self.open_turn = self.last_turn_open();
        self.rows = build_rows_with_turns(&self.messages, self.width, &self.render, self.phase);
        // The held text has been stored once a newer user message is here.
        if self
            .held
            .as_ref()
            .is_some_and(|(_, users)| self.user_count() > *users)
        {
            self.held = None;
        }
        if let Some((text, _)) = &self.held {
            self.rows.extend(held_rows(text, usize::from(self.width)));
        }
        if let Some(item) = &self.worktree_setup {
            self.rows
                .extend(worktree_setup_rows(item, usize::from(self.width)));
        }
        if let Some(error) = &self.turn_error {
            self.rows
                .extend(turn_error_rows(error, usize::from(self.width)));
        }
        // A block that vanished cannot stay selected.
        if let Some(selected) = self.selection {
            if !self.rows.iter().any(|row| row.block == Some(selected)) {
                self.selection = None;
            }
        }
        self.follow();
    }

    /// The largest offset that still fills the viewport.
    fn max_offset(&self) -> usize {
        self.rows.len().saturating_sub(self.viewport)
    }

    /// Move to the last row when the reader is following.
    fn follow(&mut self) {
        if self.pinned {
            self.offset = self.max_offset();
        } else {
            self.offset = self.offset.min(self.max_offset());
        }
    }

    /// The rows the view paints.
    pub fn visible(&self) -> &[Row] {
        let end = (self.offset + self.viewport).min(self.rows.len());
        let start = self.offset.min(end);
        &self.rows[start..end]
    }

    /// Scroll by `delta` rows: negative is up, positive is down.
    pub fn scroll_by(&mut self, delta: isize) {
        let previous_offset = self.offset;
        let previous_rows = self.rows.len();
        let max = self.max_offset();
        let next = (self.offset as isize + delta).clamp(0, max as isize) as usize;
        self.offset = next;
        self.pinned = pinned_after_scroll(
            self.pinned,
            self.offset,
            previous_offset,
            self.rows.len(),
            previous_rows,
            self.viewport,
            FOLLOW_THRESHOLD,
        );
    }

    /// One screen up.
    pub fn page_up(&mut self) {
        self.scroll_by(-(self.viewport as isize));
    }

    /// One screen down.
    pub fn page_down(&mut self) {
        self.scroll_by(self.viewport as isize);
    }

    /// Half a screen up.
    pub fn half_page_up(&mut self) {
        self.scroll_by(-((self.viewport / 2) as isize));
    }

    /// Half a screen down.
    pub fn half_page_down(&mut self) {
        self.scroll_by((self.viewport / 2) as isize);
    }

    /// The first row.
    pub fn top(&mut self) {
        self.offset = 0;
        self.pinned = false;
    }

    /// The last row, which re-arms the follow lock.
    pub fn bottom(&mut self) {
        self.offset = self.max_offset();
        self.pinned = true;
    }

    // -- Expansion (dormant) ------------------------------------------------

    /// The render state, for the view and for `App` to mirror into `ViewState`.
    /// The pid of a process holding this session's blob file, when one does.
    ///
    /// A tool result lives in that file, so the card renders a line naming the pid
    /// instead of an empty body. `None` means this process owns the session, which
    /// is the normal case.
    pub fn set_result_holder(&mut self, pid: Option<u32>) {
        if self.render.result_holder == pid {
            return;
        }
        self.render.result_holder = pid;
        self.rebuild();
    }

    pub fn render(&self) -> &Render {
        &self.render
    }

    /// Adopt the persisted expansion set.
    ///
    /// **Dormant.** In-card expansion is replaced by the detail view, so nothing
    /// calls the mutators below; they and `Render.expanded` stay until that is a
    /// decision rather than a phase. Re-enabling is deleting these markers.
    #[allow(dead_code)]
    pub fn set_expanded(&mut self, expanded: BTreeSet<String>) {
        if self.render.expanded == expanded {
            return;
        }
        self.render.expanded = expanded;
        self.rebuild();
    }

    #[allow(dead_code)]
    pub fn is_expanded(&self, call: ToolCallId) -> bool {
        self.render.is_expanded(call)
    }

    /// Toggle one card and say what it became.
    #[allow(dead_code)]
    pub fn toggle_expanded(&mut self, call: ToolCallId) -> bool {
        let expanded = self.render.toggle(call);
        self.rebuild();
        expanded
    }

    /// Keep a fetched original for the detail view.
    pub fn set_original(&mut self, call: ToolCallId, text: String) {
        self.render.originals.insert(call, text);
        self.rebuild();
    }

    pub fn original(&self, call: ToolCallId) -> Option<&str> {
        self.render.originals.get(&call).map(String::as_str)
    }

    // -- Selection -----------------------------------------------------------

    /// The block the keyboard has selected.
    pub fn selection(&self) -> Option<BlockRef> {
        self.selection
    }

    /// The call the selection names, when the selected block is a card.
    pub fn selected_call(&self) -> Option<ToolCallId> {
        self.selection.and_then(|block| block.call)
    }

    /// Every block that has rows, in transcript order.
    fn blocks(&self) -> Vec<BlockRef> {
        let mut seen = BTreeSet::new();
        self.rows
            .iter()
            .filter_map(|row| row.block)
            .filter(|block| seen.insert(*block))
            .collect()
    }

    /// Move the selection by `delta` blocks.
    ///
    /// From nothing, `+1` selects the first block and `-1` the last: a reader who
    /// has never selected one reaches for the direction they are reading in. A
    /// walk stops at the ends rather than wrapping, so holding an arrow key does
    /// not teleport the reader across the turn.
    pub fn select(&mut self, delta: isize) {
        let blocks = self.blocks();
        if blocks.is_empty() {
            self.selection = None;
            return;
        }
        let current = self
            .selection
            .and_then(|selected| blocks.iter().position(|block| *block == selected));
        let next = match (current, delta.is_negative()) {
            (Some(index), false) => (index + delta as usize).min(blocks.len() - 1),
            (Some(index), true) => index.saturating_sub(delta.unsigned_abs()),
            (None, false) => 0,
            (None, true) => blocks.len() - 1,
        };
        self.select_block(blocks[next]);
    }

    /// Select a block by id, if it is still there, and bring it into view.
    pub fn select_block(&mut self, block: BlockRef) {
        if !self.rows.iter().any(|row| row.block == Some(block)) {
            return;
        }
        self.selection = Some(block);
        self.reveal(block);
    }

    /// Select the last block, which is what `Up` on an empty composer does: the
    /// reader is reaching for the newest thing without leaving the field.
    pub fn select_last(&mut self) -> Option<BlockRef> {
        let last = *self.blocks().last()?;
        self.select_block(last);
        Some(last)
    }

    /// Drop the selection, so the transcript keys are a no-op again.
    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// Scroll the minimum distance that puts `block` in view.
    ///
    /// Minimal on purpose: revealing a block that is already visible must not
    /// jump the reader out of the prose they were reading. Reaching the last row
    /// re-arms the follow lock, the same rule `End` follows.
    pub fn reveal(&mut self, block: BlockRef) {
        let Some(start) = self.rows.iter().position(|row| row.block == Some(block)) else {
            return;
        };
        if start < self.offset {
            self.offset = start;
        } else if start >= self.offset + self.viewport {
            self.offset = (start + 1).saturating_sub(self.viewport);
        }
        if self.offset >= self.max_offset() {
            self.offset = self.max_offset();
            self.pinned = true;
        } else {
            self.pinned = false;
        }
    }
}

/// Rows between the reader and the end of the transcript. Zero means the last
/// row is in view.
pub fn distance_from_bottom(offset: usize, rows: usize, viewport: usize) -> usize {
    rows.saturating_sub(offset + viewport)
}

/// Whether the transcript should stay pinned after a scroll.
///
/// A port of `src/features/chat/transcriptFollow.ts::pinnedAfterScroll`. A
/// taller list, such as a tool call arriving, is not the reader leaving the
/// end; an upward move that abandons the end is.
///
/// The upward test is `offset < previous_offset`, **not** the GUI's
/// `offset + 1 < previous_offset`. The GUI counts pixels, where a one-pixel
/// move is a rounding artefact; here one row is a gesture, and an arrow key
/// that cannot release the follow lock would snap back on the next frame. A
/// move that stays within [`FOLLOW_THRESHOLD`] of the end has already returned
/// above, so this only fires when the reader really has left the end.
pub fn pinned_after_scroll(
    pinned: bool,
    offset: usize,
    previous_offset: usize,
    rows: usize,
    previous_rows: usize,
    viewport: usize,
    threshold: usize,
) -> bool {
    if distance_from_bottom(offset, rows, viewport) <= threshold {
        return true;
    }
    if pinned && rows > previous_rows + 1 {
        return true;
    }
    if offset < previous_offset {
        return false;
    }
    pinned
}

/// Turn grouping, then one row per visual line.
///
/// Mirrors `src/features/chat/Transcript.tsx::groupTurns`: a turn starts at a
/// `Role::User` message or at the first message. A compaction summary is a
/// user message, so it starts its own turn and paints as a divider.
///
/// Every message — and every tool call, which is its own block — is separated
/// from the next by one blank row. Separating in one place is what keeps the
/// spacing even: a block never supplies its own leading or trailing blank, so
/// two tool calls cannot end up two rows apart while a message pair is one.
pub fn build_rows(messages: &[Message], width: u16) -> Vec<Row> {
    build_rows_with(messages, width, &Render::default(), Phase::Idle)
}

/// [`build_rows_with`] plus the gray footer under each closed turn.
///
/// A separate entry point rather than a flag on the one above, so the block
/// renderer stays a pure function of the messages and the card state: the footer
/// is about a *turn*, and only the transcript assembled from rows knows whether
/// the last one is still going.
///
/// `phase` is the open turn's phase, and it decides two things a call's card
/// cannot know from the message alone: whether a `pending` call is a question
/// (`needs_decision`) or work in progress, and whether the last turn is open.
pub fn build_rows_with_turns(
    messages: &[Message],
    width: u16,
    render: &Render,
    phase: Phase,
) -> Vec<Row> {
    let rows = build_rows_with(messages, width, render, phase);
    // A pause is an idle phase with calls still waiting, so the last turn is
    // open in either case.
    let open_last = phase != Phase::Idle || !pending_calls(messages).is_empty();
    with_turn_footers(rows, messages, open_last)
}

/// Insert one `Worked for …` row at the end of every closed turn.
///
/// The duration is the gap between the turn's first and last message ids, which
/// are UUIDv7s: the webview computes the same thing from the same two ids, so the
/// two front ends agree without the store keeping a duration it does not have.
/// A turn with one message has no gap to report, and a compaction divider is not
/// a turn.
fn with_turn_footers(rows: Vec<Row>, messages: &[Message], open_last: bool) -> Vec<Row> {
    let turns = turns(messages);
    if turns.is_empty() {
        return rows;
    }
    let turn_of: std::collections::HashMap<MessageId, usize> = turns
        .iter()
        .flat_map(|turn| turn.messages.iter().map(move |id| (*id, turn.index)))
        .collect();

    // The last row of each turn, which is where its footer goes.
    let mut ends: Vec<Option<usize>> = vec![None; turns.len()];
    for (index, row) in rows.iter().enumerate() {
        if let Some(block) = row.block {
            if let Some(turn) = turn_of.get(&block.message) {
                ends[*turn] = Some(index);
            }
        }
    }

    let mut out = rows;
    // Backwards, so an insertion never moves a position still to be used.
    for turn in turns.iter().rev() {
        let Some(end) = ends[turn.index] else {
            continue;
        };
        if turn.divider {
            continue;
        }
        if turn.index + 1 == turns.len() && open_last {
            continue;
        }
        let Some(label) = worked_label(turn.start, turn.end) else {
            continue;
        };
        // One blank row first, the same one the transcript keeps between blocks:
        // the footer is a footnote to the turn, not its last sentence.
        out.insert(end + 1, Row::spacer());
        out.insert(end + 2, Row::new(RowKind::TurnFooter, label));
    }
    out
}

/// The failure under the last turn: a blank row, then `! <message>` wrapped to the
/// frame. Every line of the message is kept: a provider's reason is the one
/// thing that says what to change, and a cut would drop the end of it.
fn turn_error_rows(error: &str, width: usize) -> Vec<Row> {
    let text = format!("! {}", error.trim());
    let mut rows = vec![Row::spacer()];
    rows.extend(
        wrap_text(&text, inner_width(width.max(8)))
            .into_iter()
            .map(|line| Row::new(RowKind::TurnError, line)),
    );
    rows
}

/// A held instruction: the same band a stored user message gets, without a
/// block, since there is no stored message to act on yet.
fn held_rows(text: &str, width: usize) -> Vec<Row> {
    let inner = inner_width(width.max(8));
    let mut rows = vec![Row::spacer(), Row::new(RowKind::User, band_line("", inner))];
    for line in wrap_text(text, inner) {
        rows.push(Row::new(RowKind::User, band_line(&line, inner)));
    }
    rows.push(Row::new(RowKind::User, band_line("", inner)));
    rows
}

/// The worktree setup card: a band like a tool call's, with the phase as its
/// heading and `$ <command> (1/2)` as its subject. No block: it is not a
/// message, so the selection never lands on it.
fn worktree_setup_rows(item: &SetupItem, width: usize) -> Vec<Row> {
    let inner = inner_width(width.max(8));
    let mut rows = vec![
        Row::spacer(),
        Row::new(RowKind::ToolCard, band_line("", inner)),
    ];
    for line in wrap_text(&item.heading, inner) {
        rows.push(Row::new(RowKind::ToolHeading, band_line(&line, inner)));
    }
    if let Some(command) = &item.command {
        rows.push(Row::new(RowKind::ToolCard, band_line("", inner)));
        let subject = match &item.count {
            Some(count) => format!("$ {command}  {count}"),
            None => format!("$ {command}"),
        };
        for (index, line) in wrap_text(&subject, inner).into_iter().enumerate() {
            if index == 0 {
                let text = band_line(&line, inner);
                let start = text.find(&line).unwrap_or(0);
                rows.push(Row::with_span(
                    RowKind::ToolCard,
                    start,
                    1,
                    theme::tool_card_marker(),
                    text,
                ));
            } else {
                rows.push(Row::new(
                    RowKind::ToolCard,
                    band_line(&format!("  {line}"), inner),
                ));
            }
        }
    }
    rows.push(Row::new(RowKind::ToolCard, band_line("", inner)));
    rows
}

/// One turn: the messages from a user message to the row before the next one.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Turn {
    index: usize,
    messages: Vec<MessageId>,
    start: MessageId,
    end: MessageId,
    /// The turn is a compaction divider, which has no duration to report.
    divider: bool,
}

fn turns(messages: &[Message]) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    for message in messages {
        let starts = message.role == Role::User;
        if starts || turns.is_empty() {
            turns.push(Turn {
                index: turns.len(),
                messages: Vec::new(),
                start: message.id,
                end: message.id,
                divider: starts && message.compaction,
            });
        }
        let turn = turns.last_mut().expect("a turn was just ensured");
        if starts {
            // The first message of the turn is its start, whatever the id order.
            turn.start = message.id;
        }
        turn.end = message.id;
        turn.messages.push(message.id);
    }
    turns
}

/// `Worked for 2m 5s`, or `None` when the two ids are not UUIDv7s or do not
/// bracket a positive span.
///
/// One message is not a turn's work: a caller that passes the same id twice gets
/// `None` rather than `Worked for 1s`.
pub fn worked_label(start: MessageId, end: MessageId) -> Option<String> {
    if start == end {
        return None;
    }
    let start = id_millis(start)?;
    let end = id_millis(end)?;
    if end < start {
        return None;
    }
    let millis = end - start;
    let seconds = std::cmp::max(1, (millis + 500) / 1000);
    Some(format!(
        "Worked for {}",
        crate::tui::state::activity::format_elapsed(seconds)
    ))
}

/// The millisecond timestamp a UUIDv7 leads with.
fn id_millis(id: MessageId) -> Option<u64> {
    let (seconds, nanos) = id.as_uuid().get_timestamp()?.to_unix();
    Some(seconds * 1000 + u64::from(nanos / 1_000_000))
}

/// Every call a transcript is waiting on, in row order.
///
/// The calls a loaded transcript is still waiting on: pending approval and not
/// yet started.
///
/// This is the **pause** predicate — what makes a turn stopped rather than
/// running — and it is deliberately phase-free: a transcript loaded by a fresh
/// process has no phase yet, and a pause restored from the database has to be
/// found from the rows alone. What a card *says* is a different question, and it
/// needs the phase: see [`tool_card::needs_decision`].
pub fn pending_calls(messages: &[Message]) -> Vec<ToolCallId> {
    messages
        .iter()
        .flat_map(|message| message.tool_calls.iter())
        .filter(|call| {
            call.approval_status == robi_core::message::ApprovalStatus::Pending
                && call.execution_status == ExecutionStatus::NotStarted
        })
        .map(|call| call.id)
        .collect()
}

/// [`build_rows`] with the expansion set and the fetched originals.
pub fn build_rows_with(
    messages: &[Message],
    width: u16,
    render: &Render,
    phase: Phase,
) -> Vec<Row> {
    let width = usize::from(width).max(1);
    // Every block is tagged with what it is, because the arrows move over blocks
    // and a key acts on the selected one. A compaction divider is not a block: it
    // has nothing to act on.
    let mut blocks: Vec<Vec<Row>> = Vec::new();
    for message in messages {
        let prose = BlockRef::message(message.id);
        match message.role {
            Role::User => {
                if message.compaction {
                    blocks.push(vec![Row::new(RowKind::Divider, COMPACTION_LABEL)]);
                    continue;
                }
                // A band like a tool card's: `--bg-user` from the first column to
                // the last, with nothing drawn in front of the text.
                let inner = inner_width(width);
                let mut block = vec![Row::new(RowKind::User, band_line("", inner)).in_block(prose)];
                // What the message carries, above what it says — the same order
                // the composer draws them in, so a sent attachment is where the
                // reader last saw it.
                for line in attachment_lines(message, inner) {
                    block.push(Row::new(RowKind::User, band_line(&line, inner)).in_block(prose));
                }
                for line in wrap_text(&message.content, inner) {
                    block.push(Row::new(RowKind::User, band_line(&line, inner)).in_block(prose));
                }
                block.push(Row::new(RowKind::User, band_line("", inner)).in_block(prose));
                blocks.push(block);
            }
            Role::Assistant => {
                if !message.content.trim().is_empty() {
                    // Markdown, not raw text: the assistant writes headings,
                    // lists, tables and code, and a terminal that shows the
                    // source characters is showing the author's markup rather
                    // than the document.
                    //
                    // Prose on the canvas: no band, so the text tone is the only
                    // thing that separates a reply from the turn above it.
                    let inner = inner_width(width);
                    blocks.push(
                        markdown::rows(&message.content, inner)
                            .into_iter()
                            .map(|row| row.in_block(prose))
                            .map(|row| filled(row, inner))
                            .collect(),
                    );
                }
                // One block per call, so each gets its own blank line and its own
                // place in the selection.
                for call in &message.tool_calls {
                    blocks.push(tool_card_rows(
                        call,
                        width,
                        render,
                        phase,
                        BlockRef::call(message.id, call.id),
                    ));
                }
            }
            // A tool result's body lives on the card above it.
            Role::Tool => {}
        }
    }

    let mut rows = Vec::new();
    for block in blocks {
        if block.is_empty() {
            continue;
        }
        if !rows.is_empty() {
            rows.push(Row::spacer());
            // A turn opens on the user's band. With no rail down its left edge,
            // the rule is the boundary: one line across the frame, then the band.
            if block[0].kind == RowKind::User {
                rows.push(Row::rule());
            }
        }
        rows.extend(block);
    }
    rows
}

/// One card per tool call: a raised band, no border.
///
/// A block rather than a bare line, because a call is a unit: the reader wants
/// to see what ran and what came back together. The band is the grouping — a
/// lighter background against the canvas — with no box-drawing characters, so
/// it reads as a surface rather than a table cell. Padding above and below sets
/// one command apart from the next.
///
/// The rows are generated here, in the pre-wrapped set, rather than drawn by
/// `Block` in the view: a card then still counts as exactly the rows it
/// occupies, which is what keeps the scroll offset row-exact.
///
/// What the card *says* is `tool_card`'s job. This only wraps it, tints it, and
/// tags every row with the call's block so the selection and `reveal` can find
/// it.
fn tool_card_rows(
    call: &robi_core::message::ToolCall,
    width: usize,
    render: &Render,
    phase: Phase,
    block: BlockRef,
) -> Vec<Row> {
    let width = width.max(8);
    let inner = inner_width(width);
    let id = call.id;
    let expanded = render.is_expanded(id);
    // A collapsed card cuts a line that would otherwise wrap into the rest of
    // the turn; an opened one draws it whole, so `Enter` is the way to the rest.
    let limit = (!expanded).then(|| card_line_limit(width));
    let card = tool_card::card(call, phase, expanded, render.result_holder);
    // A call the loop is waiting on for an answer — not one that is merely next
    // in line. `needs_decision` adds the phase, which is the difference between a
    // question and a shell command that will run the moment it is its turn.
    let attention = tool_card::needs_decision(call, phase);
    let mut rows = Vec::new();

    // One row of padding at the top, inside the band.
    rows.push(
        Row::new(RowKind::ToolCard, band_line("", inner))
            .in_block(block)
            .attention(attention),
    );

    // The heading: `# what ran`. Muted, so it reads as a label — except for the
    // words that ask for a decision, which the view tints, because they are the one
    // thing on the card a person has to act on.
    let heading = match limit {
        // Collapsed, the heading is one row, and a cut takes the label's end
        // rather than the question: `requires approval` is the part to act on.
        Some(_) => vec![fit_heading(&card.heading_line(), inner)],
        None => wrap_text(&card.heading_line(), inner),
    };
    for line in heading {
        rows.push(
            Row::new(RowKind::ToolHeading, band_line(&line, inner))
                .in_block(block)
                .attention(attention),
        );
    }

    let body = body_lines(call, &card, render, expanded);

    // Everything below the heading is the contents, one blank row down.
    if card.subject.is_some() || !body.is_empty() {
        rows.push(
            Row::new(RowKind::ToolCard, band_line("", inner))
                .in_block(block)
                .attention(attention),
        );
    }

    if let Some(subject) = &card.subject {
        let marker = card.marker;
        let first = format!("{marker} {subject}");
        for (index, line) in wrap_text(&fitted(&first, limit), inner)
            .into_iter()
            .enumerate()
        {
            if index == 0 {
                // The marker gets its own, quieter tone. Its offset is where
                // the text starts inside the row's padding.
                let text = band_line(&line, inner);
                let start = text.find(&line).unwrap_or(0);
                rows.push(
                    Row::with_span(
                        RowKind::ToolCard,
                        start,
                        marker.len_utf8(),
                        theme::tool_card_marker(),
                        text,
                    )
                    .in_block(block)
                    .attention(attention),
                );
            } else {
                // Continuation lines line up under the text, not the marker.
                rows.push(
                    Row::new(RowKind::ToolCard, band_line(&format!("  {line}"), inner))
                        .in_block(block)
                        .attention(attention),
                );
            }
        }
    }

    if !body.is_empty() {
        if card.subject.is_some() {
            rows.push(
                Row::new(RowKind::ToolCard, band_line("", inner))
                    .in_block(block)
                    .attention(attention),
            );
        }
        for line in &body {
            // No indent: the output starts in the same column as `#` and `$`.
            let kind = match line.kind {
                CardLineKind::DiffAdd => RowKind::DiffAdd,
                CardLineKind::DiffDel => RowKind::DiffDel,
                CardLineKind::Hint => RowKind::ToolHint,
                _ => RowKind::ToolCard,
            };
            for wrapped in wrap_text(&fitted(&line.text, limit), inner) {
                rows.push(
                    Row::new(kind, band_line(&wrapped, inner))
                        .in_block(block)
                        .attention(attention),
                );
            }
        }
    }

    // One row of padding at the bottom, mirroring the top.
    rows.push(
        Row::new(RowKind::ToolCard, band_line("", inner))
            .in_block(block)
            .attention(attention),
    );
    rows
}

/// The card's body: the parsed lines, plus the fetched original when the card is
/// opened over a compressed result.
///
/// A shell or MCP result may have been compressed before it was stored, so the
/// transcript holds a summary the model read and the original is elsewhere. Only
/// an opened card pays for it, and the fetch itself belongs to `App`.
fn body_lines(
    call: &robi_core::message::ToolCall,
    card: &tool_card::Card,
    render: &Render,
    expanded: bool,
) -> Vec<CardLine> {
    if expanded && (call.name == "shell" || call.name.starts_with("mcp_")) {
        if let Some(original) = render.originals.get(&call.id) {
            let mut lines: Vec<CardLine> = original.lines().map(CardLine::body).collect();
            let limit = tool_card::MAX_EXPANDED_TOOL_LINES;
            if lines.len() > limit {
                let hidden = lines.len() - limit;
                lines.truncate(limit);
                lines.push(more_line(hidden));
            }
            return lines;
        }
    }
    let mut lines = card.lines.clone();
    if card.hidden > 0 {
        lines.push(more_line(card.hidden));
    }
    lines
}

/// `text`, cut to the card's limit when it has one.
/// `heading` cut to `limit` cells, keeping a `· requires approval` tail whole.
///
/// Without a tail, or with too little room for one, it is cut from the end
/// like any other card line.
fn fit_heading(heading: &str, limit: usize) -> String {
    if display_width(heading) <= limit {
        return heading.to_owned();
    }
    let marker = format!(" \u{b7} {}", tool_card::REQUIRES_APPROVAL);
    if let Some(at) = heading.rfind(&marker) {
        let tail = &heading[at..];
        let room = limit.saturating_sub(display_width(tail));
        // `# ` and at least a few cells of label, or the label is noise.
        if room >= 6 {
            return format!("{}{tail}", truncate_line(&heading[..at], room));
        }
    }
    truncate_line(heading, limit)
}

fn fitted(text: &str, limit: Option<usize>) -> String {
    match limit {
        Some(limit) => truncate_line(text, limit),
        None => text.to_owned(),
    }
}

fn more_line(hidden: usize) -> CardLine {
    CardLine {
        kind: CardLineKind::More,
        text: format!("\u{2026} (+{hidden} more lines)"),
    }
}

/// Cells, not chars: a wide character occupies two columns.
pub fn display_width(text: &str) -> usize {
    text.chars().filter_map(|c| c.width()).sum()
}

/// Wrap `text` to `width` cells.
///
/// Breaks at a space where one is available and hard-splits a token wider than
/// the whole row. Cells, not chars, so a wide character cannot overflow the
/// frame. No character is dropped except the single space a break replaces.
pub fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for hard_line in text.split('\n') {
        let cells: Vec<(char, Style)> = hard_line.chars().map(|c| (c, Style::default())).collect();
        for chunk in split_cells(&cells, width) {
            rows.push(chunk.into_iter().map(|(c, _)| c).collect());
        }
    }
    if rows.is_empty() {
        rows.push(String::new());
    }
    rows
}

/// Split one line of characters into rows of at most `width` cells.
///
/// The one wrap algorithm: the plain-text path and the markdown path both go
/// through it, so a hard split behaves the same whether or not the line is
/// styled. Each character carries its own style so a wrapped row can carry the
/// tone of the source span it came from.
pub(crate) fn split_cells(cells: &[(char, Style)], width: usize) -> Vec<Vec<(char, Style)>> {
    let width = width.max(1);
    if cells.is_empty() {
        return vec![Vec::new()];
    }
    let mut rows = Vec::new();
    let mut row: Vec<(char, Style)> = Vec::new();
    let mut row_width = 0usize;
    let mut break_at: Option<usize> = None;
    for &(ch, style) in cells {
        let cell = ch.width().unwrap_or(0);
        while row_width + cell > width && !row.is_empty() {
            match break_at {
                Some(index) if index > 0 => {
                    rows.push(row[..index].to_vec());
                    let rest = row.split_off(index + 1);
                    row = rest;
                }
                _ => {
                    rows.push(std::mem::take(&mut row));
                }
            }
            row_width = row.iter().map(|(c, _)| c.width().unwrap_or(0)).sum();
            break_at = row.iter().position(|(c, _)| *c == ' ');
        }
        if ch == ' ' {
            break_at = Some(row.len());
        }
        row.push((ch, style));
        row_width += cell;
    }
    if !row.is_empty() {
        rows.push(row);
    }
    rows
}

/// One row of styled text: the characters, and the runs of tone inside them.
///
/// Adjacent characters in the same style become one span, so a paragraph with
/// one bold word carries three spans and not one per character.
pub(crate) fn styled_row(
    cells: Vec<(char, Style)>,
) -> (String, Vec<(std::ops::Range<usize>, Style)>) {
    let mut text = String::new();
    let mut spans: Vec<(std::ops::Range<usize>, Style)> = Vec::new();
    for (ch, style) in cells {
        let start = text.len();
        text.push(ch);
        let end = text.len();
        match spans.last_mut() {
            Some((range, last)) if *last == style && range.end == start => range.end = end,
            _ => spans.push((start..end, style)),
        }
    }
    (text, spans)
}

#[cfg(test)]
mod tests {
    use robi_core::ids::ToolCallId;
    use robi_core::message::{ApprovalStatus, ExecutionStatus, ToolCall};

    use super::*;

    /// A row's text, trimmed of the fill: what the eye reads.
    fn content(row: &Row) -> &str {
        row.text.trim()
    }

    /// The column a row's text starts in, counted in chars.
    fn indent(row: &Row) -> usize {
        row.text.chars().count() - row.text.trim_start().chars().count()
    }

    fn texts(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(content).collect()
    }

    /// The rows grouped into blocks: a spacer is the boundary, not content.
    fn blocks(rows: &[Row]) -> Vec<Vec<Row>> {
        let mut blocks: Vec<Vec<Row>> = Vec::new();
        for row in rows {
            if row.kind == RowKind::Spacer {
                blocks.push(Vec::new());
                continue;
            }
            match blocks.last_mut() {
                Some(block) => block.push(row.clone()),
                None => blocks.push(vec![row.clone()]),
            }
        }
        blocks.retain(|block| !block.is_empty());
        blocks
    }

    /// A block's shape as one letter per row: which kinds it is made of.
    fn shape(block: &[Row]) -> String {
        block
            .iter()
            .map(|row| match row.kind {
                RowKind::User => 'u',
                RowKind::Assistant => 'a',
                RowKind::ToolHeading => 'h',
                RowKind::ToolCard => 'c',
                RowKind::ToolHint => '?',
                RowKind::DiffAdd => '+',
                RowKind::DiffDel => '-',
                RowKind::Divider => 'd',
                RowKind::TurnFooter => 'f',
                RowKind::TurnError => '!',
                RowKind::Rule => '=',
                RowKind::Spacer => ' ',
            })
            .collect()
    }

    #[test]
    fn a_turn_starts_at_every_user_message() {
        let messages = vec![
            Message::user("first"),
            Message::assistant("a one"),
            Message::assistant("a two"),
            Message::user("second"),
            Message::assistant("a three"),
        ];
        let rows = build_rows(&messages, 40);
        // One block per message, one blank row between them.
        let groups = blocks(&rows);
        assert_eq!(
            groups.iter().map(|g| shape(g)).collect::<Vec<_>>(),
            vec!["uuu", "a", "a", "=uuu", "a"],
            "a user message is a three-row band; an assistant message is prose"
        );
        assert_eq!(
            rows.iter()
                .filter(|row| row.kind == RowKind::Spacer)
                .count(),
            4,
            "one blank line between each of the five messages, none before the first"
        );
        // Each band's middle row carries the text. A turn opens with the rule that
        // separates it from the turn above, so the band is one row further down.
        assert_eq!(texts(&groups[0])[1], "first");
        assert_eq!(texts(&groups[3]), vec!["", "", "second", ""]);
    }

    #[test]
    fn a_compaction_summary_starts_its_own_turn_as_a_divider() {
        let messages = vec![
            Message::user("early"),
            Message::assistant("reply"),
            Message::summary("what happened so far"),
            Message::user("later"),
        ];
        let rows = build_rows(&messages, 40);
        assert_eq!(
            blocks(&rows).iter().map(|g| shape(g)).collect::<Vec<_>>(),
            vec!["uuu", "a", "d", "=uuu"],
            "each message is its own block, the divider included"
        );
        assert_eq!(texts(&blocks(&rows)[2]), vec![COMPACTION_LABEL]);
        let dividers: Vec<&Row> = rows
            .iter()
            .filter(|row| row.kind == RowKind::Divider)
            .collect();
        assert_eq!(dividers.len(), 1);
        assert_eq!(
            dividers[0].text, COMPACTION_LABEL,
            "the summary body is hidden; the divider is the whole turn"
        );
    }

    /// A call with a result, at the status the card header shows.
    fn call(name: &str, args: serde_json::Value, result: serde_json::Value) -> ToolCall {
        let mut call = ToolCall::new(name, args);
        call.approval_status = ApprovalStatus::Approved;
        call.execution_status = ExecutionStatus::Succeeded;
        call.result = Some(result);
        call
    }

    #[test]
    fn a_tool_call_renders_as_a_band_without_a_border() {
        let call = call(
            "read_file",
            serde_json::json!({ "path": "a.rs" }),
            serde_json::json!("fn main() {}"),
        );
        let id = call.id;
        let messages = vec![
            Message::user("look"),
            Message::assistant_with_tool_calls("", vec![call]),
            Message::tool_result(ToolCallId::from_uuid(id.as_uuid()), "fn main() {}"),
        ];
        let rows = build_rows(&messages, 40);
        let card: Vec<&Row> = rows
            .iter()
            .filter(|row| matches!(row.kind, RowKind::ToolHeading | RowKind::ToolCard))
            .collect();

        // Padding row, heading, gap, subject, gap, body, padding row.
        assert_eq!(card.len(), 7, "{card:?}");
        assert_eq!(content(card[0]), "", "one row of padding at the top");
        assert_eq!(card[1].kind, RowKind::ToolHeading);
        assert_eq!(content(card[1]), "# read_file", "the heading");
        assert_eq!(content(card[2]), "", "a gap under the heading");
        assert_eq!(content(card[3]), "> a.rs", "the subject");
        assert_eq!(content(card[4]), "", "a gap before the output");
        assert_eq!(content(card[5]), "fn main() {}", "the body");
        assert_eq!(content(card[6]), "", "one row of padding at the bottom");

        // No drawn *border*, and nothing in front of the text but the one-cell
        // indent. The band's background reaches the frame's edge either side.
        for row in &card {
            for border in ['\u{250c}', '\u{2510}', '\u{2514}', '\u{2518}'] {
                assert!(
                    !row.text.contains(border),
                    "no drawn border at all: {:?}",
                    row.text
                );
            }
        }
        assert_eq!(
            card[1].text,
            format!("{:<40}", " # read_file"),
            "one cell of indent, then the heading"
        );

        assert!(
            !rows.iter().any(|row| row.text.contains("the file")),
            "the Role::Tool body is not rendered; the card owns the result"
        );
    }

    #[test]
    fn each_call_gets_its_own_card() {
        let first = call(
            "shell",
            serde_json::json!({ "command": "one" }),
            serde_json::json!({ "stdout": "first out" }),
        );
        let second = call(
            "shell",
            serde_json::json!({ "command": "two" }),
            serde_json::json!({ "stdout": "second out" }),
        );
        let messages = vec![
            Message::user("both"),
            Message::assistant_with_tool_calls("", vec![first, second]),
        ];
        let rows = build_rows(&messages, 40);
        let headings: Vec<&str> = rows
            .iter()
            .filter(|row| row.kind == RowKind::ToolHeading)
            .map(content)
            .collect();
        assert_eq!(headings, vec!["# shell", "# shell"], "two separate cards");

        let texts: Vec<&str> = rows
            .iter()
            .filter(|row| matches!(row.kind, RowKind::ToolHeading | RowKind::ToolCard))
            .map(content)
            .collect();
        let first_body = texts
            .iter()
            .position(|text| *text == "first out")
            .expect("the first body");
        let second_heading = texts
            .iter()
            .rposition(|text| *text == "# shell")
            .expect("the second heading");
        assert!(
            second_heading > first_body,
            "the second card starts after the first one ends: {texts:?}"
        );
    }

    #[test]
    fn a_collapsed_card_cuts_a_line_that_would_own_the_transcript() {
        // A JSON result arrives as one line of thousands of cells. Wrapped, it
        // was dozens of rows of one band, and the next card was a page away.
        let width = 40u16;
        // One line, as a minified body arrives.
        let json = format!("[{}]", "{\"a\":1},".repeat(400));
        let call = call(
            "read_file",
            serde_json::json!({ "path": "package.json" }),
            serde_json::Value::String(json),
        );
        let id = call.id;
        let messages = vec![Message::assistant_with_tool_calls("", vec![call])];
        let rows = build_rows(&messages, width);

        let limit = card_line_limit(usize::from(width));
        assert_eq!(limit, 80, "two widths");
        assert!(
            rows.iter()
                .all(|row| display_width(&row.text) <= usize::from(width)),
            "every row still fits the frame"
        );
        assert!(
            rows.iter().any(|row| content(row).ends_with('\u{2026}')),
            "the cut is marked: {:#?}",
            texts(&rows)
        );
        // Two widths into rows of `inner` cells each: the band cannot be taller.
        let rows_for_body = rows.len();
        assert!(
            rows_for_body <= 12,
            "a 4800-cell line costs a handful of rows, not a page: {rows_for_body}"
        );

        // Opened, the same call draws the line whole.
        let mut render = Render::default();
        render.set_expanded(id, true);
        let opened = build_rows_with(&messages, width, &render, Phase::Idle);
        assert!(
            opened.len() > rows_for_body,
            "the opened card shows the rest: {} vs {rows_for_body}",
            opened.len()
        );
    }

    #[test]
    fn a_cut_heading_keeps_requires_approval_on_one_row() {
        let mut held = call(
            "shell",
            serde_json::json!({ "command": "ls", "description": "d".repeat(50) }),
            serde_json::Value::Null,
        );
        held.result = None;
        held.execution_status = robi_core::message::ExecutionStatus::NotStarted;
        held.approval_status = robi_core::message::ApprovalStatus::Pending;
        let rows = build_rows(&[Message::assistant_with_tool_calls("", vec![held])], 40);
        let headings: Vec<&str> = rows
            .iter()
            .filter(|row| row.kind == RowKind::ToolHeading)
            .map(content)
            .collect();
        assert_eq!(headings.len(), 1, "one row: {headings:?}");
        assert!(
            headings[0].ends_with(&format!("\u{2026} \u{b7} {}", tool_card::REQUIRES_APPROVAL)),
            "the label is cut, the question is not: {headings:?}"
        );
        assert!(display_width(headings[0]) <= 39, "{headings:?}");
    }

    #[test]
    fn a_turn_error_is_the_last_row_until_it_is_cleared() {
        let mut transcript = Transcript::new();
        transcript.set_width(30);
        transcript.set_viewport(20);
        transcript.set_messages(vec![Message::user("hi")]);
        transcript.set_turn_error(Some(
            "provider error: 400 Bad Request: bad tool id".to_owned(),
        ));
        let kinds: Vec<RowKind> = transcript.rows().iter().map(|row| row.kind).collect();
        let errors: Vec<&str> = transcript
            .rows()
            .iter()
            .filter(|row| row.kind == RowKind::TurnError)
            .map(|row| row.text.as_str())
            .collect();
        assert!(errors.len() > 1, "wrapped, not cut: {errors:?}");
        assert!(errors[0].starts_with("! provider error"), "{errors:?}");
        assert_eq!(kinds.last(), Some(&RowKind::TurnError));

        // A reload of the same session keeps it.
        transcript.set_messages(vec![Message::user("hi")]);
        assert!(transcript.turn_error().is_some());

        transcript.set_turn_error(None);
        assert!(!transcript
            .rows()
            .iter()
            .any(|row| row.kind == RowKind::TurnError));

        transcript.set_turn_error(Some("x".to_owned()));
        transcript.clear();
        assert_eq!(transcript.turn_error(), None, "a session switch drops it");
    }

    #[test]
    fn a_long_subject_and_heading_are_cut_too() {
        let command = "echo ".to_owned() + &"x".repeat(400);
        let call = call(
            "shell",
            // A title, so it is the heading, but wider than the frame.
            serde_json::json!({ "command": command, "description": "d".repeat(55) }),
            serde_json::json!({ "stdout": "ok" }),
        );
        let rows = build_rows(&[Message::assistant_with_tool_calls("", vec![call])], 40);
        let limit = card_line_limit(40);
        for row in &rows {
            let text = content(row);
            assert!(
                display_width(text) <= limit.min(40),
                "row is wider than the frame: {text:?}"
            );
        }
        let headings: Vec<&str> = rows
            .iter()
            .filter(|row| row.kind == RowKind::ToolHeading)
            .map(content)
            .collect();
        assert!(
            headings
                .last()
                .is_some_and(|text| text.ends_with('\u{2026}')),
            "the heading is cut, and the cut is marked: {headings:?}"
        );
        assert!(
            rows.iter()
                .filter(|row| row.kind == RowKind::ToolCard)
                .any(|row| content(row).starts_with("$ echo")),
            "the subject still names what ran"
        );
    }

    #[test]
    fn a_line_inside_the_limit_is_left_alone() {
        let text = "short enough";
        assert_eq!(truncate_line(text, 40), text);
        assert_eq!(truncate_line(text, text.chars().count()), text);
    }

    #[test]
    fn a_cut_measures_cells_so_a_wide_run_cannot_overflow() {
        // Two cells each: the limit counts cells, and it includes the ellipsis.
        let cut = truncate_line(&"\u{4e2d}".repeat(50), 10);
        assert_eq!(display_width(&cut), 9, "{cut:?}");
        assert!(cut.ends_with('\u{2026}'));
    }

    #[test]
    fn the_card_reads_heading_gap_subject_gap_output() {
        let call = call(
            "shell",
            serde_json::json!({ "command": "cat test.txt", "description": "Shell" }),
            serde_json::json!({ "stdout": "the contents" }),
        );
        let rows = build_rows(&[Message::assistant_with_tool_calls("", vec![call])], 40);
        let shape_of: Vec<String> = rows
            .iter()
            .map(|row| {
                let kind = match row.kind {
                    RowKind::ToolHeading => "heading",
                    RowKind::ToolCard => "card",
                    RowKind::ToolHint => "hint",
                    RowKind::DiffAdd => "add",
                    RowKind::DiffDel => "del",
                    RowKind::Spacer => "spacer",
                    RowKind::User => "user",
                    RowKind::Assistant => "assistant",
                    RowKind::Divider => "divider",
                    RowKind::Rule => "rule",
                    RowKind::TurnFooter => "worked",
                    RowKind::TurnError => "error",
                };
                format!("{kind}:{:?}", content(row))
            })
            .collect();
        assert_eq!(
            shape_of,
            vec![
                // One row of padding, then the heading with its `# `.
                "card:\"\"",
                "heading:\"# Shell\"",
                // A blank row under the heading, then the contents.
                "card:\"\"",
                "card:\"$ cat test.txt\"",
                "card:\"\"",
                "card:\"the contents\"",
                // One row of padding at the bottom.
                "card:\"\"",
            ]
        );
    }

    #[test]
    fn the_subject_marker_is_the_rows_muted_span() {
        let shell = call(
            "shell",
            serde_json::json!({ "command": "cat test.txt" }),
            serde_json::json!({ "stdout": "hi" }),
        );
        let read = call(
            "read_file",
            serde_json::json!({ "path": "a.rs" }),
            serde_json::json!("hi"),
        );
        let rows = build_rows(
            &[
                Message::assistant_with_tool_calls("", vec![shell]),
                Message::assistant_with_tool_calls("", vec![read]),
            ],
            40,
        );
        let markers: Vec<&str> = rows
            .iter()
            .flat_map(|row| row.spans.iter().map(|(range, _)| &row.text[range.clone()]))
            .collect();
        assert_eq!(
            markers,
            vec!["$", ">"],
            "the marker is the row's span, so the view can draw it gray"
        );

        // The span is inside the row, so styling never changes the width.
        for row in rows.iter().filter(|row| !row.spans.is_empty()) {
            assert_eq!(
                display_width(&row.text),
                40,
                "{:?} is not the full width",
                row.text
            );
        }
    }

    #[test]
    fn the_card_is_indented_one_cell_and_keeps_a_blank_row_above_and_below() {
        let call = call(
            "shell",
            serde_json::json!({ "command": "cat test.txt" }),
            serde_json::json!({ "stdout": "contents" }),
        );
        let rows = build_rows(&[Message::assistant_with_tool_calls("", vec![call])], 40);
        let band: Vec<&Row> = rows
            .iter()
            .filter(|row| matches!(row.kind, RowKind::ToolHeading | RowKind::ToolCard))
            .collect();

        // One blank band row at the top and one at the bottom.
        assert_eq!(band.first().map(|row| content(row)), Some(""));
        assert_eq!(band.last().map(|row| content(row)), Some(""));

        // Every row is the indent, the content, then the fill. Nothing else is
        // drawn in front of it: a copied line starts with one space.
        for row in &band {
            assert_eq!(
                display_width(&row.text),
                40,
                "{:?} is not the full width",
                row.text
            );
            assert!(
                row.text.ends_with(' '),
                "{:?} has no right padding",
                row.text
            );
        }
        let heading = band
            .iter()
            .find(|row| row.kind == RowKind::ToolHeading)
            .expect("a heading");
        assert_eq!(
            indent(heading),
            1,
            "one cell of indent, then the heading: {:?}",
            heading.text
        );
    }

    #[test]
    fn the_heading_is_prefixed_and_the_body_is_not_indented_further() {
        let call = call(
            "shell",
            serde_json::json!({ "command": "cat test.txt" }),
            serde_json::json!({ "stdout": "line one\nline two" }),
        );
        let rows = build_rows(&[Message::assistant_with_tool_calls("", vec![call])], 40);
        let band: Vec<&Row> = rows
            .iter()
            .filter(|row| matches!(row.kind, RowKind::ToolHeading | RowKind::ToolCard))
            .collect();

        let heading = band
            .iter()
            .find(|row| row.kind == RowKind::ToolHeading)
            .expect("a heading");
        assert_eq!(content(heading), "# shell", "the `# ` prefix");

        // `#`, `$` and the output all start in the same column, one indent in.
        let column = |text: &str| text.chars().count() - text.trim_start().chars().count();
        let heading_column = column(&heading.text);
        let marker_column = band
            .iter()
            .find(|row| !row.spans.is_empty())
            .map(|row| column(&row.text))
            .expect("a subject line");
        assert_eq!(heading_column, 1, "the heading starts one indent in");
        assert_eq!(
            marker_column, heading_column,
            "the `$` starts in the heading's column"
        );
        for body in band
            .iter()
            .filter(|row| matches!(content(row), "line one" | "line two"))
        {
            assert_eq!(
                column(&body.text),
                heading_column,
                "{:?} is indented past the heading",
                body.text
            );
        }
    }

    #[test]
    fn every_card_row_is_exactly_the_transcript_width() {
        // A row one cell short leaves a gap in the background band.
        let call = call(
            "shell",
            serde_json::json!({ "command": "cargo test --workspace" }),
            serde_json::json!({ "stdout": "ok\nline two" }),
        );
        let messages = vec![
            Message::user("run it"),
            Message::assistant_with_tool_calls("", vec![call]),
        ];
        for width in [40u16, 61, 80] {
            let rows = build_rows(&messages, width);
            for row in rows
                .iter()
                .filter(|row| matches!(row.kind, RowKind::ToolHeading | RowKind::ToolCard))
            {
                assert_eq!(
                    display_width(&row.text),
                    usize::from(width),
                    "{:?} is {}/{} cells",
                    row.text,
                    display_width(&row.text),
                    width
                );
            }
        }
    }

    #[test]
    fn a_long_result_is_truncated_with_a_count() {
        let body: String = (0..40).map(|n| format!("line {n}\n")).collect();
        let call = call(
            "shell",
            serde_json::json!({ "command": "cat big.log" }),
            serde_json::json!({ "stdout": body }),
        );
        let messages = vec![
            Message::user("cat it"),
            Message::assistant_with_tool_calls("", vec![call]),
        ];
        let rows = build_rows(&messages, 60);
        let card: Vec<&str> = rows
            .iter()
            .filter(|row| row.kind == RowKind::ToolCard)
            .map(|row| row.text.as_str())
            .collect();

        assert!(card.iter().any(|row| row.contains("line 0")), "{card:?}");
        assert!(
            !card
                .iter()
                .any(|row| row.contains(&format!("line {MAX_TOOL_OUTPUT_LINES}"))),
            "the tail past the cap is cut: {card:?}"
        );
        assert!(
            card.iter()
                .any(|row| row.contains(&format!("(+{} more lines)", 40 - MAX_TOOL_OUTPUT_LINES))),
            "the cut is counted, not silent: {card:?}"
        );
    }

    #[test]
    fn a_failed_call_shows_its_error_instead_of_a_body() {
        let mut call = ToolCall::new("shell", serde_json::json!({ "command": "nope" }));
        call.approval_status = ApprovalStatus::Approved;
        call.execution_status = ExecutionStatus::Failed;
        call.error = Some("command not found".to_owned());
        let messages = vec![
            Message::user("run"),
            Message::assistant_with_tool_calls("", vec![call]),
        ];
        let rows = build_rows(&messages, 50);
        assert!(
            rows.iter()
                .any(|row| row.kind == RowKind::ToolCard && row.text.contains("command not found")),
            "{:?}",
            texts(&rows)
        );
    }

    #[test]
    fn a_pending_call_says_what_it_is_waiting_for() {
        let call = ToolCall::new("shell", serde_json::json!({ "command": "rm -rf /" }));
        let messages = vec![
            Message::user("clean up"),
            Message::assistant_with_tool_calls("", vec![call]),
        ];
        let rows = build_rows(&messages, 50);
        // The heading says it, once: the body no longer repeats the phrase.
        let heading = rows
            .iter()
            .find(|row| row.kind == RowKind::ToolHeading)
            .expect("a heading");
        assert_eq!(content(heading), "# shell \u{b7} requires approval");
        assert_eq!(
            rows.iter()
                .filter(|row| row.text.contains(tool_card::REQUIRES_APPROVAL))
                .count(),
            1,
            "the phrase appears once per card: {:?}",
            texts(&rows)
        );
        assert!(
            !rows.iter().any(|row| row.text.contains("not started")),
            "the store's enum is not read aloud: {:?}",
            texts(&rows)
        );
    }

    #[test]
    fn an_empty_transcript_has_no_rows() {
        assert!(build_rows(&[], 40).is_empty());
        assert!(Transcript::new().is_empty());
    }

    #[test]
    fn wrap_breaks_on_spaces() {
        assert_eq!(
            wrap_text("one two three four", 9),
            vec!["one two", "three", "four"]
        );
    }

    #[test]
    fn wrap_hard_splits_a_token_wider_than_the_row() {
        let rows = wrap_text("abcdefghij", 4);
        assert_eq!(rows, vec!["abcd", "efgh", "ij"]);
        assert_eq!(rows.concat(), "abcdefghij", "no character is dropped");
    }

    #[test]
    fn wrap_counts_cells_not_chars() {
        // Each of these is two cells wide.
        let rows = wrap_text("\u{4f60}\u{597d}\u{4e16}\u{754c}", 4);
        assert_eq!(rows, vec!["\u{4f60}\u{597d}", "\u{4e16}\u{754c}"]);
        for row in &rows {
            let width: usize = row.chars().filter_map(|c| c.width()).sum();
            assert!(width <= 4, "{row:?} is {width} cells");
        }
    }

    #[test]
    fn wrap_keeps_a_hard_newline_as_its_own_row() {
        assert_eq!(wrap_text("a\n\nb", 8), vec!["a", "", "b"]);
    }

    #[test]
    fn wrap_of_empty_text_is_one_empty_row() {
        assert_eq!(wrap_text("", 8), vec![""]);
    }

    fn transcript_of(messages: Vec<Message>, width: u16, viewport: usize) -> Transcript {
        let mut transcript = Transcript::new();
        transcript.set_width(width);
        transcript.set_viewport(viewport);
        transcript.set_messages(messages);
        transcript
    }

    fn tall() -> Vec<Message> {
        (0..20)
            .map(|n| {
                if n % 2 == 0 {
                    Message::user(format!("user {n}"))
                } else {
                    Message::assistant(format!("assistant {n}"))
                }
            })
            .collect()
    }

    #[test]
    fn a_new_transcript_follows_the_last_row() {
        let transcript = transcript_of(tall(), 40, 5);
        assert!(transcript.pinned());
        let max = transcript.rows().len() - 5;
        assert_eq!(transcript.offset(), max);
        // The last turn is closed, so its duration is the row the view ends on.
        assert!(
            transcript
                .visible()
                .last()
                .is_some_and(|row| row.kind == RowKind::TurnFooter),
            "the end of a finished transcript is the last turn's footer"
        );
    }

    #[test]
    fn page_up_releases_the_lock_and_the_last_row_rearms_it() {
        let mut transcript = transcript_of(tall(), 40, 5);
        transcript.page_up();
        assert!(!transcript.pinned(), "an upward move leaves the end");

        transcript.page_down();
        assert!(
            transcript.pinned(),
            "coming back to the last row re-arms the lock"
        );
    }

    #[test]
    fn growth_while_pinned_keeps_the_reader_at_the_end() {
        let mut transcript = transcript_of(vec![Message::user("one")], 40, 5);
        assert!(transcript.pinned());
        let before = transcript.offset();

        let mut messages = transcript.messages().to_vec();
        messages.push(Message::assistant("two"));
        messages.push(Message::assistant("three"));
        transcript.set_messages(messages);

        assert!(transcript.offset() >= before);
        // The id just above the footer is the row that grew.
        let visible = transcript.visible();
        assert!(
            visible
                .last()
                .is_some_and(|row| row.kind == RowKind::TurnFooter),
            "the footer closes the turn"
        );
        assert_eq!(
            visible
                .iter()
                .rev()
                .find(|row| row.kind == RowKind::Assistant)
                .map(content),
            Some("three")
        );
    }

    #[test]
    fn growth_while_released_does_not_move_the_reader() {
        let mut transcript = transcript_of(tall(), 40, 5);
        transcript.top();
        let before = transcript.offset();
        transcript.set_messages(tall());
        assert_eq!(transcript.offset(), before);
        assert!(!transcript.pinned());
    }

    #[test]
    fn pinned_after_scroll_mirrors_the_gui_rule() {
        // At the end: stay pinned.
        assert!(pinned_after_scroll(false, 95, 95, 100, 100, 5, 3));
        // Grew while pinned: stay pinned.
        assert!(pinned_after_scroll(true, 10, 10, 20, 10, 5, 3));
        // Moved up and away from the end: release.
        assert!(!pinned_after_scroll(true, 10, 20, 100, 100, 5, 3));
        // Held still: keep whatever the lock was.
        assert!(pinned_after_scroll(true, 40, 40, 100, 100, 5, 3));
    }

    #[test]
    fn a_narrower_terminal_rewraps_and_keeps_following() {
        let long = Message::user("one two three four five six seven eight nine ten");
        let mut transcript = transcript_of(vec![long], 80, 5);
        let wide_rows = transcript.rows().len();
        assert_eq!(wide_rows, 3, "a band: padding, one line, padding");

        transcript.set_width(12);
        assert!(transcript.rows().len() > wide_rows);
        assert!(transcript.pinned());
    }

    #[test]
    fn the_generation_only_moves_forward() {
        let mut transcript = Transcript::new();
        assert_eq!(transcript.generation(), 0);
        assert_eq!(transcript.next_generation(), 1);
        assert_eq!(transcript.next_generation(), 2);
    }

    #[test]
    fn an_opened_card_shows_more_output_than_a_closed_one() {
        let output: String = (0..20).map(|i| format!("line {i}\n")).collect();
        let call = call(
            "shell",
            serde_json::json!({ "command": "seq 20" }),
            serde_json::json!({ "stdout": output }),
        );
        let id = call.id;
        let messages = vec![Message::assistant_with_tool_calls("", vec![call])];

        let mut transcript = transcript_of(messages, 60, 40);
        let closed = transcript.rows().len();
        assert!(transcript.toggle_expanded(id));
        let opened = transcript.rows().len();
        assert!(
            opened > closed,
            "opening a card has to add rows: {closed} -> {opened}"
        );
        assert!(transcript.is_expanded(id));

        transcript.toggle_expanded(id);
        assert_eq!(transcript.rows().len(), closed);
        assert!(!transcript.is_expanded(id));
    }

    #[test]
    fn a_fetched_original_replaces_the_compressed_output() {
        let call = call(
            "shell",
            serde_json::json!({ "command": "seq" }),
            serde_json::json!({ "stdout": "the compressed view" }),
        );
        let id = call.id;
        let messages = vec![Message::assistant_with_tool_calls("", vec![call])];
        let mut transcript = transcript_of(messages, 60, 40);
        transcript.toggle_expanded(id);
        assert!(texts(transcript.rows())
            .iter()
            .any(|row| row.contains("the compressed view")));

        transcript.set_original(id, "the whole thing".to_owned());
        let rows = texts(transcript.rows()).join("\n");
        assert!(rows.contains("the whole thing"), "{rows}");
        assert!(!rows.contains("the compressed view"), "{rows}");
    }

    #[test]
    fn an_edit_card_tints_its_added_and_removed_rows() {
        let mut call = call(
            "edit_file",
            serde_json::json!({
                "path": "a.rs",
                "old_string": "let a = 1;",
                "new_string": "let a = 2;",
            }),
            serde_json::Value::Null,
        );
        call.result = None;
        call.approval_status = ApprovalStatus::Pending;
        call.execution_status = ExecutionStatus::NotStarted;
        let rows = build_rows(&[Message::assistant_with_tool_calls("", vec![call])], 60);
        let kinds: Vec<RowKind> = rows.iter().map(|row| row.kind).collect();
        assert!(kinds.contains(&RowKind::DiffDel), "{kinds:?}");
        assert!(kinds.contains(&RowKind::DiffAdd), "{kinds:?}");
    }

    /// Prose, then two cards: the three kinds of block a transcript has.
    fn prose_then_two_cards() -> (Vec<Message>, MessageId, ToolCallId, ToolCallId) {
        let first = call(
            "shell",
            serde_json::json!({ "command": "one" }),
            serde_json::json!({ "stdout": "first" }),
        );
        let second = call(
            "shell",
            serde_json::json!({ "command": "two" }),
            serde_json::json!({ "stdout": "second" }),
        );
        let ids = (first.id, second.id);
        let message = Message::assistant_with_tool_calls("here is what I ran", vec![first, second]);
        let message_id = message.id;
        (vec![message], message_id, ids.0, ids.1)
    }

    #[test]
    fn the_selection_walks_prose_and_cards_and_reveals_each_one() {
        let (messages, message_id, first, second) = prose_then_two_cards();
        // A viewport of one row, so revealing a block always has to move.
        let mut transcript = transcript_of(messages, 60, 1);
        assert_eq!(transcript.selection(), None);

        transcript.select(1);
        assert_eq!(
            transcript.selection(),
            Some(BlockRef::message(message_id)),
            "the first block is the message's prose"
        );

        transcript.select(1);
        assert_eq!(
            transcript.selected_call(),
            Some(first),
            "down from the prose is the first card"
        );
        transcript.select(1);
        assert_eq!(transcript.selected_call(), Some(second));
        transcript.select(1);
        assert_eq!(
            transcript.selected_call(),
            Some(second),
            "the last block is the end"
        );

        transcript.select(-1);
        assert_eq!(transcript.selected_call(), Some(first));

        let selected = transcript.selection().expect("something is selected");
        let row = transcript
            .rows()
            .iter()
            .position(|row| row.block == Some(selected))
            .expect("the block has rows");
        assert!(
            transcript
                .visible()
                .iter()
                .any(|row| row.block == Some(selected)),
            "revealing a block puts it in view (block at row {row}, offset {})",
            transcript.offset()
        );
        transcript.clear_selection();
        assert_eq!(transcript.selection(), None);
    }

    #[test]
    fn a_selection_survives_an_upsert_of_its_own_row() {
        let (messages, message_id, first, _) = prose_then_two_cards();
        let mut transcript = transcript_of(messages, 60, 40);
        transcript.select(1);
        transcript.select(1);
        let selected = transcript.selection();
        assert_eq!(transcript.selected_call(), Some(first));

        // The call comes back with a different body, in the same message: new
        // rows, same block id, so the selection is still on that card.
        let mut updated = call(
            "shell",
            serde_json::json!({ "command": "one" }),
            serde_json::json!({ "stdout": "changed" }),
        );
        updated.id = first;
        let mut message = Message::assistant_with_tool_calls("here is what I ran", vec![updated]);
        message.id = message_id;
        transcript.upsert(message);
        assert_eq!(transcript.selection(), selected, "same block, new rows");
    }

    #[test]
    fn a_new_message_id_is_a_different_block() {
        // The block is keyed on the message, so a row replaced by id keeps the
        // selection and one replaced wholesale does not. That is the rule the
        // reconcile depends on, so it is worth stating.
        let (messages, _, first, _) = prose_then_two_cards();
        let mut transcript = transcript_of(messages, 60, 40);
        transcript.select(1);
        transcript.select(1);
        assert_eq!(transcript.selected_call(), Some(first));
        transcript.set_messages(vec![Message::user("just prose")]);
        assert_eq!(transcript.selection(), None);
    }
}

#[cfg(test)]
mod turn_footer_tests {
    use robi_core::ids::MessageId;
    use robi_core::message::Message;

    use super::*;

    /// A UUIDv7 whose leading timestamp is `millis`, so a duration is exact.
    fn id_at(millis: u64) -> MessageId {
        let mut bytes = [0u8; 16];
        bytes[..6].copy_from_slice(&millis.to_be_bytes()[2..8]);
        bytes[6] = 0x70;
        bytes[8] = 0x80;
        MessageId::from_uuid(uuid::Uuid::from_bytes(bytes))
    }

    fn turn(start_millis: u64, end_millis: u64) -> Vec<Message> {
        let mut user = Message::user("go");
        user.id = id_at(start_millis);
        let mut assistant = Message::assistant("done");
        assistant.id = id_at(end_millis);
        vec![user, assistant]
    }

    fn footers(rows: &[Row]) -> Vec<&str> {
        rows.iter()
            .filter(|row| row.kind == RowKind::TurnFooter)
            .map(|row| row.text.as_str())
            .collect()
    }

    #[test]
    fn a_closed_turn_ends_with_its_worked_for_footer() {
        let messages = turn(1_700_000_000_000, 1_700_000_762_000);
        let rows = build_rows_with_turns(&messages, 40, &Render::default(), Phase::Idle);
        assert_eq!(footers(&rows), vec!["Worked for 12m 42s"]);
        // One blank row under the turn, then its footnote: the same gap the
        // transcript keeps between blocks, so the footer is not read as another
        // sentence of the turn.
        let last = rows.len() - 1;
        assert_eq!(rows[last].kind, RowKind::TurnFooter);
        assert_eq!(rows[last - 1].kind, RowKind::Spacer, "a blank row above it");
        assert!(rows[last - 2].kind != RowKind::Spacer, "and only one");
    }

    #[test]
    fn an_open_turn_has_no_footer_until_it_closes() {
        let messages = turn(1_700_000_000_000, 1_700_000_005_000);
        assert!(
            footers(&build_rows_with_turns(
                &messages,
                40,
                &Render::default(),
                Phase::Thinking
            ))
            .is_empty(),
            "a running turn is not a finished one"
        );
        assert_eq!(
            footers(&build_rows_with_turns(
                &messages,
                40,
                &Render::default(),
                Phase::Idle
            )),
            vec!["Worked for 5s"]
        );
    }

    #[test]
    fn every_closed_turn_gets_one_and_the_open_last_one_does_not() {
        let mut messages = turn(1_700_000_000_000, 1_700_000_030_000);
        messages.extend(turn(1_700_000_100_000, 1_700_000_101_500));
        let rows = build_rows_with_turns(&messages, 40, &Render::default(), Phase::Thinking);
        assert_eq!(footers(&rows), vec!["Worked for 30s"]);
    }

    #[test]
    fn a_single_message_turn_and_a_compaction_divider_report_nothing() {
        let mut alone = Message::user("only");
        alone.id = id_at(1_700_000_000_000);
        let rows = build_rows_with_turns(&[alone], 40, &Render::default(), Phase::Idle);
        assert!(footers(&rows).is_empty(), "no gap, no duration");

        let mut compaction = Message::user("summary");
        compaction.compaction = true;
        compaction.id = id_at(1_700_000_000_000);
        let mut after = Message::assistant("ok");
        after.id = id_at(1_700_000_060_000);
        let rows = build_rows_with_turns(&[compaction, after], 40, &Render::default(), Phase::Idle);
        assert!(
            footers(&rows).is_empty(),
            "a compaction divider is not a turn's work"
        );
    }

    #[test]
    fn the_transcript_rebuilds_only_when_the_last_turn_opens_or_closes() {
        let mut transcript = Transcript::new();
        transcript.set_width(40);
        transcript.set_messages(turn(1_700_000_000_000, 1_700_000_005_000));
        assert_eq!(footers(transcript.rows()), vec!["Worked for 5s"]);

        // Thinking opens the turn, and the footer goes with it.
        transcript.set_phase(Phase::Thinking);
        assert!(footers(transcript.rows()).is_empty());
        let rows = transcript.rows().len();
        // A delta moves the phase without rebuilding the rows.
        transcript.set_phase(Phase::Responding);
        assert_eq!(transcript.rows().len(), rows);
        assert!(footers(transcript.rows()).is_empty());

        // Idle closes it, and the footer comes back.
        transcript.set_phase(Phase::Idle);
        assert_eq!(footers(transcript.rows()), vec!["Worked for 5s"]);
    }
}
