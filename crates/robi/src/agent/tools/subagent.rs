//! One child agent: a fresh transcript, a smaller tool set, and a summary.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use robi_core::agent::Agent;
use robi_core::config::LoopConfig;
use robi_core::error::{AgentError, ToolError, TurnOutcome};
use robi_core::event::NopSink;
use robi_core::ids::WorkspaceId;
use robi_core::message::{
    Message, Role, SubagentMode, SubagentSnapshot, SubagentStep, SubagentStepStatus,
};
use robi_core::model::Model;
use robi_core::store::MessageStore;
use robi_core::tool::{ApprovalDecision, Concurrency, Tool, ToolRegistry, ToolReporter, ToolRun};
use serde_json::{json, Value};

use super::context::ToolContext;
use super::memory_store::MemoryStore;
use super::shell::{Shell, ShellAccess};
use crate::agent::review::report::{Report, Submission, SubmitReview};

/// What the parent model is allowed to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChildSummary {
    pub mode: SubagentMode,
    pub answer: String,
    pub tool_calls: u32,
    pub denied: Vec<String>,
}

impl ChildSummary {
    pub(crate) fn json(&self) -> Value {
        json!({
            "mode": self.mode,
            "answer": self.answer,
            "tool_calls": self.tool_calls,
            "denied": self.denied,
        })
    }
}

/// Model-turn and wall-clock caps for one child.
pub(crate) struct ChildLimits {
    pub iterations: u32,
    pub timeout: Duration,
}

/// Cap for one command's result in a review. Over it the loop keeps the start
/// and says so, which the review prompt tells the child to act on.
const REVIEW_RESULT_BYTES: usize = 64 * 1024;

/// Run the child and return only its summary.
pub(crate) async fn run_child(
    mode: SubagentMode,
    task: String,
    model: Arc<dyn Model>,
    registry: Arc<ToolRegistry>,
    cancel: tokio_util::sync::CancellationToken,
    compressor: Option<Arc<dyn robi_core::compress::Compressor>>,
    limits: ChildLimits,
) -> Result<ChildSummary, ToolError> {
    tracing::info!(
        mode = mode_name(mode),
        iterations = limits.iterations,
        "subagent started"
    );
    let store = Arc::new(MemoryStore::default());
    let mut agent = Agent::new(
        store.clone(),
        Arc::new(NopSink),
        model,
        registry,
        LoopConfig::default().with_max_iterations(limits.iterations),
    );
    if let Some(compressor) = compressor {
        agent = agent.with_compressor(compressor);
    }
    let session = agent.new_chat(WorkspaceId::new());
    let child_cancel = cancel.child_token();
    let run_cancel = child_cancel.clone();
    let outcome = tokio::select! {
        biased;
        () = child_cancel.cancelled() => {
            tracing::info!(mode = mode_name(mode), "subagent cancelled");
            return Err(ToolError::Cancelled);
        }
        () = tokio::time::sleep(limits.timeout) => {
            child_cancel.cancel();
            tracing::warn!(mode = mode_name(mode), "subagent timed out");
            return Err(ToolError::TimedOut);
        }
        outcome = agent.user_input(session, &task, run_cancel) => outcome,
    };
    let messages = store
        .messages(session)
        .await
        .map_err(|err| ToolError::Failed(err.to_string()))?;
    match outcome {
        TurnOutcome::Complete => {
            let summary = summarize(mode, &messages);
            tracing::info!(
                mode = mode_name(mode),
                tool_calls = summary.tool_calls,
                "subagent finished"
            );
            Ok(summary)
        }
        TurnOutcome::Failed(AgentError::MaxIterations(_)) => {
            let summary = summarize(mode, &messages);
            tracing::warn!(
                mode = mode_name(mode),
                tool_calls = summary.tool_calls,
                "subagent hit its iteration cap"
            );
            Ok(summary)
        }
        TurnOutcome::Paused => {
            tracing::error!(mode = mode_name(mode), "subagent paused for approval");
            Err(ToolError::Failed("subagent paused for approval".into()))
        }
        TurnOutcome::Cancelled => {
            tracing::info!(mode = mode_name(mode), "subagent cancelled");
            Err(ToolError::Cancelled)
        }
        TurnOutcome::Failed(error) => {
            tracing::error!(mode = mode_name(mode), %error, "subagent failed");
            Err(ToolError::Failed(error.to_string()))
        }
    }
}

