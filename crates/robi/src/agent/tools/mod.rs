//! Workspace tools.
//!
//! Each tool closes over one chat session. It reloads that session's path
//! rules at the start of every call.

mod args;
mod context;
mod delegate;
mod grant;
mod live_output;
pub(crate) mod memory_store;
mod retrieve;
pub(crate) mod shell;
mod skill;
mod subagent;
mod web_fetch;
mod web_search;

#[cfg(test)]
mod test_harness;

use std::sync::Arc;

use async_trait::async_trait;
use robi_core::error::{RegistryError, ToolError};
use robi_core::tool::{Concurrency, Tool, ToolRegistry, ToolRun};
use serde_json::Value;

use crate::agent::web::{HttpFetcher, SearchEngine};
use crate::domain::chat_session::model::AgentMode;

pub use context::ToolContext;
pub use delegate::{ChildModels, Delegate, SessionChildModels, UnavailableChildModels};
pub use shell::ShellAccess;

/// Register `grant`. The shell is the read and edit interface.
pub fn register_read_tools(
    registry: &ToolRegistry,
    ctx: Arc<ToolContext>,
) -> Result<(), RegistryError> {
    register(registry, Arc::new(grant::Grant::new(ctx)))
}

/// Register `shell` and `retrieve`.
///
/// `access` is the mode's policy, not the sandbox's: a read-only shell runs
/// inside a profile that cannot write the workspace, whatever the arguments say.
/// `isolated` is a container or microVM session, whose shell has no path
/// grants.
pub fn register_shell_tool(
    registry: &ToolRegistry,
    ctx: Arc<ToolContext>,
    access: shell::ShellAccess,
    isolated: bool,
) -> Result<(), RegistryError> {
    register(
        registry,
        Arc::new(shell::Shell::new(Arc::clone(&ctx), access).isolated(isolated)),
    )?;
    register(registry, Arc::new(retrieve::Retrieve::new(ctx)))?;
    Ok(())
}

/// Register `web_search` and `web_fetch`.
pub fn register_web_tools(
    registry: &ToolRegistry,
    ctx: Arc<ToolContext>,
    search: Arc<dyn SearchEngine>,
    search_approval: bool,
    fetch_approval: bool,
) -> Result<(), RegistryError> {
    register(
        registry,
        Arc::new(web_search::WebSearch::new(search, search_approval)),
    )?;
    register(
        registry,
        Arc::new(web_fetch::WebFetch::new(
            ctx,
            Arc::new(HttpFetcher),
            fetch_approval,
        )),
    )?;
    Ok(())
}

/// Register the tools one mode is allowed to call.
///
/// Ask and Plan get a read-only shell: the mode policy lives in the tool
/// instance, not in which tools were registered. See `ShellAccess`.
///
/// An `isolated` session (a container or a microVM) gets no `grant`: those
/// sandboxes mount nothing from the host outside the session's tree.
#[allow(clippy::too_many_arguments)]
pub fn register_tools_for_mode(
    registry: &ToolRegistry,
    ctx: Arc<ToolContext>,
    mode: AgentMode,
    models: Arc<dyn ChildModels>,
    search: Arc<dyn SearchEngine>,
    search_approval: bool,
    fetch_approval: bool,
    isolated: bool,
) -> Result<(), RegistryError> {
    if !isolated {
        register_read_tools(registry, Arc::clone(&ctx))?;
    }
    register(registry, Arc::new(skill::Skill::new(Arc::clone(&ctx))))?;
    register_web_tools(
        registry,
        Arc::clone(&ctx),
        search,
        search_approval,
        fetch_approval,
    )?;
    let access = match mode {
        AgentMode::Ask => ShellAccess::ReadOnly,
        AgentMode::Plan => ShellAccess::PlanReadOnly,
        AgentMode::Agent => ShellAccess::ReadWrite,
    };
    register_shell_tool(registry, Arc::clone(&ctx), access, isolated)?;
    match mode {
        AgentMode::Ask => {}
        AgentMode::Plan => {}
        AgentMode::Agent => {
            register(registry, Arc::new(Delegate::new(ctx, models)))?;
        }
    }
    Ok(())
}

fn register(registry: &ToolRegistry, tool: Arc<dyn Tool>) -> Result<(), RegistryError> {
    registry.register(Arc::new(LoggingTool { inner: tool }))
}

/// Logs the start and the result of one call. Arguments stay out of the log.
struct LoggingTool {
    inner: Arc<dyn Tool>,
}

#[async_trait]
impl Tool for LoggingTool {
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

    async fn requires_approval(&self, args: &Value) -> robi_core::tool::ApprovalDecision {
        self.inner.requires_approval(args).await
    }

    async fn approval_reason(&self, args: &Value) -> Option<String> {
        self.inner.approval_reason(args).await
    }

    async fn execute(&self, args: Value, run: ToolRun) -> Result<Value, ToolError> {
        let tool = self.inner.name();
        tracing::info!(tool, "tool started");
        let result = self.inner.execute(args, run).await;
        log_tool_result(tool, &result);
        result
    }
}

