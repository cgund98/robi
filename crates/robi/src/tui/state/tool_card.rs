//! One tool call as a card: a summary, a heading, and a bounded body.
//!
//! The terminal's peer of `src/features/chat/toolCallView.ts`. It produces plain
//! data — no ratatui types and no I/O — so every variant is a unit test, and
//! `state::transcript` is the only place that turns a line into a row.
//!
//! The GUI shows six variants because it has the room for a collapsed row, a
//! diff panel and a separate answer panel. A terminal card is one band, so there
//! are two forms: collapsed (the short diff, six output lines) and expanded (the
//! long diff, the delegate's steps and its answer).

use robi_core::message::{
    ApprovalStatus, ExecutionStatus, SubagentMode, SubagentStepStatus, ToolCall,
};
use serde_json::Value;

use crate::tui::state::Phase;

/// Diff lines an edit card shows before the rest is counted.
pub const EDIT_VISIBLE_LINES: usize = 4;

/// Diff lines an opened edit card shows before it stops.
pub const EDIT_PREVIEW_LINES: usize = 24;

/// Output lines a collapsed card shows.
pub const MAX_TOOL_OUTPUT_LINES: usize = 6;

/// What a card says when the loop is holding the call for a decision.
///
/// A constant because the heading, the body, and the view's animation all have to
/// agree on the phrase, and the heading is what tints it. It names the state the
/// call is in — `not started` named the store's enum, which told a reader nothing
/// about why the card was sitting there.
pub const REQUIRES_APPROVAL: &str = "requires approval";

/// The longest `description` argument, in cells, that a heading shows in place of
/// the tool's name.
///
/// `shell` and `delegate` take a `description` that is a short title for the
/// card. Other tools use the same name for content: an MCP tracker's
/// `description` is an issue body, pages of markdown. Drawn as a heading, that
/// pushed the tool's name and its `requires approval` off the card. A one-line
/// title fits under this; a body does not, and the card falls back to the name.
pub const HEADING_LABEL_MAX: usize = 60;

/// What a body says while the turn is working and the call has not started, or
/// is running. The peer of `statusOf` in `ToolCallCard.tsx`.
pub const RUNNING_LABEL: &str = "running\u{2026}";

/// A paused call the user still has to accept or refuse.
///
/// The peer of `toolCallView.ts::needsDecision`: **idle**, pending approval, and
/// not started. The idle half is what separates a question from work. Between the
/// model's response and the call's execution every call is `pending` and
/// `not_started` — that is how a model's request arrives — so without the phase a
/// shell command that runs without asking was drawn as one waiting for an answer
/// for the whole of that window.
pub fn needs_decision(call: &ToolCall, phase: Phase) -> bool {
    phase == Phase::Idle
        && call.approval_status == ApprovalStatus::Pending
        && call.execution_status == ExecutionStatus::NotStarted
}

/// Whether the turn is working on this call: running, or not started yet while
/// the turn itself is busy.
///
/// A call that has finished — succeeded, failed, cancelled, timed out — is never
/// running, whatever the phase says.
pub fn is_running(call: &ToolCall, phase: Phase) -> bool {
    if call.execution_status.is_terminal() {
        return false;
    }
    call.execution_status == ExecutionStatus::Running || phase != Phase::Idle
}

/// Output lines an opened card shows.
pub const MAX_EXPANDED_TOOL_LINES: usize = 40;

/// A replacement longer than this is shown as a full replace rather than a
/// line diff, the same rule the GUI uses.
const DIFF_SNIPPET_LIMIT: usize = 400;

/// What one line of a card's body is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardLineKind {
    /// Plain output.
    Body,
    /// A line the change adds.
    DiffAdd,
    /// A line the change removes.
    DiffDel,
    /// The `… (+N lines)` count that ends a capped body.
    More,
    /// A line that points somewhere instead of showing content. A `retrieve`
    /// card's page is another call's log, and it belongs on the detail page.
    Hint,
    /// Why the call failed.
    Error,
}

/// One line of a card's body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardLine {
    pub kind: CardLineKind,
    pub text: String,
}

impl CardLine {
    /// A plain body line. The transcript reuses this for a fetched original.
    pub fn body(text: impl Into<String>) -> Self {
        Self {
            kind: CardLineKind::Body,
            text: text.into(),
        }
    }

    /// A line that points at where the content is, rather than showing it.
    pub fn hint(text: impl Into<String>) -> Self {
        Self {
            kind: CardLineKind::Hint,
            text: text.into(),
        }
    }
}

/// The verb and target a card, the approval list, and the transcript cursor all
/// show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub verb: String,
    pub target: String,
    /// An inclusive line window, such as `L240-299`, when the call names one.
    pub range: Option<String>,
}

/// One call, ready to draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub summary: Summary,
    /// What the tool was for: its `description` argument, else its name.
    pub heading: String,
    /// The line under the heading, and the marker that introduces it.
    pub subject: Option<String>,
    pub marker: char,
    pub lines: Vec<CardLine>,
    /// Lines the cap removed from `lines`.
    pub hidden: usize,
}

impl Card {
    /// The heading as the transcript writes it.
    pub fn heading_line(&self) -> String {
        format!("# {}", self.heading)
    }
}

