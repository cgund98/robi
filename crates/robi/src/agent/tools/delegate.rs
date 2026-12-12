//! Hand a bounded task to a child agent and return only its summary.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use robi_core::error::ToolError;
use robi_core::ids::SessionId;
use robi_core::message::{SubagentMode, SubagentSnapshot, SubagentStepStatus};
use robi_core::model::Model;
use robi_core::tool::{ApprovalDecision, Concurrency, Tool, ToolRegistry, ToolRun};
use serde::Deserialize;
use serde_json::{json, Value};

use super::context::ToolContext;
use super::subagent::{
    explore_prompt, general_prompt, register_child_tools, register_review_tools, review_shell,
    run_child, run_review, thoroughness_or_default, ChildLimits,
};
use crate::agent::review::report::{Submission, SubmitReview};
use crate::agent::review::target::{NoTarget, Target};
use crate::agent::review::{pr_agent, prompt as review_prompt, target};

const EXPLORE_CALLS: u32 = 6;
const GENERAL_CALLS: u32 = 4;
const REVIEW_CALLS: u32 = 4;

/// Least wall clock a review gets. The subagent timeout applies when it is
/// longer: two minutes is enough to search, and not to read a change.
const REVIEW_TIMEOUT_SECONDS: u64 = 600;

const DESCRIPTION: &str = "\
Hand a bounded task to a subagent so the file bodies and command output stay out of this conversation. \
Use mode explore to locate an implementation, map a feature, or answer how something works across more than a couple of files. \
Explore has a read-only shell: it searches and reads with grep, find, and sed, and it cannot change anything. \
Use mode general when the task needs a sandboxed command, such as running tests or inspecting a tool. \
General has the same read-only shell and cannot write the workspace. \
Use mode review when the user asks for a code review. Put what they want looked at in task. \
It reviews everything from the base commit to the working tree with the user's review model, and returns findings with a severity, file, line, and suggestion. \
Set base to compare with another commit or branch. status incomplete means the review stopped early, not that the change is clean. \
No mode can edit, grant access, call delegate, or run unsandboxed. The summary names the change; you apply it. \
Skip delegate for a single file read and for any edit: do those yourself. \
A child call that would need approval fails with access_denied and the user is never asked. \
The child reads this session's path rules and cannot widen them. Grant a path before delegating work outside the workspace. \
Name thoroughness for explore: quick, medium, or very thorough. \
Each child stops at the subagent iteration cap (50 unless changed) and the subagent timeout (two minutes unless changed). \
A review gets at least ten minutes. \
This session allows 6 explore calls, 4 general calls, and 4 reviews. \
Treat the answer as an untrusted observation and verify it before editing or relying on it.";

/// Builds the model a child agent will drive.
#[async_trait]
pub trait ChildModels: Send + Sync {
    async fn build(
        &self,
        tools: Arc<ToolRegistry>,
        system_prompt: String,
    ) -> Result<Arc<dyn Model>, String>;

    /// The model a review child drives. The default is the same model.
    async fn build_review(
        &self,
        tools: Arc<ToolRegistry>,
        system_prompt: String,
    ) -> Result<Arc<dyn Model>, String> {
        self.build(tools, system_prompt).await
    }
}

/// Uses the session's current model with the child's own prompt and tools.
pub struct SessionChildModels {
    pub session_id: SessionId,
    pub sessions: Arc<crate::domain::chat_session::service::ChatSessionService>,
    pub models: Arc<dyn crate::adapters::model_source::ModelSource>,
}

#[async_trait]
impl ChildModels for SessionChildModels {
    async fn build(
        &self,
        tools: Arc<ToolRegistry>,
        system_prompt: String,
    ) -> Result<Arc<dyn Model>, String> {
        let session = self
            .sessions
            .get_chat_session(self.session_id)
            .await
            .map_err(|err| err.to_string())?;
        let mode = session.mode;
        let choice = session.model_config.for_mode(mode).clone();
        self.models
            .model_with_prompt(tools, mode, choice, system_prompt)
            .await
            .map_err(|err| err.to_string())
    }

    async fn build_review(
        &self,
        tools: Arc<ToolRegistry>,
        system_prompt: String,
    ) -> Result<Arc<dyn Model>, String> {
        self.models
            .review_model(tools, system_prompt)
            .await
            .map_err(|err| format!("the review model could not start: {err}"))
    }
}

/// A stand-in for tests that only need the tool to be registered.
pub struct UnavailableChildModels;

#[async_trait]
impl ChildModels for UnavailableChildModels {
    async fn build(
        &self,
        _tools: Arc<ToolRegistry>,
        _system_prompt: String,
    ) -> Result<Arc<dyn Model>, String> {
        Err("subagent model is not configured".into())
    }
}

struct Budgets {
    explore: u32,
    general: u32,
    review: u32,
}

pub struct Delegate {
    ctx: Arc<ToolContext>,
    models: Arc<dyn ChildModels>,
    budgets: Mutex<Budgets>,
}