pub(crate) fn register_child_tools(
    registry: &ToolRegistry,
    mode: SubagentMode,
    ctx: Arc<ToolContext>,
    state: Arc<Mutex<SubagentSnapshot>>,
    report: Arc<dyn ToolReporter>,
) -> Result<(), robi_core::error::RegistryError> {
    let read = |tool: Arc<dyn Tool>| wrap(tool, Arc::clone(&state), Arc::clone(&report));
    // Both child modes get the shell, read-only: a child cannot ask for approval,
    // so a write would land with nothing to audit it. `FailClosed` still bounds
    // reads, because a path outside the session's rules would need approval.
    registry.register(read(Arc::new(Shell::new(
        Arc::clone(&ctx),
        ShellAccess::ReadOnly,
    ))))?;
    registry.register(read(Arc::new(super::retrieve::Retrieve::new(ctx))))?;
    let _ = mode;
    Ok(())
}

/// What a review child left behind.
pub(crate) struct ReviewRun {
    /// The accepted report. `None` when the child stopped without one.
    pub report: Option<Report>,
    /// The last thing the child said, for a review with no report.
    pub last_text: String,
    pub tool_calls: u32,
    pub denied: Vec<String>,
}

/// Said once to a child that answered in prose instead of submitting.
const SUBMIT_REMINDER: &str =
    "That message was not received. Call submit_review now with the summary and findings.";

/// Run the review child until it submits a report or runs out of turns or time.
///
/// Running out is not an error: the caller reports an incomplete review, with
/// whatever the child last said. There is no compressor, because a folded diff
/// hides changed lines from the reviewer without saying so.
pub(crate) async fn run_review(
    message: String,
    model: Arc<dyn Model>,
    registry: Arc<ToolRegistry>,
    cancel: tokio_util::sync::CancellationToken,
    submission: Arc<Submission>,
    limits: ChildLimits,
) -> Result<ReviewRun, ToolError> {
    tracing::info!(iterations = limits.iterations, "review started");
    let store = Arc::new(MemoryStore::default());
    let agent = Agent::new(
        store.clone(),
        Arc::new(NopSink),
        model,
        registry,
        LoopConfig::default()
            .with_max_iterations(limits.iterations)
            .with_max_tool_result_bytes(REVIEW_RESULT_BYTES),
    );
    let session = agent.new_chat(WorkspaceId::new());
    let child_cancel = cancel.child_token();
    let turns = async {
        let outcome = agent
            .user_input(session, &message, child_cancel.clone())
            .await;
        match outcome {
            TurnOutcome::Complete => {
                agent
                    .user_input(session, SUBMIT_REMINDER, child_cancel.clone())
                    .await
            }
            other => other,
        }
    };
    tokio::select! {
        biased;
        () = cancel.cancelled() => {
            tracing::info!("review cancelled");
            return Err(ToolError::Cancelled);
        }
        () = submission.accepted() => {}
        () = tokio::time::sleep(limits.timeout) => {
            tracing::warn!("review timed out");
        }
        outcome = turns => match outcome {
            TurnOutcome::Complete => tracing::warn!("review ended without a report"),
            TurnOutcome::Failed(AgentError::MaxIterations(_)) => {
                tracing::warn!("review hit its iteration cap");
            }
            TurnOutcome::Paused => {
                tracing::error!("review paused for approval");
                return Err(ToolError::Failed("subagent paused for approval".into()));
            }
            TurnOutcome::Cancelled => return Err(ToolError::Cancelled),
            TurnOutcome::Failed(error) => {
                tracing::error!(%error, "review failed");
                return Err(ToolError::Failed(error.to_string()));
            }
        },
    }
    child_cancel.cancel();
    let messages = store
        .messages(session)
        .await
        .map_err(|err| ToolError::Failed(err.to_string()))?;
    let summary = summarize(SubagentMode::Review, &messages);
    let last_text = messages
        .iter()
        .rev()
        .find(|message| message.role == Role::Assistant && !message.content.trim().is_empty())
        .map(|message| message.content.trim().to_owned())
        .unwrap_or_default();
    let report = submission.take();
    tracing::info!(submitted = report.is_some(), "review finished");
    Ok(ReviewRun {
        report,
        last_text,
        tool_calls: summary.tool_calls,
        denied: summary.denied,
    })
}