/// The verb and target for a call, mirroring `toolSummary` in the GUI.
pub fn summary(call: &ToolCall) -> Summary {
    let args = record(Some(&call.args));
    let path = string_field(args, "path");
    let pattern = string_field(args, "pattern");
    let target = |fallback: &str| {
        if path.is_empty() {
            fallback.to_owned()
        } else {
            path.clone()
        }
    };
    let simple = |verb: &str, target: String| Summary {
        verb: verb.to_owned(),
        target,
        range: None,
    };

    match call.name.as_str() {
        "read_file" | "read_code" => {
            let range = read_line_range(args);
            Summary {
                verb: "Read".to_owned(),
                target: target("file"),
                range,
            }
        }
        "grep" => simple(
            "Grepped",
            if pattern.is_empty() {
                target("workspace")
            } else {
                pattern.clone()
            },
        ),
        "semantic_search" => simple(
            "Searched",
            non_empty(string_field(args, "query"), "workspace"),
        ),
        "web_search" => simple("Search", non_empty(string_field(args, "query"), "the web")),
        "web_fetch" => simple("Fetch", non_empty(string_field(args, "url"), "a page")),
        "find" => simple(
            "Found",
            if pattern.is_empty() {
                target("files")
            } else {
                pattern.clone()
            },
        ),
        "list_dir" => simple("Listed", non_empty(path.clone(), ".")),
        "grant" => simple("Grant", target("path")),
        "write_file" => simple("Write", target("file")),
        "edit_file" => simple("Edit", target("file")),
        "delete_file" => simple("Delete", target("file")),
        "shell" => Summary {
            verb: if runs_unsandboxed(call) {
                "Run unsandboxed".to_owned()
            } else {
                "Run".to_owned()
            },
            target: shell_program(&string_field(args, "command")),
            range: None,
        },
        "retrieve" => retrieve_summary(call),
        "delegate" => simple(
            "Delegate",
            non_empty(
                string_field(args, "description"),
                &string_field(args, "task"),
            ),
        ),
        name if name.starts_with("mcp_") => {
            simple("MCP call", name.trim_start_matches("mcp_").to_owned())
        }
        name => Summary {
            verb: name.to_owned(),
            target: if path.is_empty() { pattern } else { path },
            range: None,
        },
    }
}

/// One line per tool result another process's file answered for.
///
/// The transcript still renders: text, tool names, arguments, and statuses are in
/// the chat database, and only the results live in the session's blob file. This
/// is what stands in for the result that could not be read.
pub fn held_elsewhere(pid: u32) -> String {
    format!("open in another process (pid {pid})")
}

/// One call's card, in its collapsed or expanded form.
///
/// `phase` decides whether a `pending` call is a question or work in progress;
/// see [`needs_decision`]. `result_holder` is the pid of a process that has the
/// session's blob file open, which is why a result may be missing.
pub fn card(call: &ToolCall, phase: Phase, expanded: bool, result_holder: Option<u32>) -> Card {
    let summary = summary(call);
    let marker = if call.name == "shell" { '$' } else { '>' };
    let mut card = Card {
        summary,
        heading: heading(call, phase),
        subject: subject(call),
        marker,
        lines: Vec::new(),
        hidden: 0,
    };
    card.lines = body(
        call,
        Form::card(expanded, phase),
        &mut card.hidden,
        result_holder,
    );
    prepend_approval_reason(call, phase, &mut card.lines);
    card
}

/// A held call's reason for asking, ahead of its body.
///
/// The heading says the call waits; the reason says what approving it does
/// beyond the arguments, such as the files a workspace's `[files]` table opens.
/// It is shown only while the call waits, because after the decision it
/// describes a question that has been answered.
fn prepend_approval_reason(call: &ToolCall, phase: Phase, lines: &mut Vec<CardLine>) {
    let Some(reason) = &call.approval_reason else {
        return;
    };
    if call.result.is_some() || !needs_decision(call, phase) {
        return;
    }
    let mut reason_lines: Vec<CardLine> = reason.lines().map(CardLine::hint).collect();
    reason_lines.append(lines);
    *lines = reason_lines;
}

/// Every line of a call's body, with no cap.
///
/// What the detail view shows. A card truncates because the transcript has to
/// stay scrollable; a view of its own does not.
pub fn full_body(call: &ToolCall, phase: Phase) -> Vec<CardLine> {
    let mut hidden = 0;
    let mut lines = body(call, Form::uncapped(true, phase), &mut hidden, None);
    prepend_approval_reason(call, phase, &mut lines);
    lines
}

/// Which form a body is cut for. The one thing that decides a body's length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Form {
    /// The long form: an opened card, or a card the detail view will show.
    expanded: bool,
    /// No cut at all. The detail view.
    uncapped: bool,
    /// How far the open turn has got. A status line is a question only while the
    /// turn is idle; see [`needs_decision`].
    phase: Phase,
}

impl Form {
    fn card(expanded: bool, phase: Phase) -> Self {
        Self {
            expanded,
            uncapped: false,
            phase,
        }
    }

    fn uncapped(expanded: bool, phase: Phase) -> Self {
        Self {
            expanded,
            uncapped: true,
            phase,
        }
    }

    /// The line cap, or `None` for the whole body.
    ///
    /// A diff and a body cap differently: the GUI shows four changed lines before
    /// the counts and twenty-four when opened, and six output lines before the
    /// tail.
    fn limit(self, diff: bool) -> Option<usize> {
        if self.uncapped {
            return None;
        }
        Some(match (self.expanded, diff) {
            (true, true) => EDIT_PREVIEW_LINES,
            (true, false) => MAX_EXPANDED_TOOL_LINES,
            (false, true) => EDIT_VISIBLE_LINES,
            (false, false) => MAX_TOOL_OUTPUT_LINES,
        })
    }
}

/// The stored bytes behind a compressed result, as text.
///
/// The two shapes are the ones `agent::compress` writes: shell output under
/// `stdout` / `stderr`, MCP text under `text` with `kind: "mcp"`.
pub fn original_text(body: &Value) -> String {
    let map = record(Some(body));
    if let Some(text) = map.and_then(|map| map.get("kind")).and_then(Value::as_str) {
        if text == "mcp" {
            return string_field(map, "text");
        }
    }
    let stdout = string_field(map, "stdout");
    let stderr = string_field(map, "stderr");
    join_non_empty(&[stdout, stderr])
}

/// The `description` argument when it reads as a title: one line, short.
/// `None` for an empty one, or for content that happens to share the name.
fn title_from_description(call: &ToolCall) -> Option<String> {
    let description = string_field(record(Some(&call.args)), "description");
    let title = description.trim();
    if title.is_empty()
        || title.contains('\n')
        || crate::tui::state::transcript::display_width(title) > HEADING_LABEL_MAX
    {
        return None;
    }
    Some(title.to_owned())
}