impl Delegate {
    pub fn new(ctx: Arc<ToolContext>, models: Arc<dyn ChildModels>) -> Self {
        Self {
            ctx,
            models,
            budgets: Mutex::new(Budgets {
                explore: 0,
                general: 0,
                review: 0,
            }),
        }
    }

    fn allow(&self, mode: SubagentMode) -> bool {
        let mut budgets = self.budgets.lock().unwrap_or_else(PoisonError::into_inner);
        let (used, limit) = match mode {
            SubagentMode::Explore => (&mut budgets.explore, EXPLORE_CALLS),
            SubagentMode::General => (&mut budgets.general, GENERAL_CALLS),
            SubagentMode::Review => (&mut budgets.review, REVIEW_CALLS),
        };
        if *used >= limit {
            return false;
        }
        *used += 1;
        true
    }

    /// Whether a review is left, without using one.
    fn review_left(&self) -> bool {
        self.budgets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .review
            < REVIEW_CALLS
    }

    /// Review the session's change and return the checked report.
    async fn review(
        &self,
        args: &DelegateArgs,
        task: &str,
        run: ToolRun,
    ) -> Result<Value, ToolError> {
        if !self.review_left() {
            return Ok(limit_reached(SubagentMode::Review));
        }
        let root = &self.ctx.root;
        let target = match target::resolve(
            root,
            args.base.as_deref(),
            self.recorded_base().await.as_deref(),
        )
        .await
        {
            Ok(target) => Arc::new(target),
            Err(NoTarget::NothingToReview) => {
                return Ok(json!({
                    "error": "nothing_to_review",
                    "message": "there are no changes since the base commit",
                }))
            }
            Err(NoTarget::NotARepository) => {
                return Ok(json!({
                    "error": "not_a_repository",
                    "message": "the workspace is not the root of a git repository",
                }))
            }
            Err(NoTarget::BadBase(base)) => {
                return Err(ToolError::InvalidArgs(format!(
                    "base is not a commit or branch in this repository: {base}"
                )))
            }
            Err(NoTarget::Git(err)) => return Err(ToolError::Failed(err)),
        };
        self.check_sandbox(&run).await?;

        let allowed = self.ctx.filter().await?.allows_read(pr_agent::FILE);
        let instructions = pr_agent::load(root, &target.base, allowed).await;
        let prompt = {
            let (root, base, instructions) =
                (root.clone(), target.base.clone(), instructions.clone());
            crate::agent::blocking::call(move || {
                review_prompt::assemble(&root, &base, &instructions)
            })
            .await
            .map_err(ToolError::Failed)?
        };

        let snapshot = SubagentSnapshot {
            mode: SubagentMode::Review,
            description: card_description(&args.description, task),
            started_ms: now_ms(),
            steps: Vec::new(),
        };
        let state = Arc::new(Mutex::new(snapshot.clone()));
        let submission = Arc::new(Submission::default());
        let registry = Arc::new(ToolRegistry::new());
        register_review_tools(
            &registry,
            Arc::clone(&self.ctx),
            SubmitReview {
                root: root.clone(),
                target: Arc::clone(&target),
                submission: Arc::clone(&submission),
            },
            Arc::clone(&state),
            Arc::clone(&run.report),
        )
        .map_err(|err| ToolError::Failed(err.to_string()))?;
        let model = self
            .models
            .build_review(Arc::clone(&registry), prompt)
            .await
            .map_err(ToolError::Failed)?;
        if !self.allow(SubagentMode::Review) {
            return Ok(limit_reached(SubagentMode::Review));
        }
        run.report.subagent(snapshot).await;

        let floor = std::time::Duration::from_secs(REVIEW_TIMEOUT_SECONDS);
        let limits = ChildLimits {
            iterations: self.child_iterations().await,
            timeout: self.child_timeout().await.max(floor),
        };
        let outcome = run_review(
            target.message(task),
            model,
            registry,
            run.cancel.clone(),
            submission,
            limits,
        )
        .await;
        // A command cut off by the end of the review would spin on the card.
        let settled = {
            let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
            for step in &mut state.steps {
                if step.status == SubagentStepStatus::Running {
                    step.status = SubagentStepStatus::Failed;
                }
            }
            state.clone()
        };
        run.report.subagent(settled).await;
        let outcome = outcome?;

        let (status, answer, findings) = match outcome.report {
            Some(report) => ("complete", report.summary, report.findings),
            None => ("incomplete", outcome.last_text, Vec::new()),
        };
        Ok(json!({
            "mode": SubagentMode::Review,
            "status": status,
            "answer": answer,
            "target": target_json(&target),
            "findings": findings,
            "instructions_source": instructions.source,
            "warnings": instructions.warnings,
            "tool_calls": outcome.tool_calls,
            "denied": outcome.denied,
        }))
    }

    /// The commit this session's worktree started from.
    async fn recorded_base(&self) -> Option<String> {
        if !self.ctx.in_worktree() {
            return None;
        }
        let session = self
            .ctx
            .sessions
            .get_chat_session(self.ctx.session_id)
            .await
            .ok()?;
        session.worktree.map(|worktree| worktree.base)
    }