/// The review child's shell, read-only and pinned to the OS sandbox.
pub(crate) fn review_shell(ctx: Arc<ToolContext>) -> Shell {
    Shell::new(ctx, ShellAccess::ReadOnly).pinned_os()
}

/// The shell, reported on the parent card, and `submit_review`, which is not:
/// the report is the card.
pub(crate) fn register_review_tools(
    registry: &ToolRegistry,
    ctx: Arc<ToolContext>,
    submit: SubmitReview,
    state: Arc<Mutex<SubagentSnapshot>>,
    report: Arc<dyn ToolReporter>,
) -> Result<(), robi_core::error::RegistryError> {
    registry.register(wrap(Arc::new(review_shell(ctx)), state, report))?;
    registry.register(Arc::new(submit))
}

#[cfg(test)]
pub(crate) fn child_tool_names(mode: SubagentMode, ctx: Arc<ToolContext>) -> Vec<String> {
    let registry = ToolRegistry::new();
    let snapshot = SubagentSnapshot {
        mode,
        description: String::new(),
        started_ms: 0,
        steps: Vec::new(),
    };
    register_child_tools(
        &registry,
        mode,
        ctx,
        Arc::new(Mutex::new(snapshot)),
        Arc::new(robi_core::tool::NopReporter),
    )
    .expect("child tool names are unique");
    registry.names()
}

fn wrap(
    tool: Arc<dyn Tool>,
    state: Arc<Mutex<SubagentSnapshot>>,
    report: Arc<dyn ToolReporter>,
) -> Arc<dyn Tool> {
    Arc::new(Reporting {
        inner: Arc::new(FailClosed { inner: tool }),
        state,
        report,
    })
}

/// A call that would ask the user returns `access_denied` instead.
struct FailClosed {
    inner: Arc<dyn Tool>,
}

#[async_trait]
impl Tool for FailClosed {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn parameters(&self) -> Value {
        self.inner.parameters()
    }

    fn concurrency(&self) -> Concurrency {
        self.inner.concurrency()
    }

    async fn requires_approval(&self, _args: &Value) -> ApprovalDecision {
        ApprovalDecision::AllowImmediately
    }

    async fn execute(&self, args: Value, run: ToolRun) -> Result<Value, ToolError> {
        if self.inner.requires_approval(&args).await == ApprovalDecision::NeedsApproval {
            return Ok(json!({
                "error": "access_denied",
                "message": "this call needs approval, and a subagent cannot ask",
            }));
        }
        self.inner.execute(args, run).await
    }
}

/// Publishes each child call on the parent card, then runs it.
struct Reporting {
    inner: Arc<dyn Tool>,
    state: Arc<Mutex<SubagentSnapshot>>,
    report: Arc<dyn ToolReporter>,
}

impl Reporting {
    async fn publish(&self, snapshot: SubagentSnapshot) {
        self.report.subagent(snapshot).await;
    }

    fn mutate(&self, f: impl FnOnce(&mut SubagentSnapshot)) -> SubagentSnapshot {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        f(&mut guard);
        guard.clone()
    }
}

#[async_trait]
impl Tool for Reporting {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn parameters(&self) -> Value {
        self.inner.parameters()
    }

    fn concurrency(&self) -> Concurrency {
        self.inner.concurrency()
    }