fn log_tool_result(tool: &str, result: &Result<Value, ToolError>) {
    match result {
        Ok(_) => tracing::info!(tool, "tool finished"),
        Err(ToolError::Cancelled) => tracing::info!(tool, "tool cancelled"),
        Err(ToolError::Panicked) => tracing::error!(tool, "tool panicked"),
        Err(err) => tracing::warn!(tool, %err, "tool failed"),
    }
}

#[cfg(test)]
mod registry_tests {
    use async_trait::async_trait;

    use super::*;
    use crate::agent::web::{SearchError, SearchHit};

    struct IdleSearch;

    #[async_trait]
    impl SearchEngine for IdleSearch {
        async fn search(&self, _query: &str) -> Result<Vec<SearchHit>, SearchError> {
            Err(SearchError("search is not configured".into()))
        }
    }

    /// The names each mode registers, sorted.
    fn expected(mode: AgentMode) -> Vec<&'static str> {
        let mut names = vec![
            "grant",
            "shell",
            "skill",
            "web_fetch",
            "web_search",
            "retrieve",
        ];
        match mode {
            AgentMode::Ask => {}
            AgentMode::Plan => {}
            AgentMode::Agent => {
                names.push("delegate");
            }
        }
        names.sort_unstable();
        names.dedup();
        names
    }

    #[tokio::test]
    async fn each_mode_registers_its_own_tools() {
        let harness = test_harness::harness().await;
        for mode in [AgentMode::Ask, AgentMode::Plan, AgentMode::Agent] {
            let mut got = names(mode, &harness).await;
            got.sort_unstable();
            assert_eq!(got, expected(mode), "{mode:?}");
        }
    }

    /// S9: the plan is a workspace file the shell writes, so no mode offers a
    /// plan or todo tool.
    #[tokio::test]
    async fn no_mode_offers_a_plan_tool() {
        let harness = test_harness::harness().await;
        for mode in [AgentMode::Ask, AgentMode::Plan, AgentMode::Agent] {
            let registered = names(mode, &harness).await;
            for forbidden in ["write_plan", "todos"] {
                assert!(
                    !registered.iter().any(|tool| tool == forbidden),
                    "{forbidden} in {mode:?}"
                );
            }
        }
    }

    async fn names(mode: AgentMode, harness: &test_harness::Harness) -> Vec<String> {
        let registry = ToolRegistry::new();
        register_tools_for_mode(
            &registry,
            std::sync::Arc::clone(&harness.ctx),
            mode,
            std::sync::Arc::new(UnavailableChildModels),
            std::sync::Arc::new(IdleSearch),
            true,
            true,
            false,
        )
        .unwrap();
        registry
            .tools()
            .into_iter()
            .map(|tool| tool.name().to_owned())
            .collect()
    }

    #[tokio::test]
    async fn no_mode_offers_an_escalation_key_it_cannot_honour() {
        let harness = test_harness::harness().await;
        for mode in [AgentMode::Ask, AgentMode::Plan] {
            let registry = ToolRegistry::new();
            register_tools_for_mode(
                &registry,
                std::sync::Arc::clone(&harness.ctx),
                mode,
                std::sync::Arc::new(UnavailableChildModels),
                std::sync::Arc::new(IdleSearch),
                true,
                true,
                false,
            )
            .unwrap();
            let shell = registry
                .tools()
                .into_iter()
                .find(|tool| tool.name() == "shell")
                .expect("every mode has a shell");
            let properties = &shell.parameters()["properties"];
            assert!(properties.get("write_paths").is_none(), "{mode:?}");
            assert!(properties.get("unsandboxed").is_none(), "{mode:?}");
        }
    }

    /// A container or microVM session mounts nothing from the host outside its
    /// tree, so it is offered no way to ask for a path there.
    #[tokio::test]
    async fn an_isolated_session_has_no_grant_and_no_path_keys() {
        let harness = test_harness::harness().await;
        for mode in [AgentMode::Ask, AgentMode::Plan, AgentMode::Agent] {
            let registry = ToolRegistry::new();
            register_tools_for_mode(
                &registry,
                std::sync::Arc::clone(&harness.ctx),
                mode,
                std::sync::Arc::new(UnavailableChildModels),
                std::sync::Arc::new(IdleSearch),
                true,
                true,
                true,
            )
            .unwrap();
            let tools = registry.tools();
            assert!(!tools.iter().any(|tool| tool.name() == "grant"), "{mode:?}");
            let shell = tools
                .into_iter()
                .find(|tool| tool.name() == "shell")
                .expect("every mode has a shell");
            let properties = &shell.parameters()["properties"];
            assert!(properties.get("read_paths").is_none(), "{mode:?}");
            assert!(properties.get("write_paths").is_none(), "{mode:?}");
            assert!(properties.get("command").is_some(), "{mode:?}");
        }
    }
}