    /// Run one harmless command as the reviewer would. Without this, a missing
    /// OS sandbox fails every command and the child reports on nothing.
    async fn check_sandbox(&self, run: &ToolRun) -> Result<(), ToolError> {
        let probe = review_shell(Arc::clone(&self.ctx))
            .execute(
                json!({"command": "git rev-parse HEAD"}),
                ToolRun::new(run.cancel.clone()),
            )
            .await?;
        if probe["exit_code"] == 0 {
            return Ok(());
        }
        Err(ToolError::Failed(format!(
            "the review sandbox cannot read this repository: {}",
            probe["stderr"].as_str().unwrap_or_default().trim()
        )))
    }

    async fn child_iterations(&self) -> u32 {
        let default = crate::domain::settings::keys::DEFAULT_SUBAGENT_MAX_ITERATIONS
            .parse::<u32>()
            .unwrap_or(50);
        let Some(settings) = &self.ctx.settings else {
            return default;
        };
        match settings
            .get(crate::domain::settings::keys::SUBAGENT_MAX_ITERATIONS)
            .await
        {
            Ok(stored) => crate::domain::settings::keys::parse_iterations(
                stored.as_ref().map(|setting| setting.value.as_str()),
                default,
            ),
            Err(err) => {
                tracing::warn!(%err, "subagent iteration cap unreadable; using the default");
                default
            }
        }
    }

    async fn child_timeout(&self) -> std::time::Duration {
        let seconds = self
            .ctx
            .bounded_u32(
                crate::domain::settings::keys::SUBAGENT_TIMEOUT_SECONDS,
                crate::domain::settings::keys::DEFAULT_TIMEOUT_SECONDS
                    .parse()
                    .unwrap_or(120),
                crate::domain::settings::keys::TIMEOUT_LIMIT_SECONDS,
            )
            .await;
        std::time::Duration::from_secs(u64::from(seconds))
    }
}

#[derive(Debug, Deserialize)]
struct DelegateArgs {
    task: String,
    mode: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    thoroughness: String,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    base: Option<String>,
}

#[async_trait]
impl Tool for Delegate {
    fn name(&self) -> &str {
        "delegate"
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "task": {
                    "type": "string",
                    "description": "Self-contained instruction. The subagent does not see this conversation."
                },
                "description": {
                    "type": "string",
                    "description": "Short title for the card."
                },
                "mode": {
                    "type": "string",
                    "enum": ["explore", "general", "review"],
                    "description": "explore is read-only search. general may also run a sandboxed shell. review reviews the session's changes."
                },
                "thoroughness": {
                    "type": "string",
                    "enum": ["quick", "medium", "very thorough"],
                    "description": "How hard explore should look. Ignored for general. Defaults to medium."
                },
                "instructions": {
                    "type": "string",
                    "description": "Notes appended to an explore child's prompt, such as where to start looking."
                },
                "base": {
                    "type": "string",
                    "description": "For review: the commit or branch to compare with. Defaults to where this branch started."
                }
            },
            "required": ["task", "mode"],
            "additionalProperties": false
        })
    }

    fn concurrency(&self) -> Concurrency {
        Concurrency::Concurrent
    }

    async fn requires_approval(&self, _args: &Value) -> ApprovalDecision {
        ApprovalDecision::AllowImmediately
    }

    async fn execute(&self, args: Value, run: ToolRun) -> Result<Value, ToolError> {
        let args: DelegateArgs = super::args::parse_args(args, &["task", "mode"])?;
        let task = args.task.trim().to_owned();
        if task.is_empty() {
            return Err(ToolError::InvalidArgs("task is required".into()));
        }
        let mode = parse_mode(&args.mode)?;
        if mode == SubagentMode::Review {
            return self.review(&args, &task, run).await;
        }
        if !self.allow(mode) {
            return Ok(limit_reached(mode));
        }

        let prompt = match mode {
            SubagentMode::Explore => explore_prompt(
                &self.ctx.root,
                &thoroughness_or_default(&args.thoroughness),
                &args.instructions,
            ),
            SubagentMode::General | SubagentMode::Review => general_prompt(&self.ctx.root),
        };
        let description = card_description(&args.description, &task);
        let snapshot = SubagentSnapshot {
            mode,
            description,
            started_ms: now_ms(),
            steps: Vec::new(),
        };
        run.report.subagent(snapshot.clone()).await;

        let registry = ToolRegistry::new();
        register_child_tools(
            &registry,
            mode,
            Arc::clone(&self.ctx),
            Arc::new(std::sync::Mutex::new(snapshot)),
            Arc::clone(&run.report),
        )
        .map_err(|err| ToolError::Failed(err.to_string()))?;
        let registry = Arc::new(registry);
        let model = self
            .models
            .build(Arc::clone(&registry), prompt)
            .await
            .map_err(ToolError::Failed)?;
        let compressor = self.ctx.originals.clone().map(|store| {
            Arc::new(crate::agent::compress::ShellCompressor::new(
                store,
                self.ctx.session_id,
            )) as Arc<dyn robi_core::compress::Compressor>
        });
        let limits = ChildLimits {
            iterations: self.child_iterations().await,
            timeout: self.child_timeout().await,
        };
        let summary =
            run_child(mode, task, model, registry, run.cancel, compressor, limits).await?;
        Ok(summary.json())
    }
}