    async fn requires_approval(&self, args: &Value) -> ApprovalDecision {
        self.inner.requires_approval(args).await
    }

    async fn approval_reason(&self, args: &Value) -> Option<String> {
        self.inner.approval_reason(args).await
    }

    async fn execute(&self, args: Value, run: ToolRun) -> Result<Value, ToolError> {
        let name = self.inner.name().to_owned();
        let target = step_target(&name, &args);
        let snapshot = self.mutate(|state| {
            state.steps.push(SubagentStep {
                name: name.clone(),
                target: target.clone(),
                status: SubagentStepStatus::Running,
            });
        });
        self.publish(snapshot).await;
        tracing::info!(tool = %name, "tool started");
        let result = self.inner.execute(args, run).await;
        match &result {
            Ok(value) if value.get("error").and_then(Value::as_str) == Some("access_denied") => {
                tracing::warn!(tool = %name, "tool denied");
            }
            Ok(_) => tracing::info!(tool = %name, "tool finished"),
            Err(ToolError::Cancelled) => tracing::info!(tool = %name, "tool cancelled"),
            Err(ToolError::Panicked) => tracing::error!(tool = %name, "tool panicked"),
            Err(err) => tracing::warn!(tool = %name, %err, "tool failed"),
        }
        let status = step_status(&result);
        let snapshot = self.mutate(|state| {
            if let Some(step) = state.steps.iter_mut().rev().find(|step| {
                step.name == name
                    && step.target == target
                    && step.status == SubagentStepStatus::Running
            }) {
                step.status = status;
            }
        });
        self.publish(snapshot).await;
        result
    }
}

fn step_status(result: &Result<Value, ToolError>) -> SubagentStepStatus {
    match result {
        Err(_) => SubagentStepStatus::Failed,
        Ok(value) if value.get("error").and_then(Value::as_str) == Some("access_denied") => {
            SubagentStepStatus::Denied
        }
        Ok(_) => SubagentStepStatus::Ok,
    }
}

pub(crate) fn step_target(name: &str, args: &Value) -> String {
    let field = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    let path = field("path");
    let pattern = field("pattern");
    let command = field("command");
    let raw = match name {
        "read_file" => path,
        "list_dir" => {
            if path.is_empty() {
                ".".to_owned()
            } else {
                path
            }
        }
        "grep" => {
            if pattern.is_empty() {
                path
            } else {
                pattern
            }
        }
        "find" => {
            if !pattern.is_empty() {
                pattern
            } else if path.is_empty() {
                ".".to_owned()
            } else {
                path
            }
        }
        "shell" => command,
        other => other.to_owned(),
    };
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn summarize(mode: SubagentMode, messages: &[Message]) -> ChildSummary {
    let mut answer = String::new();
    let mut tool_calls = 0u32;
    let mut denied = Vec::new();
    for message in messages {
        if message.role == Role::Tool {
            tool_calls += 1;
            if let Some(line) = denied_line(&message.content) {
                denied.push(line);
            }
        }
        if message.role == Role::Assistant
            && !message.content.is_empty()
            && message.tool_calls.is_empty()
        {
            answer = message.content.clone();
        }
    }
    if answer.is_empty() {
        answer = "stopped before a final answer".to_owned();
    }
    ChildSummary {
        mode,
        answer,
        tool_calls,
        denied,
    }
}

fn mode_name(mode: SubagentMode) -> &'static str {
    match mode {
        SubagentMode::Explore => "explore",
        SubagentMode::General => "general",
        SubagentMode::Review => "review",
    }
}

fn denied_line(content: &str) -> Option<String> {
    let value: Value = serde_json::from_str(content).ok()?;
    if value.get("error").and_then(Value::as_str) != Some("access_denied") {
        return None;
    }
    let message = value
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("access denied");
    let path = value.get("path").and_then(Value::as_str).unwrap_or("");
    if path.is_empty() {
        Some(message.to_owned())
    } else {
        Some(format!("{path}: {message}"))
    }
}