fn heading(call: &ToolCall, phase: Phase) -> String {
    // A call held for a decision says so, and says it in place of the status word.
    // `not started` was the store's enum read aloud: true of every call the model
    // has just asked for, and the reason a card waiting on a person looked the same
    // as one that had not been reached yet.
    let held = call.result.is_none() && needs_decision(call, phase);
    let heading = if let Some(title) = title_from_description(call) {
        // A title replaces the name, but never the question: a held call says
        // so whatever its label is.
        if held {
            format!("{title} \u{b7} {REQUIRES_APPROVAL}")
        } else {
            title
        }
    } else if call.execution_status == ExecutionStatus::Succeeded {
        call.name.clone()
    } else {
        // A call that has not started while the turn is busy is next in line, not
        // stalled: the heading says what the reader is watching, which is the turn.
        let status = if held {
            REQUIRES_APPROVAL
        } else if is_running(call, phase) && call.execution_status == ExecutionStatus::NotStarted {
            "running"
        } else {
            status_label(call.execution_status)
        };
        format!("{} \u{b7} {}", call.name, status)
    };
    // Leaving the sandbox is the one thing about a shell call that changes what
    // the command can touch, so it rides on the heading the reader always sees.
    if runs_unsandboxed(call) {
        format!("{heading} \u{b7} unsandboxed")
    } else {
        heading
    }
}

/// Whether a shell call asked to run outside the sandbox.
///
/// Read from the arguments, not the result: the heading is drawn before the call
/// runs, and an approved call keeps its arguments when it is replayed from the
/// store.
fn runs_unsandboxed(call: &ToolCall) -> bool {
    call.name == "shell"
        && record(Some(&call.args))
            .and_then(|args| args.get("unsandboxed"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
}

fn subject(call: &ToolCall) -> Option<String> {
    let args = record(Some(&call.args));
    // Retrieve names a log, not a path: the id and the stream are its subject.
    if call.name == "retrieve" {
        let id = short_id(&string_field(args, "id"));
        let stream = string_field(args, "stream");
        let parts: Vec<&str> = [id.as_str(), stream.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty() && *part != "both")
            .collect();
        return Some(if parts.is_empty() {
            "log".to_owned()
        } else {
            parts.join(" ")
        });
    }
    // The task in words. The arguments as JSON would say the same thing worse.
    if is_review(call) {
        return string_field(args, "task").lines().next().map(str::to_owned);
    }
    for key in TARGET_ARGS {
        let value = string_field(args, key);
        if !value.is_empty() {
            return Some(value);
        }
    }
    let compact = serde_json::to_string(&call.args).unwrap_or_default();
    if compact.is_empty() || compact == "null" {
        return None;
    }
    Some(compact)
}

/// The arguments a card shows as its subject, in priority order.
const TARGET_ARGS: &[&str] = &["command", "path", "pattern", "query", "url", "name"];

/// The result fields that hold a readable body, in priority order.
const BODY_FIELDS: &[&str] = &["output", "stdout", "content", "text", "result", "body"];

/// What a `retrieve` card says instead of the page it fetched.
const RETRIEVE_HINT: &str = "\u{2026} Enter opens the output";

fn body(
    call: &ToolCall,
    form: Form,
    hidden: &mut usize,
    result_holder: Option<u32>,
) -> Vec<CardLine> {
    if let Some(error) = &call.error {
        return error
            .lines()
            .map(|line| CardLine {
                kind: CardLineKind::Error,
                text: line.to_owned(),
            })
            .collect();
    }

    if call.name.starts_with("mcp_") {
        return capped(mcp_lines(call), form, false, hidden);
    }
    if call.name == "delegate" {
        return capped(delegate_lines(call, form.expanded), form, false, hidden);
    }
    if is_edit(&call.name) {
        let lines = edit_lines(call);
        if !lines.is_empty() {
            return capped(lines, form, true, hidden);
        }
    }
    if is_running(call, form.phase) {
        return vec![CardLine::body(RUNNING_LABEL)];
    }

    // A retrieve's page is another call's log, not this call's own output, and it
    // is the reason the detail view exists: the card keeps the window — the
    // subject names the id and the stream, the summary carries the line range —
    // and says where the text is. Only the uncapped form, which is the detail
    // page, builds the page, so the two cannot drift apart.
    if call.name == "retrieve" && !form.uncapped {
        return vec![CardLine::hint(RETRIEVE_HINT)];
    }

    let Some(result) = &call.result else {
        // The result is in the session's blob file, which another process has
        // open. Everything else about the call is in the chat database.
        return match result_holder {
            Some(pid) => vec![CardLine::hint(held_elsewhere(pid))],
            None => Vec::new(),
        };
    };
    let text = match result {
        Value::String(text) => text.clone(),
        Value::Object(map) => BODY_FIELDS
            .iter()
            .find_map(|field| map.get(*field))
            .map(render_value)
            .unwrap_or_else(|| render_value(result)),
        other => render_value(other),
    };
    let lines: Vec<CardLine> = text.lines().map(CardLine::body).collect();
    capped(lines, form, false, hidden)
}

fn is_edit(name: &str) -> bool {
    matches!(name, "write_file" | "edit_file" | "delete_file")
}

/// An edit's diff: the pending replacement, or the result's patch.
fn edit_lines(call: &ToolCall) -> Vec<CardLine> {
    let args = record(Some(&call.args));
    // A paused `edit_file` is the one call whose change is knowable before it
    // runs: the replacement is in its arguments.
    if call.name == "edit_file" && call.result.is_none() {
        let before = string_field(args, "old_string");
        let after = string_field(args, "new_string");
        if !before.is_empty() || !after.is_empty() {
            return diff_lines(&diff_snippet(&before, &after));
        }
    }
    let Some(result) = record(call.result.as_ref()) else {
        return Vec::new();
    };
    let patch = string_field(Some(result), "patch");
    let parsed = parse_unified(&patch);
    let diff = if parsed.is_empty() {
        lines_from_hunks(result)
    } else {
        parsed
    };
    diff_lines(&diff)
}

/// One line of a diff, with the line number it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DiffLine {
    kind: CardLineKind,
    text: String,
}

impl DiffLine {
    fn context(text: &str) -> Self {
        Self {
            kind: CardLineKind::Body,
            text: text.to_owned(),
        }
    }

    fn add(text: &str) -> Self {
        Self {
            kind: CardLineKind::DiffAdd,
            text: text.to_owned(),
        }
    }

    fn del(text: &str) -> Self {
        Self {
            kind: CardLineKind::DiffDel,
            text: text.to_owned(),
        }
    }
}

fn diff_lines(lines: &[DiffLine]) -> Vec<CardLine> {
    lines
        .iter()
        .map(|line| {
            let sigil = match line.kind {
                CardLineKind::DiffAdd => '+',
                CardLineKind::DiffDel => '-',
                _ => ' ',
            };
            CardLine {
                kind: line.kind,
                text: format!("{sigil} {}", line.text),
            }
        })
        .collect()
}

/// A line diff of one replacement. Long snippets are shown as a full replace.
fn diff_snippet(before: &str, after: &str) -> Vec<DiffLine> {
    let old = split_lines(before);
    let new = split_lines(after);
    if old.len() > DIFF_SNIPPET_LIMIT || new.len() > DIFF_SNIPPET_LIMIT {
        let mut lines: Vec<DiffLine> = old.iter().map(|line| DiffLine::del(line)).collect();
        lines.extend(new.iter().map(|line| DiffLine::add(line)));
        return lines;
    }
    // The longest common subsequence, scored from the end so the walk forward
    // can read the answer in one pass.
    let mut score = vec![vec![0usize; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            score[i][j] = if old[i] == new[j] {
                score[i + 1][j + 1] + 1
            } else {
                score[i + 1][j].max(score[i][j + 1])
            };
        }
    }
    let mut lines = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            lines.push(DiffLine::context(&old[i]));
            i += 1;
            j += 1;
        } else if score[i + 1][j] >= score[i][j + 1] {
            lines.push(DiffLine::del(&old[i]));
            i += 1;
        } else {
            lines.push(DiffLine::add(&new[j]));
            j += 1;
        }
    }
    lines.extend(old[i..].iter().map(|line| DiffLine::del(line)));
    lines.extend(new[j..].iter().map(|line| DiffLine::add(line)));
    lines
}