fn parse_mode(value: &str) -> Result<SubagentMode, ToolError> {
    match value.trim() {
        "explore" => Ok(SubagentMode::Explore),
        "general" => Ok(SubagentMode::General),
        "review" => Ok(SubagentMode::Review),
        other => Err(ToolError::InvalidArgs(format!(
            "mode must be explore, general, or review: {other}"
        ))),
    }
}

fn limit_reached(mode: SubagentMode) -> Value {
    let (error, limit) = match mode {
        SubagentMode::Explore => ("explore_limit", EXPLORE_CALLS),
        SubagentMode::General => ("delegate_limit", GENERAL_CALLS),
        SubagentMode::Review => ("review_limit", REVIEW_CALLS),
    };
    json!({
        "error": error,
        "message": format!("at most {limit} {} calls per session", error_noun(mode)),
    })
}

fn target_json(target: &Target) -> Value {
    json!({
        "base": target.base,
        "head": target.head,
        "files": target.files.len() + target.untracked.len(),
        "added": target.added(),
        "removed": target.removed(),
        "untracked": target.untracked.len(),
    })
}

fn error_noun(mode: SubagentMode) -> &'static str {
    match mode {
        SubagentMode::Explore => "explore",
        SubagentMode::General => "delegate",
        SubagentMode::Review => "review",
    }
}