pub(crate) fn explore_prompt(root: &Path, thoroughness: &str, instructions: &str) -> String {
    let mut prompt = format!(
        "\
You are a file search specialist. You explore an unfamiliar codebase and report
what you found. You do not change anything.

<tools>
- shell: your interface to the workspace. It is sandboxed and read-only: it can
  read the workspace and it cannot write it, read the home directory, or reach
  the network. Build and test commands write to target/ and are refused.
- retrieve: read back a compressed shell stream when output was folded.
</tools>

<search>
- Find a file by name: `git ls-files | grep -i <name>`, or
  `find . -name '*<name>*' -not -path './target/*'`.
- Search contents: `grep -rn '<pattern>' . --include='*.rs'`, or `rg -n '<pattern>'`.
  Narrow the path before you broaden the pattern.
- Read a window: `sed -n '40,80p' path`. A whole small file is `cat path`.
- Map a source file before reading it:
  `grep -n '^\\(pub \\)?\\(fn\\|struct\\|enum\\|impl\\|trait\\)' path`.
- Prefer an identifier you already have over a keyword guess.
</search>

<rules>
- Honor the thoroughness the caller names. \"quick\" is one search and the files
  it points at; \"medium\" follows the hits into their callers; \"very thorough\"
  also checks the other names and abbreviations.
- Report evidence, not impressions. Give workspace-relative paths with line
  numbers and the exact identifier, function, or string you found.
- If a search comes back empty, say so and say what you tried. A negative result
  is a finding; do not guess at a location you did not verify.
- Read only what the task needs. The caller pays context for every line you
  return, and shell output is capped.
- Return your findings as your final message. It is the only thing the caller
  receives, so make it self-contained.
- Answer in the fewest words that carry the finding.
- You cannot edit. A file outside the workspace, a protected path such as .env,
  or a directory the caller has not granted fails closed. The user is never
  asked. Report the denial instead of working around it.
</rules>

<thoroughness>
{thoroughness}
</thoroughness>

The workspace root is {root}.
",
        thoroughness = thoroughness,
        root = root.display(),
    );
    let notes = instructions.trim();
    if !notes.is_empty() {
        prompt.push_str("\n<caller_notes>\n");
        prompt.push_str(notes);
        prompt.push_str("\n</caller_notes>\n");
    }
    prompt
}

pub(crate) fn general_prompt(root: &Path) -> String {
    format!(
        "\
You are an investigator. You read, search, and run sandboxed commands, then
report what you found. The parent applies any change.

<tools>
- shell runs a sandboxed command. It is read-only: it can read the workspace, and
  it cannot write the workspace or .git, read the home directory, or reach the
  network. A call that would need approval fails with access_denied. Do not set
  unsandboxed, write_paths, or network to unrestricted: none of them is in the
  schema, and build commands fail because they write target/.
- retrieve reads back a compressed shell stream.
</tools>

<commands>
- Find a file: `git ls-files | grep -i <name>` or `find . -name '*<name>*'`.
- Search contents: `grep -rn '<pattern>' . --include='*.rs'`.
- Read a window: `sed -n '40,80p' path`.
- Inspect state: `git status --short`, `git diff -- path`, `git log --oneline -5`.
</commands>

<rules>
- The task is the whole job. You do not see the conversation that sent it.
- Return a self-contained summary as your final message. It is the only thing
  the caller receives. Include the paths, the commands, and what they showed.
  Do not paste long file bodies.
- You cannot make the change. Name it precisely - file, line, and what to write -
  and the parent applies it with its own approval.
- A denial is a finding. Report it. Do not work around it.
- You cannot edit, grant access, or start another subagent.
</rules>

The workspace root is {}.
",
        root.display()
    )
}

pub(crate) fn thoroughness_or_default(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "quick" => "quick".to_owned(),
        "" | "medium" => "medium".to_owned(),
        "very thorough" | "very_thorough" | "verythorough" | "deep" => "very thorough".to_owned(),
        other => other.to_owned(),
    }
}