fn render_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

fn split_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|line| line.trim_end_matches('\r').to_owned())
        .collect();
    // `"a\nb\n"` is two lines, not three: the trailing newline ends the second.
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// The lines of a unified patch, skipping the file and hunk headers.
fn parse_unified(patch: &str) -> Vec<DiffLine> {
    if patch.is_empty() {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for line in patch.lines() {
        if line.starts_with("@@") || line.starts_with("--- ") || line.starts_with("+++ ") {
            continue;
        }
        if let Some(rest) = line.strip_prefix('+') {
            lines.push(DiffLine::add(rest));
        } else if let Some(rest) = line.strip_prefix('-') {
            lines.push(DiffLine::del(rest));
        } else if let Some(rest) = line.strip_prefix(' ') {
            lines.push(DiffLine::context(rest));
        }
    }
    lines
}

fn lines_from_hunks(result: &serde_json::Map<String, Value>) -> Vec<DiffLine> {
    let Some(hunks) = result.get("hunks").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    for hunk in hunks {
        let Some(hunk) = record(Some(hunk)) else {
            continue;
        };
        for text in string_list(hunk.get("old")) {
            lines.push(DiffLine::del(&text));
        }
        for text in string_list(hunk.get("new")) {
            lines.push(DiffLine::add(&text));
        }
    }
    lines
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn mcp_lines(call: &ToolCall) -> Vec<CardLine> {
    let args = record(Some(&call.args));
    let text = match &call.result {
        Some(Value::String(text)) => text.clone(),
        Some(other) => render_value(other),
        None => String::new(),
    };
    let mut lines: Vec<CardLine> = Vec::new();
    if let Some(args) = args {
        if !args.is_empty() {
            let pretty =
                serde_json::to_string_pretty(&Value::Object(args.clone())).unwrap_or_default();
            lines.extend(pretty.lines().map(CardLine::body));
        }
    }
    if !text.is_empty() {
        if !lines.is_empty() {
            lines.push(CardLine::body(""));
        }
        lines.extend(text.lines().map(CardLine::body));
    }
    lines
}

/// Whether a `delegate` call asked for a code review.
fn is_review(call: &ToolCall) -> bool {
    call.name == "delegate" && string_field(record(Some(&call.args)), "mode") == "review"
}

/// A review's report: the verdict, then one line per finding, worst first.
/// Opened, each finding adds its detail and suggestion, and how the review was
/// done follows. A result without a report says why instead.
fn review_lines(call: &ToolCall, expanded: bool) -> Option<Vec<CardLine>> {
    let result = record(call.result.as_ref())?;
    let text = |key: &str| string_field(Some(result), key);
    if !text("error").is_empty() {
        return Some(vec![CardLine::body(text("message"))]);
    }
    let findings = result.get("findings")?.as_array()?;
    let mut lines = Vec::new();
    let verdict = if text("status") != "complete" {
        "Incomplete: the review stopped before it finished".to_owned()
    } else if findings.is_empty() {
        "No problems found".to_owned()
    } else {
        ["critical", "major", "minor"]
            .iter()
            .filter_map(|severity| {
                let total = findings
                    .iter()
                    .filter(|finding| finding["severity"] == *severity)
                    .count();
                (total > 0).then(|| format!("{total} {severity}"))
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    lines.push(CardLine::body(verdict));
    for warning in strings(result.get("warnings")) {
        lines.push(CardLine::body(format!("Warning: {warning}")));
    }
    if expanded {
        lines.extend(text("answer").lines().map(CardLine::body));
    }
    for finding in findings {
        let finding = record(Some(finding));
        let field = |key: &str| string_field(finding, key);
        let line = finding
            .and_then(|finding| finding.get("line"))
            .and_then(Value::as_u64)
            .map(|line| format!(":{line}"))
            .unwrap_or_default();
        if expanded {
            lines.push(CardLine::body(""));
        }
        lines.push(CardLine::body(format!(
            "{} {}{line} {}",
            field("severity"),
            field("file"),
            field("title")
        )));
        if expanded {
            lines.extend(
                field("detail")
                    .lines()
                    .map(|line| CardLine::body(format!("  {line}"))),
            );
            let suggestion = field("suggestion");
            if !suggestion.is_empty() {
                lines.push(CardLine::body("  Suggestion:"));
                lines.extend(
                    suggestion
                        .lines()
                        .map(|line| CardLine::body(format!("  {line}"))),
                );
            }
        }
    }
    if expanded {
        lines.push(CardLine::body(""));
        for denied in strings(result.get("denied")) {
            lines.push(CardLine::body(format!("Denied: {denied}")));
        }
        if let Some(snapshot) = &call.subagent {
            lines.push(CardLine::hint(format!("{} commands", snapshot.steps.len())));
        }
    }
    Some(lines)
}

fn strings(value: Option<&Value>) -> impl Iterator<Item = &str> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn delegate_lines(call: &ToolCall, expanded: bool) -> Vec<CardLine> {
    if is_review(call) {
        if let Some(lines) = review_lines(call, expanded) {
            return lines;
        }
    }
    let Some(snapshot) = &call.subagent else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    if !snapshot.description.is_empty() {
        lines.push(CardLine::body(snapshot.description.clone()));
    }
    lines.push(CardLine::body(match snapshot.mode {
        SubagentMode::Explore => format!("explore \u{b7} {} steps", snapshot.steps.len()),
        SubagentMode::Review => format!("review \u{b7} {} commands", snapshot.steps.len()),
        SubagentMode::General => format!("general \u{b7} {} steps", snapshot.steps.len()),
    }));
    for step in &snapshot.steps {
        lines.push(CardLine::body(format!(
            "{} {} {}",
            step_mark(step.status),
            step.name,
            step.target
        )));
    }
    if expanded {
        if let Some(answer) = record(call.result.as_ref())
            .and_then(|result| result.get("answer"))
            .and_then(Value::as_str)
        {
            if !answer.is_empty() {
                lines.push(CardLine::body(""));
                lines.extend(answer.lines().map(CardLine::body));
            }
        }
    }
    lines
}

fn step_mark(status: SubagentStepStatus) -> char {
    match status {
        SubagentStepStatus::Running => '\u{25b8}',
        SubagentStepStatus::Ok => '\u{2713}',
        SubagentStepStatus::Denied => '\u{2717}',
        SubagentStepStatus::Failed => '\u{2717}',
    }
}

/// Cut `lines` to the form's cap and count what was lost.
fn capped(mut lines: Vec<CardLine>, form: Form, diff: bool, hidden: &mut usize) -> Vec<CardLine> {
    let Some(limit) = form.limit(diff) else {
        return lines;
    };
    if lines.len() <= limit {
        return lines;
    }
    *hidden = lines.len() - limit;
    lines.truncate(limit);
    lines
}

fn retrieve_summary(call: &ToolCall) -> Summary {
    let args = record(Some(&call.args));
    let result = record(call.result.as_ref());
    let start = result
        .and_then(|result| result.get("start_line"))
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .max(1);
    let end = result
        .and_then(|result| result.get("end_line"))
        .and_then(Value::as_u64)
        .map(|end| end as usize);
    let range = match end {
        Some(end) if end as u64 >= start => {
            if end as u64 == start {
                Some(format!("L{start}"))
            } else {
                Some(format!("L{start}-{end}"))
            }
        }
        _ => None,
    };
    let id = short_id(&string_field(args, "id"));
    let stream = string_field(args, "stream");
    let parts: Vec<&str> = [id.as_str(), stream.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty() && *part != "both")
        .collect();
    Summary {
        verb: "Retrieved".to_owned(),
        target: if parts.is_empty() {
            "log".to_owned()
        } else {
            parts.join(" ")
        },
        range,
    }
}

fn read_line_range(args: Option<&serde_json::Map<String, Value>>) -> Option<String> {
    let offset = positive_int(args, "offset");
    let limit = positive_int(args, "limit");
    match (offset, limit) {
        (Some(offset), Some(limit)) => Some(format!("L{offset}-{}", offset + limit - 1)),
        (None, Some(limit)) => Some(format!("L1-{limit}")),
        (Some(offset), None) => Some(format!("L{offset}")),
        (None, None) => None,
    }
}

fn positive_int(args: Option<&serde_json::Map<String, Value>>, key: &str) -> Option<u64> {
    args.and_then(|args| args.get(key))
        .and_then(Value::as_u64)
        .filter(|value| *value >= 1)
}

fn short_id(id: &str) -> String {
    let hex: String = id.chars().filter(|c| *c != '-').collect();
    if hex.len() >= 8 {
        hex[hex.len() - 8..].to_owned()
    } else {
        id.to_owned()
    }
}

fn shell_program(command: &str) -> String {
    let token = command.split_whitespace().next().unwrap_or("");
    let name = token.rsplit('/').next().unwrap_or("");
    if name.is_empty() {
        "command".to_owned()
    } else {
        name.to_owned()
    }
}

fn status_label(status: ExecutionStatus) -> &'static str {
    match status {
        ExecutionStatus::NotStarted => "not started",
        ExecutionStatus::Running => "running",
        ExecutionStatus::Succeeded => "succeeded",
        ExecutionStatus::Failed => "failed",
        ExecutionStatus::Cancelled => "cancelled",
        ExecutionStatus::TimedOut => "timed out",
    }
}

fn record(value: Option<&Value>) -> Option<&serde_json::Map<String, Value>> {
    value.and_then(Value::as_object)
}

fn string_field(map: Option<&serde_json::Map<String, Value>>, key: &str) -> String {
    map.and_then(|map| map.get(key))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn non_empty(value: String, fallback: &str) -> String {
    if value.is_empty() {
        fallback.to_owned()
    } else {
        value
    }
}

fn join_non_empty(parts: &[String]) -> String {
    parts
        .iter()
        .filter(|part| !part.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use robi_core::ids::ToolCallId;
    use robi_core::message::{ApprovalStatus, ExecutionStatus, SubagentSnapshot, SubagentStep};

    use super::*;

    fn call(name: &str, args: Value, result: Value) -> ToolCall {
        ToolCall {
            id: ToolCallId::new(),
            name: name.to_owned(),
            args,
            args_error: None,
            approval_status: ApprovalStatus::Approved,
            execution_status: ExecutionStatus::Succeeded,
            result: Some(result),
            error: None,
            truncation: None,
            provider_call_id: None,
            subagent: None,
            original_id: None,
            approval_reason: None,
        }
    }

    fn texts(lines: &[CardLine]) -> Vec<&str> {
        lines.iter().map(|line| line.text.as_str()).collect()
    }

    #[test]
    fn a_shell_card_shows_the_program_and_the_output() {
        let call = call(
            "shell",
            serde_json::json!({ "command": "cargo test", "description": "Run the suite" }),
            serde_json::json!({ "stdout": "ok", "stderr": "", "exit_code": 0 }),
        );
        let summary = summary(&call);
        assert_eq!(summary.verb, "Run");
        assert_eq!(summary.target, "cargo");

        let card = card(&call, Phase::Idle, false, None);
        assert_eq!(card.heading, "Run the suite");
        assert_eq!(card.heading_line(), "# Run the suite");
        assert_eq!(card.subject.as_deref(), Some("cargo test"));
        assert_eq!(card.marker, '$');
        assert_eq!(texts(&card.lines), vec!["ok"]);
    }

    #[test]
    fn an_unsandboxed_shell_call_says_so_on_the_heading() {
        let mut call = call(
            "shell",
            serde_json::json!({ "command": "brew install jq", "unsandboxed": true }),
            serde_json::json!({ "stdout": "", "exit_code": 0 }),
        );
        assert_eq!(
            card(&call, Phase::Idle, false, None).heading_line(),
            "# shell \u{b7} unsandboxed"
        );

        // A description replaces the tool's name, so the mark follows it.
        call.args = serde_json::json!({
            "command": "brew install jq",
            "description": "Install jq",
            "unsandboxed": true,
        });
        assert_eq!(
            card(&call, Phase::Idle, false, None).heading_line(),
            "# Install jq \u{b7} unsandboxed"
        );

        // The status keeps its place, and the mark comes after it.
        call.execution_status = ExecutionStatus::Running;
        assert_eq!(
            card(&call, Phase::Thinking, false, None).heading_line(),
            "# Install jq \u{b7} unsandboxed"
        );
    }

    #[test]
    fn a_description_that_is_content_never_replaces_the_name_or_the_question() {
        // An MCP tracker's `description` is an issue body, not a card title.
        let mut call = call(
            "mcp_linear_save_issue",
            serde_json::json!({
                "description": "## Before\n\nVitest runs every test in `node`.\n\n## After\n\nIt does not.",
                "title": "Mount components in tests",
            }),
            serde_json::Value::Null,
        );
        call.result = None;
        call.execution_status = ExecutionStatus::NotStarted;
        call.approval_status = ApprovalStatus::Pending;
        assert_eq!(
            card(&call, Phase::Idle, false, None).heading,
            format!("mcp_linear_save_issue \u{b7} {REQUIRES_APPROVAL}")
        );

        // One line, but longer than a title.
        call.args = serde_json::json!({ "description": "word ".repeat(20) });
        assert_eq!(
            card(&call, Phase::Idle, false, None).heading,
            format!("mcp_linear_save_issue \u{b7} {REQUIRES_APPROVAL}")
        );

        // A short title still names the card, and a held call still says so.
        call.args = serde_json::json!({ "description": "File the vitest issue" });
        assert_eq!(
            card(&call, Phase::Idle, false, None).heading,
            format!("File the vitest issue \u{b7} {REQUIRES_APPROVAL}")
        );
        call.approval_status = ApprovalStatus::Approved;
        call.execution_status = ExecutionStatus::Succeeded;
        assert_eq!(
            card(&call, Phase::Idle, false, None).heading,
            "File the vitest issue"
        );
    }

    #[test]
    fn a_sandboxed_shell_call_has_no_mark_and_another_tool_never_gets_one() {
        let shell = call(
            "shell",
            serde_json::json!({ "command": "cargo test" }),
            serde_json::json!({ "stdout": "", "exit_code": 0 }),
        );
        assert_eq!(
            card(&shell, Phase::Idle, false, None).heading_line(),
            "# shell"
        );

        let other = call(
            "read_file",
            serde_json::json!({ "path": "a.rs", "unsandboxed": true }),
            serde_json::json!({ "content": "x" }),
        );
        assert_eq!(
            card(&other, Phase::Idle, false, None).heading_line(),
            "# read_file"
        );
    }

    #[test]
    fn a_report_summary_names_its_line_window() {
        let call = call(
            "read_file",
            serde_json::json!({ "path": "a.rs", "offset": 240, "limit": 60 }),
            serde_json::json!({ "content": "x" }),
        );
        let summary = summary(&call);
        assert_eq!(summary.verb, "Read");
        assert_eq!(summary.target, "a.rs");
        assert_eq!(summary.range.as_deref(), Some("L240-299"));
    }

    #[test]
    fn a_pending_edit_shows_the_change_it_would_make() {
        let mut call = call(
            "edit_file",
            serde_json::json!({
                "path": "a.rs",
                "old_string": "let a = 1;",
                "new_string": "let a = 2;",
            }),
            Value::Null,
        );
        call.result = None;
        call.approval_status = ApprovalStatus::Pending;
        call.execution_status = ExecutionStatus::NotStarted;

        let card = card(&call, Phase::Idle, false, None);
        assert_eq!(card.summary.verb, "Edit");
        let kinds: Vec<CardLineKind> = card.lines.iter().map(|line| line.kind).collect();
        assert_eq!(
            kinds,
            vec![CardLineKind::DiffDel, CardLineKind::DiffAdd],
            "the change is a removed line and an added one: {:?}",
            texts(&card.lines)
        );
        assert_eq!(texts(&card.lines), vec!["- let a = 1;", "+ let a = 2;"]);
    }

    #[test]
    fn a_result_patch_parses_into_a_diff_without_its_headers() {
        let call = call(
            "edit_file",
            serde_json::json!({ "path": "a.rs" }),
            serde_json::json!({
                "path": "a.rs",
                "patch": "@@ -1,2 +1,2 @@\n--- a/a.rs\n+++ b/a.rs\n keep\n-old\n+new\n",
                "additions": 1,
                "deletions": 1,
            }),
        );
        let card = card(&call, Phase::Idle, false, None);
        assert_eq!(
            texts(&card.lines),
            vec!["  keep", "- old", "+ new"],
            "the `---` and `+++` headers must not read as removed and added lines"
        );
    }

    #[test]
    fn a_collapsed_diff_stops_at_four_lines_and_counts_the_rest() {
        let old: String = (0..10).map(|i| format!("old {i}\n")).collect();
        let new: String = (0..10).map(|i| format!("new {i}\n")).collect();
        let mut call = call(
            "edit_file",
            serde_json::json!({ "path": "a.rs", "old_string": old, "new_string": new }),
            Value::Null,
        );
        call.result = None;
        let collapsed = card(&call, Phase::Idle, false, None);
        assert_eq!(collapsed.lines.len(), EDIT_VISIBLE_LINES);
        assert_eq!(collapsed.hidden, 16);

        // The whole change is 20 lines, under the opened cap, so nothing is
        // hidden and the count disappears.
        let expanded = card(&call, Phase::Idle, true, None);
        assert_eq!(expanded.lines.len(), 20);
        assert_eq!(expanded.hidden, 0);
    }

    #[test]
    fn a_long_output_is_capped_at_six_lines_and_forty_when_opened() {
        let output: String = (0..60).map(|i| format!("line {i}\n")).collect();
        let call = call(
            "shell",
            serde_json::json!({ "command": "seq 60" }),
            serde_json::json!({ "stdout": output }),
        );
        assert_eq!(
            card(&call, Phase::Idle, false, None).lines.len(),
            MAX_TOOL_OUTPUT_LINES
        );
        assert_eq!(card(&call, Phase::Idle, false, None).hidden, 54);
        assert_eq!(
            card(&call, Phase::Idle, true, None).lines.len(),
            MAX_EXPANDED_TOOL_LINES
        );
        assert_eq!(card(&call, Phase::Idle, true, None).hidden, 20);
    }

    #[test]
    fn a_failed_call_shows_its_error_instead_of_a_body() {
        let mut call = call("shell", serde_json::json!({ "command": "x" }), Value::Null);
        call.result = None;
        call.execution_status = ExecutionStatus::Failed;
        call.error = Some("it broke".to_owned());
        let card = card(&call, Phase::Idle, false, None);
        assert_eq!(card.lines.len(), 1);
        assert_eq!(card.lines[0].kind, CardLineKind::Error);
        assert_eq!(card.lines[0].text, "it broke");
    }

    #[test]
    fn a_paused_call_says_in_its_heading_that_it_needs_an_answer() {
        let mut call = call(
            "shell",
            serde_json::json!({ "command": "rm -rf x" }),
            Value::Null,
        );
        call.result = None;
        call.approval_status = ApprovalStatus::Pending;
        call.execution_status = ExecutionStatus::NotStarted;
        let card = card(&call, Phase::Idle, false, None);
        // The heading is where the card says it, and the body stays empty: the
        // phrase belongs in one place, and the heading is the line a reader meets
        // first. `not started` named the store's enum and explained nothing.
        assert_eq!(card.heading, format!("shell \u{b7} {REQUIRES_APPROVAL}"));
        assert!(card.lines.is_empty(), "{:?}", texts(&card.lines));
        assert!(!card.heading.contains("not started"));
    }

    #[test]
    fn a_held_call_shows_its_approval_reason_until_it_is_decided() {
        let mut call = call(
            "shell",
            serde_json::json!({ "command": "pnpm test" }),
            Value::Null,
        );
        call.result = None;
        call.approval_status = ApprovalStatus::Pending;
        call.execution_status = ExecutionStatus::NotStarted;
        call.approval_reason = Some(
            "This workspace's .robi/sandbox.toml opens files the sandbox normally hides:\n  read        .env.local"
                .to_owned(),
        );
        let held = card(&call, Phase::Idle, false, None);
        assert_eq!(held.lines.len(), 2, "{:?}", texts(&held.lines));
        assert!(held
            .lines
            .iter()
            .all(|line| line.kind == CardLineKind::Hint));
        assert!(held.lines[1].text.contains(".env.local"));

        call.approval_status = ApprovalStatus::Approved;
        call.execution_status = ExecutionStatus::Succeeded;
        call.result = Some(serde_json::json!({ "stdout": "ok" }));
        let ran = card(&call, Phase::Idle, false, None);
        assert!(
            !texts(&ran.lines).join("\n").contains(".env.local"),
            "{:?}",
            texts(&ran.lines)
        );
    }

    #[test]
    fn an_mcp_result_is_a_string_not_an_object() {
        let call = call(
            "mcp_github_search",
            serde_json::json!({ "query": "x" }),
            Value::String("found 2".to_owned()),
        );
        assert_eq!(summary(&call).verb, "MCP call");
        assert_eq!(summary(&call).target, "github_search");
        let card = card(&call, Phase::Idle, false, None);
        let joined = texts(&card.lines).join("\n");
        assert!(joined.contains("\"query\": \"x\""), "{joined}");
        assert!(joined.contains("found 2"), "{joined}");
    }

    #[test]
    fn a_retrieve_counts_as_a_log_with_a_window() {
        let call = call(
            "retrieve",
            serde_json::json!({ "id": "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b", "stream": "stdout" }),
            serde_json::json!({
                "stdout": "the log",
                "start_line": 10,
                "end_line": 20,
                "total_lines": 300,
            }),
        );
        let summary = summary(&call);
        assert_eq!(summary.verb, "Retrieved");
        assert_eq!(summary.target, "2e3f4a5b stdout");
        assert_eq!(summary.range.as_deref(), Some("L10-20"));
        assert_eq!(
            card(&call, Phase::Idle, false, None).subject.as_deref(),
            Some("2e3f4a5b stdout")
        );

        // The page itself is not the transcript's: a card says where it is, and
        // opening a card in place does not change that. Only the detail view's
        // uncapped form builds the text.
        for expanded in [false, true] {
            let card = card(&call, Phase::Idle, expanded, None);
            assert_eq!(texts(&card.lines), vec![RETRIEVE_HINT]);
            assert_eq!(card.hidden, 0, "there is no count to report");
        }
        assert_eq!(texts(&full_body(&call, Phase::Idle)), vec!["the log"]);
    }

    #[test]
    fn a_delegate_shows_its_steps_and_only_opens_its_answer() {
        let mut call = call(
            "delegate",
            serde_json::json!({ "description": "Find the parser" }),
            serde_json::json!({ "answer": "it lives in parse.rs" }),
        );
        call.subagent = Some(SubagentSnapshot {
            mode: SubagentMode::Explore,
            description: "Find the parser".to_owned(),
            started_ms: 0,
            steps: vec![
                SubagentStep {
                    name: "shell".to_owned(),
                    target: "rg parser".to_owned(),
                    status: SubagentStepStatus::Ok,
                },
                SubagentStep {
                    name: "read_file".to_owned(),
                    target: "parse.rs".to_owned(),
                    status: SubagentStepStatus::Running,
                },
            ],
        });

        let collapsed = card(&call, Phase::Idle, false, None);
        assert_eq!(collapsed.heading, "Find the parser");
        assert!(
            !texts(&collapsed.lines)
                .iter()
                .any(|text| text.contains("it lives")),
            "the answer stays closed: {:?}",
            texts(&collapsed.lines)
        );
        assert!(texts(&collapsed.lines)
            .iter()
            .any(|text| text.contains("parse.rs")));

        let expanded = card(&call, Phase::Idle, true, None);
        assert!(
            texts(&expanded.lines)
                .iter()
                .any(|text| text.contains("it lives")),
            "{:?}",
            texts(&expanded.lines)
        );
    }

    #[test]
    fn a_review_reads_as_a_report_and_never_as_json() {
        let args = serde_json::json!({ "mode": "review", "task": "Review the retry change" });
        let report = |status: &str, findings: serde_json::Value| {
            serde_json::json!({
                "mode": "review",
                "status": status,
                "answer": "One problem.",
                "findings": findings,
                "warnings": ["the instructions were cut"],
                "denied": []
            })
        };
        let finding = serde_json::json!([{
            "severity": "major",
            "title": "Retry ignores cancellation",
            "file": "src/retry.rs",
            "line": 88,
            "detail": "The sleep is not raced."
        }]);
        let done = call("delegate", args.clone(), report("complete", finding));
        let closed = card(&done, Phase::Idle, false, None);
        assert_eq!(closed.subject.as_deref(), Some("Review the retry change"));
        assert_eq!(
            texts(&closed.lines),
            vec![
                "1 major",
                "Warning: the instructions were cut",
                "major src/retry.rs:88 Retry ignores cancellation",
            ]
        );
        let open = texts(&card(&done, Phase::Idle, true, None).lines).join("\n");
        assert!(open.contains("One problem.") && open.contains("  The sleep is not raced."));
        assert!(!open.contains('{'), "{open}");

        let first = |result| {
            let call = call("delegate", args.clone(), result);
            texts(&card(&call, Phase::Idle, false, None).lines)[0].to_owned()
        };
        assert_eq!(
            first(report("complete", serde_json::json!([]))),
            "No problems found"
        );
        assert!(first(report("incomplete", serde_json::json!([]))).starts_with("Incomplete"));
        assert_eq!(
            first(serde_json::json!({ "error": "nothing_to_review", "message": "no changes" })),
            "no changes"
        );
    }

    #[test]
    fn the_stored_shell_and_mcp_shapes_both_read_as_text() {
        let shell = serde_json::json!({ "stdout": "out", "stderr": "err", "exit_code": 1 });
        assert_eq!(original_text(&shell), "out\nerr");

        let mcp = serde_json::json!({ "kind": "mcp", "text": "the server said" });
        assert_eq!(original_text(&mcp), "the server said");

        assert_eq!(original_text(&serde_json::json!({})), "");
    }

    #[test]
    fn an_unknown_tool_still_gets_a_summary() {
        let call = call(
            "mystery",
            serde_json::json!({ "path": "a.rs" }),
            serde_json::json!({ "nested": { "a": 1 } }),
        );
        assert_eq!(summary(&call).verb, "mystery");
        assert_eq!(summary(&call).target, "a.rs");
        let card = card(&call, Phase::Idle, false, None);
        assert!(texts(&card.lines).join("").contains("nested"));
    }
}

#[cfg(test)]
mod decision_tests {
    use robi_core::message::{ApprovalStatus, ExecutionStatus};

    use super::*;

    fn pending() -> ToolCall {
        let mut call = ToolCall::new("shell", serde_json::json!({ "command": "ls" }));
        call.approval_status = ApprovalStatus::Pending;
        call.execution_status = ExecutionStatus::NotStarted;
        call
    }

    #[test]
    fn a_pending_call_is_a_question_only_while_the_turn_is_idle() {
        let call = pending();
        // A pause: the turn stopped and this call is why.
        assert!(needs_decision(&call, Phase::Idle));
        // The turn is working: every call is `pending` + `not_started` until its
        // own execution starts, which is how a model's request arrives. That is
        // next in line, not a question, and it is the bug this predicate fixes.
        assert!(!needs_decision(&call, Phase::Thinking));
        assert!(!needs_decision(&call, Phase::Responding));
    }

    #[test]
    fn a_call_that_ran_without_asking_is_never_a_question() {
        let mut call = pending();
        // The loop clears approval only when a sibling needs a decision, so a
        // call that ran without asking can still read `pending` in the store.
        call.execution_status = ExecutionStatus::Succeeded;
        assert!(!needs_decision(&call, Phase::Idle));

        call.approval_status = ApprovalStatus::Rejected;
        call.execution_status = ExecutionStatus::NotStarted;
        assert!(!needs_decision(&call, Phase::Idle));
    }

    #[test]
    fn the_idle_card_says_waiting_and_the_busy_one_says_running() {
        let call = pending();
        let waiting = card(&call, Phase::Idle, false, None);
        assert_eq!(waiting.heading, format!("shell \u{b7} {REQUIRES_APPROVAL}"));
        assert!(waiting.lines.is_empty(), "{:?}", texts(&waiting.lines));

        let running = card(&call, Phase::Thinking, false, None);
        assert_eq!(texts(&running.lines), vec![RUNNING_LABEL]);
        assert_eq!(
            running.heading, "shell \u{b7} running",
            "next in line reads as work, not as a stall"
        );
    }

    #[test]
    fn a_running_call_reads_running_even_in_an_idle_frame() {
        // The frame and the row can disagree for one tick; execution wins.
        let mut call = pending();
        call.execution_status = ExecutionStatus::Running;
        assert!(is_running(&call, Phase::Idle));
        assert_eq!(
            texts(&card(&call, Phase::Idle, false, None).lines),
            vec![RUNNING_LABEL]
        );
    }

    #[test]
    fn a_finished_call_is_not_running_whatever_the_phase_says() {
        let mut call = pending();
        for status in [
            ExecutionStatus::Succeeded,
            ExecutionStatus::Failed,
            ExecutionStatus::Cancelled,
            ExecutionStatus::TimedOut,
        ] {
            call.execution_status = status;
            assert!(!is_running(&call, Phase::Thinking), "{status:?}");
        }
    }

    fn texts(lines: &[CardLine]) -> Vec<&str> {
        lines.iter().map(|line| line.text.as_str()).collect()
    }
}