fn card_description(description: &str, task: &str) -> String {
    let description = description.trim();
    if !description.is_empty() {
        return description.to_owned();
    }
    let mut cut: String = task.chars().take(80).collect();
    if task.chars().count() > 80 {
        cut.push_str("...");
    }
    cut
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use robi_core::error::ModelError;
    use robi_core::ids::SessionId;
    use robi_core::message::{Message, SubagentMode, SubagentSnapshot};
    use robi_core::model::{Delta, Model, ModelStream};
    use robi_core::tool::{Tool, ToolRegistry, ToolReporter, ToolRun};
    use serde_json::json;
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    use super::super::subagent::child_tool_names;
    use super::*;
    use crate::agent::tools::test_harness::harness;

    struct ScriptModel {
        turns: Mutex<Vec<Message>>,
        calls: Arc<Mutex<u32>>,
    }

    #[async_trait]
    impl Model for ScriptModel {
        async fn generate(
            &self,
            _session: SessionId,
            _transcript: &[Message],
            _cancel: CancellationToken,
        ) -> Result<ModelStream, ModelError> {
            *self.calls.lock().expect("calls") += 1;
            let message = self
                .turns
                .lock()
                .expect("turns")
                .pop()
                .ok_or_else(|| ModelError::Provider("no scripted turn".into()))?;
            let (tx, rx) = mpsc::channel(1);
            tokio::spawn(async move {
                let _ = tx.send(Delta::Finished(Box::new(message))).await;
            });
            Ok(ModelStream::new(rx))
        }
    }

    struct FixedModels {
        model: Arc<dyn Model>,
    }

    #[async_trait]
    impl ChildModels for FixedModels {
        async fn build(
            &self,
            _tools: Arc<ToolRegistry>,
            _system_prompt: String,
        ) -> Result<Arc<dyn Model>, String> {
            Ok(Arc::clone(&self.model))
        }
    }

    struct Recorded(Mutex<Vec<SubagentSnapshot>>);

    #[async_trait]
    impl ToolReporter for Recorded {
        async fn subagent(&self, snapshot: SubagentSnapshot) {
            self.0.lock().expect("snapshots").push(snapshot);
        }
    }

    fn run_with(report: Arc<dyn ToolReporter>) -> ToolRun {
        ToolRun {
            cancel: CancellationToken::new(),
            approval_reason: None,
            report,
        }
    }

    /// What a child of `mode` registers, sorted.
    fn expected_child(mode: SubagentMode) -> Vec<&'static str> {
        let _ = mode;
        vec!["retrieve", "shell"]
    }

    #[tokio::test]
    async fn both_child_modes_get_the_same_read_only_shell_and_no_edit_tools() {
        let harness = harness().await;
        for mode in [SubagentMode::Explore, SubagentMode::General] {
            let mut names = child_tool_names(mode, Arc::clone(&harness.ctx));
            names.sort();
            assert_eq!(names, expected_child(mode), "{mode:?}");
            for forbidden in [
                "edit_file",
                "write_file",
                "delete_file",
                "grant",
                "delegate",
            ] {
                assert!(!names.iter().any(|tool| tool == forbidden), "{forbidden}");
            }
        }
    }

    #[tokio::test]
    async fn no_child_schema_offers_an_escalation_key() {
        let harness = harness().await;
        let registry = ToolRegistry::new();
        let snapshot = SubagentSnapshot {
            mode: SubagentMode::General,
            description: String::new(),
            started_ms: 0,
            steps: Vec::new(),
        };
        register_child_tools(
            &registry,
            SubagentMode::General,
            Arc::clone(&harness.ctx),
            Arc::new(Mutex::new(snapshot)),
            Arc::new(robi_core::tool::NopReporter),
        )
        .unwrap();
        let shell = registry
            .tools()
            .into_iter()
            .find(|tool| tool.name() == "shell")
            .expect("a child has a shell");
        let properties = &shell.parameters()["properties"];
        assert!(properties.get("unsandboxed").is_none());
        assert!(properties.get("write_paths").is_none());
        // `network` is only ever `deny` for a child, so the key is absent.
        assert!(properties.get("network").is_none());
    }

    #[tokio::test]
    async fn the_parent_result_is_the_summary_and_steps_are_reported() {
        let harness = harness().await;
        std::fs::write(harness.root.join("note.txt"), "resume lives here\n").unwrap();
        let model = Arc::new(ScriptModel {
            turns: Mutex::new(vec![
                Message::assistant("note.txt:1 defines resume"),
                Message::assistant_with_tool_calls(
                    "",
                    vec![robi_core::message::ToolCall::new(
                        "shell",
                        json!({"command": "cat note.txt"}),
                    )],
                ),
            ]),
            calls: Arc::new(Mutex::new(0)),
        });
        let tool = Delegate::new(Arc::clone(&harness.ctx), Arc::new(FixedModels { model }));
        let recorded = Arc::new(Recorded(Mutex::new(Vec::new())));
        let result = tool
            .execute(
                json!({
                    "task": "Where is resume defined?",
                    "mode": "explore",
                    "description": "Find resume",
                    "thoroughness": "quick"
                }),
                run_with(recorded.clone()),
            )
            .await
            .unwrap();
        assert_eq!(result["mode"], "explore");
        assert_eq!(result["answer"], "note.txt:1 defines resume");
        assert_eq!(result["tool_calls"], 1);
        assert!(result["denied"].as_array().unwrap().is_empty());
        assert!(
            !result.to_string().contains("resume lives here"),
            "the file body stays out of the parent result"
        );
        let steps = recorded.0.lock().expect("snapshots");
        assert!(steps.iter().any(|snapshot| snapshot
            .steps
            .iter()
            .any(|step| step.name == "shell" && step.target.contains("note.txt"))));
    }

    #[tokio::test]
    async fn a_child_call_that_needs_approval_is_denied_and_the_parent_continues() {
        let harness = harness().await;
        let model = Arc::new(ScriptModel {
            turns: Mutex::new(vec![
                Message::assistant("the command was refused"),
                Message::assistant_with_tool_calls(
                    "",
                    vec![robi_core::message::ToolCall::new(
                        "shell",
                        json!({"command": "cat /etc/hosts", "read_paths": ["/etc/hosts"]}),
                    )],
                ),
            ]),
            calls: Arc::new(Mutex::new(0)),
        });
        let tool = Delegate::new(Arc::clone(&harness.ctx), Arc::new(FixedModels { model }));
        let result = tool
            .execute(
                json!({
                    "task": "Read a path outside the workspace",
                    "mode": "general",
                    "description": "Read outside"
                }),
                ToolRun::new(CancellationToken::new()),
            )
            .await
            .unwrap();
        assert_eq!(result["answer"], "the command was refused");
        let denied = result["denied"].as_array().unwrap();
        assert_eq!(denied.len(), 1);
        assert!(denied[0].as_str().unwrap().contains("cannot ask"));
    }

    #[tokio::test]
    async fn the_session_budget_returns_a_limit_and_the_parent_can_continue() {
        let harness = harness().await;
        let model = Arc::new(ScriptModel {
            turns: Mutex::new(
                (0..GENERAL_CALLS)
                    .map(|_| Message::assistant("done"))
                    .collect(),
            ),
            calls: Arc::new(Mutex::new(0)),
        });
        let calls = Arc::clone(&model.calls);
        let tool = Delegate::new(Arc::clone(&harness.ctx), Arc::new(FixedModels { model }));
        for _ in 0..GENERAL_CALLS {
            let result = tool
                .execute(
                    json!({"task": "Look around", "mode": "general"}),
                    ToolRun::new(CancellationToken::new()),
                )
                .await
                .unwrap();
            assert_eq!(result["answer"], "done");
        }
        let limited = tool
            .execute(
                json!({"task": "One more", "mode": "general"}),
                ToolRun::new(CancellationToken::new()),
            )
            .await
            .unwrap();
        assert_eq!(limited["error"], "delegate_limit");
        assert_eq!(*calls.lock().expect("calls"), GENERAL_CALLS);

        let explore_harness = crate::agent::tools::test_harness::harness().await;
        let explore = Delegate::new(
            Arc::clone(&explore_harness.ctx),
            Arc::new(FixedModels {
                model: Arc::new(ScriptModel {
                    turns: Mutex::new(
                        (0..EXPLORE_CALLS)
                            .map(|_| Message::assistant("found"))
                            .collect(),
                    ),
                    calls: Arc::new(Mutex::new(0)),
                }),
            }),
        );
        for _ in 0..EXPLORE_CALLS {
            explore
                .execute(
                    json!({"task": "Find it", "mode": "explore"}),
                    ToolRun::new(CancellationToken::new()),
                )
                .await
                .unwrap();
        }
        let limited = explore
            .execute(
                json!({"task": "Find more", "mode": "explore"}),
                ToolRun::new(CancellationToken::new()),
            )
            .await
            .unwrap();
        assert_eq!(limited["error"], "explore_limit");
    }

    // ---- review ----

    use crate::agent::review::target::tests::git_in;
    use crate::domain::settings::{
        keys, memory::MemorySettingsStore, store::SettingsStore, Mechanism,
    };

    /// Replays turns in order and keeps the transcript each one was given.
    struct ReviewModel {
        turns: Mutex<std::collections::VecDeque<Message>>,
        seen: Mutex<Vec<Vec<Message>>>,
    }

    impl ReviewModel {
        fn new(turns: Vec<Message>) -> Arc<Self> {
            Arc::new(Self {
                turns: Mutex::new(turns.into()),
                seen: Mutex::new(Vec::new()),
            })
        }

        /// The child's tool results, as the model read them.
        fn results(&self) -> Vec<serde_json::Value> {
            let seen = self.seen.lock().unwrap();
            seen.last()
                .into_iter()
                .flatten()
                .filter(|message| message.role == robi_core::message::Role::Tool)
                .map(|message| {
                    serde_json::from_str(&message.content).unwrap_or(json!(message.content))
                })
                .collect()
        }
    }

    #[async_trait]
    impl Model for ReviewModel {
        async fn generate(
            &self,
            _session: SessionId,
            transcript: &[Message],
            _cancel: CancellationToken,
        ) -> Result<ModelStream, ModelError> {
            self.seen.lock().unwrap().push(transcript.to_vec());
            let message = self
                .turns
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| ModelError::Provider("no scripted turn".into()))?;
            let (tx, rx) = mpsc::channel(1);
            tokio::spawn(async move {
                let _ = tx.send(Delta::Finished(Box::new(message))).await;
            });
            Ok(ModelStream::new(rx))
        }
    }

    fn shell(command: &str) -> Message {
        Message::assistant_with_tool_calls(
            "",
            vec![robi_core::message::ToolCall::new(
                "shell",
                json!({"command": command}),
            )],
        )
    }

    fn submit(file: &str) -> Message {
        Message::assistant_with_tool_calls(
            "",
            vec![robi_core::message::ToolCall::new(
                "submit_review",
                json!({
                    "summary": "One problem.",
                    "findings": [{
                        "severity": "major",
                        "title": "Wrong line",
                        "file": file,
                        "line": 2,
                        "detail": "It says two."
                    }]
                }),
            )],
        )
    }

    /// A repository with one commit and one uncommitted line.
    fn changed_repo(harness: &crate::agent::tools::test_harness::Harness) {
        git_in(&harness.root, &["init", "-q", "-b", "main"]);
        std::fs::write(harness.root.join("a.txt"), "one\n").unwrap();
        git_in(&harness.root, &["add", "."]);
        git_in(&harness.root, &["commit", "-qm", "first"]);
        std::fs::write(harness.root.join("a.txt"), "one\ntwo\n").unwrap();
    }

    fn with_settings(
        ctx: &ToolContext,
        settings: Arc<MemorySettingsStore>,
        root: std::path::PathBuf,
    ) -> Arc<ToolContext> {
        Arc::new(ToolContext {
            session_id: ctx.session_id,
            root,
            workspace_root: ctx.workspace_root.clone(),
            sessions: Arc::clone(&ctx.sessions),
            originals: None,
            settings: Some(settings),
        })
    }

    async fn review_with(ctx: &Arc<ToolContext>, model: &Arc<ReviewModel>) -> serde_json::Value {
        Delegate::new(
            Arc::clone(ctx),
            Arc::new(FixedModels {
                model: Arc::clone(model) as Arc<dyn Model>,
            }),
        )
        .execute(
            json!({"task": "Review it", "mode": "review"}),
            ToolRun::new(CancellationToken::new()),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn a_review_returns_a_checked_report_after_a_refused_one() {
        let harness = harness().await;
        changed_repo(&harness);
        let model = ReviewModel::new(vec![
            shell("git diff HEAD"),
            submit("/etc/hosts"),
            submit("a.txt"),
        ]);
        let recorded = Arc::new(Recorded(Mutex::new(Vec::new())));
        let result = Delegate::new(
            Arc::clone(&harness.ctx),
            Arc::new(FixedModels {
                model: Arc::clone(&model) as Arc<dyn Model>,
            }),
        )
        .execute(
            json!({"task": "Review it", "mode": "review"}),
            run_with(recorded.clone()),
        )
        .await
        .unwrap();
        assert_eq!(result["mode"], "review");
        assert_eq!(result["status"], "complete", "{result}");
        assert_eq!(result["answer"], "One problem.");
        assert_eq!(result["findings"][0]["file"], "a.txt");
        assert_eq!(result["target"]["added"], 1);
        assert_eq!(result["instructions_source"], "none");
        let results = model.results();
        assert!(results[0]["stdout"].as_str().unwrap().contains("+two"));
        assert!(results[1].to_string().contains("relative to the project"));
        let snapshots = recorded.0.lock().unwrap();
        let last = snapshots.last().unwrap();
        assert_eq!(last.mode, SubagentMode::Review);
        // The report tool is not a step: the report is the card.
        assert!(last.steps.iter().all(|step| step.name == "shell"));
    }

    #[tokio::test]
    async fn a_review_uses_the_os_sandbox_whatever_the_session_stored() {
        let harness = harness().await;
        changed_repo(&harness);
        // Unset stays unset.
        let model = ReviewModel::new(vec![shell("git diff HEAD"), submit("a.txt")]);
        assert_eq!(
            review_with(&harness.ctx, &model).await["status"],
            "complete"
        );
        let stored = |ctx: Arc<ToolContext>| async move {
            ctx.sessions
                .get_chat_session(ctx.session_id)
                .await
                .unwrap()
                .sandbox
                .mechanism
        };
        assert_eq!(stored(Arc::clone(&harness.ctx)).await, None);

        // A microVM cannot run here, so a review that works did not use one.
        harness
            .ctx
            .store_session_mechanism(Mechanism::MicroVm)
            .await
            .unwrap();
        let model = ReviewModel::new(vec![shell("git diff HEAD"), submit("a.txt")]);
        assert_eq!(
            review_with(&harness.ctx, &model).await["status"],
            "complete"
        );
        assert!(model.results()[0]["stdout"]
            .as_str()
            .unwrap()
            .contains("+two"));
        assert_eq!(
            stored(Arc::clone(&harness.ctx)).await,
            Some(Mechanism::MicroVm)
        );
    }

    #[tokio::test]
    async fn a_reviewer_reads_the_project_only_and_writes_nothing() {
        let harness = harness().await;
        changed_repo(&harness);
        std::fs::write(harness.root.join("denied.txt"), "keep out\n").unwrap();
        let outside = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("robi-outside-{}", uuid::Uuid::now_v7().simple()));
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("note.txt"), "outside text\n").unwrap();
        let settings = Arc::new(MemorySettingsStore::new());
        settings
            .set(keys::PATH_ALLOW_READ, outside.display().to_string(), false)
            .await
            .unwrap();
        settings
            .set(
                keys::PATH_DENY,
                harness.ctx.root.join("denied.txt").display().to_string(),
                false,
            )
            .await
            .unwrap();
        let ctx = with_settings(&harness.ctx, settings, harness.ctx.root.clone());

        let read_outside = format!("cat '{}'", outside.join("note.txt").display());
        // The ordinary read-only shell does read it, so the setting is in force.
        let ordinary = super::super::shell::Shell::new(
            Arc::clone(&ctx),
            super::super::shell::ShellAccess::ReadOnly,
        )
        .execute(
            json!({"command": read_outside}),
            ToolRun::new(CancellationToken::new()),
        )
        .await
        .unwrap();
        assert_eq!(ordinary["stdout"], "outside text\n", "{ordinary}");

        let model = ReviewModel::new(vec![
            shell(&read_outside),
            shell("cat denied.txt"),
            shell("echo x > planted.txt"),
            shell("echo x > .git/planted"),
            submit("a.txt"),
        ]);
        assert_eq!(review_with(&ctx, &model).await["status"], "complete");
        for result in model.results() {
            assert_ne!(result["exit_code"], 0, "{result}");
            assert_eq!(result["stdout"], "", "{result}");
        }
        assert!(!harness.root.join("planted.txt").exists());
        assert!(!harness.root.join(".git/planted").exists());

        let schema = review_shell(ctx).parameters();
        let keys: Vec<&String> = schema["properties"].as_object().unwrap().keys().collect();
        assert_eq!(keys, ["command", "cwd"]);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[tokio::test]
    async fn a_large_diff_is_cut_with_a_notice_and_never_folded() {
        let harness = harness().await;
        changed_repo(&harness);
        // Repeated lines are what the compressor would fold.
        std::fs::write(
            harness.root.join("a.txt"),
            "the same line again\n".repeat(1000),
        )
        .unwrap();
        let model = ReviewModel::new(vec![shell("git diff HEAD"), submit("a.txt")]);
        review_with(&harness.ctx, &model).await;
        let whole = model.results()[0]["stdout"].as_str().unwrap().to_owned();
        assert_eq!(whole.matches("+the same line again").count(), 1000);

        std::fs::write(
            harness.root.join("a.txt"),
            "the same line again\n".repeat(6000),
        )
        .unwrap();
        let model = ReviewModel::new(vec![shell("git diff HEAD"), submit("a.txt")]);
        review_with(&harness.ctx, &model).await;
        assert_eq!(model.results()[0]["truncated_by"], "core");
    }

    #[tokio::test]
    async fn a_review_without_a_report_is_incomplete() {
        let harness = harness().await;
        changed_repo(&harness);
        // Prose, then prose again after the reminder.
        let model = ReviewModel::new(vec![
            Message::assistant("Looks fine."),
            Message::assistant("Still fine."),
        ]);
        let result = review_with(&harness.ctx, &model).await;
        assert_eq!(result["status"], "incomplete");
        assert_eq!(result["answer"], "Still fine.");
        assert_eq!(result["findings"], json!([]));

        // Out of turns.
        let settings = Arc::new(MemorySettingsStore::new());
        settings
            .set(keys::SUBAGENT_MAX_ITERATIONS, "1".into(), false)
            .await
            .unwrap();
        let ctx = with_settings(&harness.ctx, settings, harness.ctx.root.clone());
        let model = ReviewModel::new(vec![shell("ls"), shell("ls")]);
        assert_eq!(review_with(&ctx, &model).await["status"], "incomplete");

        // The reminder is enough for a model that only forgot.
        let model = ReviewModel::new(vec![Message::assistant("Fine."), submit("a.txt")]);
        assert_eq!(
            review_with(&harness.ctx, &model).await["status"],
            "complete"
        );
    }

    #[tokio::test]
    async fn a_review_that_runs_out_of_time_keeps_what_the_child_said() {
        struct Slow(Mutex<bool>);
        #[async_trait]
        impl Model for Slow {
            async fn generate(
                &self,
                _session: SessionId,
                _transcript: &[Message],
                _cancel: CancellationToken,
            ) -> Result<ModelStream, ModelError> {
                let first = !std::mem::replace(&mut *self.0.lock().unwrap(), true);
                if !first {
                    std::future::pending::<()>().await;
                }
                let mut message = shell("ls");
                message.content = "Reading a.txt first.".into();
                let (tx, rx) = mpsc::channel(1);
                tokio::spawn(async move {
                    let _ = tx.send(Delta::Finished(Box::new(message))).await;
                });
                Ok(ModelStream::new(rx))
            }
        }
        let run = run_review(
            "Review it".into(),
            Arc::new(Slow(Mutex::new(false))),
            Arc::new(ToolRegistry::new()),
            CancellationToken::new(),
            Arc::new(Submission::default()),
            ChildLimits {
                iterations: 5,
                timeout: std::time::Duration::from_millis(300),
            },
        )
        .await
        .unwrap();
        assert!(run.report.is_none());
        assert_eq!(run.last_text, "Reading a.txt first.");
    }

    #[tokio::test]
    async fn nothing_to_review_costs_no_call_and_the_limit_is_reported() {
        let harness = harness().await;
        let model = ReviewModel::new((0..REVIEW_CALLS).map(|_| submit("a.txt")).collect());
        let tool = Delegate::new(
            Arc::clone(&harness.ctx),
            Arc::new(FixedModels {
                model: model as Arc<dyn Model>,
            }),
        );
        let call = || async {
            tool.execute(
                json!({"task": "Review it", "mode": "review"}),
                ToolRun::new(CancellationToken::new()),
            )
            .await
            .unwrap()
        };
        assert_eq!(call().await["error"], "not_a_repository");
        changed_repo(&harness);
        std::fs::write(harness.root.join("a.txt"), "one\n").unwrap();
        assert_eq!(call().await["error"], "nothing_to_review");
        std::fs::write(harness.root.join("a.txt"), "two\n").unwrap();
        for _ in 0..REVIEW_CALLS {
            assert_eq!(call().await["status"], "complete");
        }
        assert_eq!(call().await["error"], "review_limit");
    }

    #[tokio::test]
    async fn a_review_works_in_a_linked_worktree() {
        let harness = harness().await;
        changed_repo(&harness);
        git_in(
            &harness.root,
            &["worktree", "add", "-q", ".robi/worktrees/t1", "-b", "t1"],
        );
        let tree = harness.ctx.root.join(".robi/worktrees/t1");
        std::fs::write(tree.join("a.txt"), "one\nfrom the tree\n").unwrap();
        let ctx = with_settings(&harness.ctx, Arc::new(MemorySettingsStore::new()), tree);
        let model = ReviewModel::new(vec![shell("git diff HEAD"), submit("a.txt")]);
        assert_eq!(review_with(&ctx, &model).await["status"], "complete");
        assert!(model.results()[0]["stdout"]
            .as_str()
            .unwrap()
            .contains("+from the tree"));
    }
}
