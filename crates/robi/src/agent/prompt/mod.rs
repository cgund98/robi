//! System prompt sources.
//!
//! [`PromptAssembler`] concatenates sources from general to specific. The
//! built-in block is code. A user setting, `~/.robi/system.md`,
//! `~/.robi/AGENTS.md`, and the project `AGENTS.md` chain are each a source.
//! A missing file contributes nothing.

mod builtin;
mod editing;
mod files;
mod mode;

use std::path::PathBuf;
use std::sync::Arc;

use robi_core::prompt::{join, PromptBlock, PromptSection};
use robi_core::tool::ToolRegistry;

use crate::domain::chat_session::model::AgentMode;

pub use builtin::Builtin;
use editing::ShellEditing;
pub use files::{InstructionFile, ProjectAgents, WorkingDirectory};
use mode::ModePrefix;

/// Default cap for one instruction file. The tail is kept.
pub const DEFAULT_MAX_BYTES: usize = 32 * 1024;

/// One contributor to the system prompt.
///
/// `load` returns `None` when the source has nothing to say. A missing file
/// is that case. A source does not fail the turn because a file could not
/// be read.
pub trait PromptSource {
    /// What this part of the prompt is called. A later version of the same part
    /// replaces the earlier one, so the name must not change within a session.
    fn name(&self) -> &'static str;

    fn load(&self) -> Option<PromptBlock>;
}

/// Ordered sources. Later blocks are more specific.
pub struct PromptAssembler {
    sources: Vec<Box<dyn PromptSource + Send + Sync>>,
}

impl PromptAssembler {
    pub fn new() -> Self {
        Self {
            sources: Vec::new(),
        }
    }

    pub fn source(mut self, source: impl PromptSource + Send + Sync + 'static) -> Self {
        self.sources.push(Box::new(source));
        self
    }

    /// The sections that have text, in order. Two sources with one name, such as
    /// the user setting and `system.md`, make one section.
    pub fn sections(&self) -> Vec<PromptSection> {
        let mut sections: Vec<PromptSection> = Vec::new();
        for source in &self.sources {
            let Some(text) = source.load().and_then(|block| block.render()) else {
                continue;
            };
            match sections
                .iter_mut()
                .find(|section| section.name == source.name())
            {
                Some(section) => {
                    section.text.push_str("\n\n");
                    section.text.push_str(&text);
                }
                None => sections.push(PromptSection {
                    name: source.name().to_owned(),
                    text,
                }),
            }
        }
        sections
    }

    pub fn render(&self) -> String {
        join(&self.sections())
    }
}

impl Default for PromptAssembler {
    fn default() -> Self {
        Self::new()
    }
}

/// Text supplied by configuration, not by a file.
pub struct UserPrompt {
    pub text: String,
    pub max_bytes: usize,
}

impl PromptSource for UserPrompt {
    fn name(&self) -> &'static str {
        "user_prompt"
    }

    fn load(&self) -> Option<PromptBlock> {
        let text = self.text.trim();
        if text.is_empty() {
            return None;
        }
        Some(PromptBlock {
            tag: Some("user_prompt"),
            body: robi_core::prompt::keep_tail(text, self.max_bytes),
        })
    }
}

/// What one session actor needs to build its default prompt.
pub struct SessionPrompt<'a> {
    pub tools: &'a ToolRegistry,
    pub user_prompt: Option<String>,
    /// `~/.robi`. Global `system.md` and `AGENTS.md` are read from here.
    pub config_dir: Option<PathBuf>,
    pub workspace: Option<PathBuf>,
    pub mode: AgentMode,
    pub max_bytes: usize,
    /// `sandbox_mechanism = "container"`. The container mounts the workspace at
    /// `/workspace`, so the prompt names that path instead of the host one.
    pub container_sandbox: bool,
    /// The worktree session's git block: branch, base, commit style, the open
    /// pull request, and the rule that robi does git. `None` outside a tree.
    pub git: Option<String>,
}

/// Built-in prompt, then the user setting, then global files, then the
/// project chain, then the working directory.
pub fn session_sections(input: SessionPrompt<'_>) -> Vec<PromptSection> {
    let max_bytes = if input.max_bytes == 0 {
        DEFAULT_MAX_BYTES
    } else {
        input.max_bytes
    };
    let mut assembler = PromptAssembler::new().source(Builtin {
        tools: Arc::new(registry_snapshot(input.tools)),
        ripgrep: builtin::ripgrep_available(),
        container_sandbox: input.container_sandbox,
    });
    if let Some(text) = input.user_prompt {
        assembler = assembler.source(UserPrompt { text, max_bytes });
    }
    let config_dir = input.config_dir.clone();
    if let Some(dir) = config_dir.clone() {
        assembler = assembler
            .source(InstructionFile {
                path: dir.join("system.md"),
                tag: "user_prompt",
                max_bytes,
            })
            .source(InstructionFile {
                path: dir.join("AGENTS.md"),
                tag: "user_agents",
                max_bytes,
            });
    }
    if let Some(workspace) = input.workspace.clone() {
        assembler = assembler.source(ProjectAgents {
            workspace: workspace.clone(),
            fallback_files: Vec::new(),
            max_bytes,
        });
        // In the container the host path does not exist, and naming it invites a
        // `cd` that fails. `/workspace` is stated once, in the built-in rules.
        if !input.container_sandbox {
            assembler = assembler.source(WorkingDirectory { path: workspace });
        }
    }
    let skill_home = config_dir.and_then(|dir| dir.parent().map(|parent| parent.to_path_buf()));
    let skills = crate::agent::skills::scan(skill_home.as_deref(), input.workspace.as_deref());
    if let Some(body) = crate::agent::skills::catalog_block(&skills) {
        assembler = assembler.source(SkillCatalog { body });
    }
    if let Some(body) = input.git {
        assembler = assembler.source(GitBlock { body });
    }
    assembler = assembler.source(ShellEditing);
    assembler = assembler.source(ModePrefix { mode: input.mode });
    assembler.sections()
}

/// The worktree session's git facts and rule, wrapped as `<git>`.
struct GitBlock {
    body: String,
}

impl PromptSource for GitBlock {
    fn name(&self) -> &'static str {
        "git"
    }

    fn load(&self) -> Option<PromptBlock> {
        Some(PromptBlock {
            tag: Some("git"),
            body: format!("<git>\n{}\n</git>", self.body.trim()),
        })
    }
}

/// The skill catalog, already wrapped.
struct SkillCatalog {
    body: String,
}

impl PromptSource for SkillCatalog {
    fn name(&self) -> &'static str {
        "skills"
    }

    fn load(&self) -> Option<PromptBlock> {
        Some(PromptBlock {
            tag: None,
            body: self.body.clone(),
        })
    }
}

/// Names and descriptions, so a source can render without holding the registry lock.
fn registry_snapshot(tools: &ToolRegistry) -> Vec<(String, String)> {
    tools
        .tools()
        .into_iter()
        .map(|tool| (tool.name().to_owned(), tool.description().to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use async_trait::async_trait;
    use robi_core::error::ToolError;
    use robi_core::tool::{ApprovalDecision, Tool, ToolRegistry, ToolRun};
    use serde_json::{json, Value};

    use super::*;

    fn assemble_session(input: SessionPrompt<'_>) -> String {
        join(&session_sections(input))
    }

    struct NamedTool {
        name: &'static str,
        description: &'static str,
    }

    #[async_trait]
    impl Tool for NamedTool {
        fn name(&self) -> &str {
            self.name
        }

        fn description(&self) -> &str {
            self.description
        }

        fn parameters(&self) -> Value {
            json!({"type": "object"})
        }

        async fn requires_approval(&self, _args: &Value) -> ApprovalDecision {
            ApprovalDecision::AllowImmediately
        }

        async fn execute(&self, _args: Value, _run: ToolRun) -> Result<Value, ToolError> {
            Ok(json!({}))
        }
    }

    fn temp_dir(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "robi-prompt-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn the_default_chain_orders_sources_from_general_to_local() {
        let home = temp_dir("home");
        let repo = temp_dir("repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(repo.join("pkg")).unwrap();
        fs::write(home.join("system.md"), "user preamble").unwrap();
        fs::write(home.join("AGENTS.md"), "global rules").unwrap();
        fs::write(repo.join("AGENTS.md"), "root rules").unwrap();
        fs::write(repo.join("pkg/AGENTS.md"), "package rules").unwrap();

        let tools = ToolRegistry::new();
        tools
            .register(std::sync::Arc::new(NamedTool {
                name: "read_file",
                description: "Read one file.",
            }))
            .unwrap();

        let prompt = assemble_session(SessionPrompt {
            tools: &tools,
            user_prompt: Some("from settings".into()),
            config_dir: Some(home.clone()),
            workspace: Some(repo.join("pkg")),
            mode: AgentMode::Ask,
            max_bytes: DEFAULT_MAX_BYTES,
            container_sandbox: false,
            git: None,
        });

        let settings = prompt.find("from settings").unwrap();
        let preamble = prompt.find("user preamble").unwrap();
        let global = prompt.find("global rules").unwrap();
        let root = prompt.find("root rules").unwrap();
        let package = prompt.find("package rules").unwrap();
        let cwd = prompt.find("<cwd>").unwrap();
        let mode = prompt.find("<mode>").unwrap();
        assert!(prompt.find("- read_file: Read one file.").unwrap() < settings);
        assert!(settings < preamble);
        assert!(preamble < global);
        assert!(global < root);
        assert!(root < package);
        assert!(package < cwd);
        assert!(cwd < mode);
        assert!(prompt.contains("Ask mode"));
        assert!(prompt.contains("<user_agents>"));
        assert!(prompt.contains("<project_agents>"));

        let _ = fs::remove_dir_all(home);
        let _ = fs::remove_dir_all(repo);
    }

    #[test]
    fn an_override_file_replaces_agents_md_in_that_directory() {
        let repo = temp_dir("override");
        fs::write(repo.join("AGENTS.md"), "ignored").unwrap();
        fs::write(repo.join("AGENTS.override.md"), "used").unwrap();

        let prompt = assemble_session(SessionPrompt {
            tools: &ToolRegistry::new(),
            user_prompt: None,
            config_dir: None,
            workspace: Some(repo.clone()),
            mode: AgentMode::Agent,
            max_bytes: DEFAULT_MAX_BYTES,
            container_sandbox: false,
            git: None,
        });
        assert!(prompt.contains("used"));
        assert!(!prompt.contains("ignored"));
        let _ = fs::remove_dir_all(repo);
    }

    #[test]
    fn the_mode_block_lists_only_the_tools_that_mode_registered() {
        let ask = prompt_for(AgentMode::Ask, &[("read_file", "Read one file.")]);
        assert!(ask.contains("<mode>"));
        assert!(ask.contains("Ask mode"));
        assert!(ask.contains("- read_file: Read one file."));
        assert!(!ask.contains("- edit_file:"));
        assert!(ask.contains("the shell you hold cannot write"));
        assert!(!ask.contains("mode explore"));

        let plan = prompt_for(
            AgentMode::Plan,
            &[("read_file", "Read one file."), ("shell", "Run a command.")],
        );
        assert!(plan.contains("Plan mode"));
        assert!(plan.contains("- shell: Run a command."));
        assert!(!plan.contains("- edit_file:"));
        // S9: the plan is a workspace file the shell writes, not a tool.
        assert!(!plan.contains("- write_plan:"));
        assert!(plan.contains(".robi/plans/<name>"));
        assert!(plan.contains("PLAN.md"));
        assert!(plan.contains("TODO.md"));
        assert!(plan.contains(".robi/plans/.gitignore"));
        assert!(plan.contains("`- [ ]` for open and `- [x]` for done"));
        assert!(plan.contains("List `.robi/plans` first"));
        assert!(plan.contains("`.robi/plans/<name>/PLAN.md`"));
        assert!(plan.contains("`.robi/plans/<name>/TODO.md`"));
        assert!(!plan.contains("the directory name"));

        let agent = prompt_for(
            AgentMode::Agent,
            &[
                ("delegate", "Hand a task to a subagent."),
                ("edit_file", "Edit a file."),
            ],
        );
        assert!(agent.contains("Agent mode"));
        assert!(agent.contains("delegate with mode explore"));
        assert!(agent.contains("call delegate with mode explore instead of reading"));
        assert!(agent.contains("- edit_file: Edit a file."));
        let mode = agent.find("<mode>").unwrap();
        assert!(agent.find("- edit_file:").unwrap() < mode);
        assert!(!agent.contains("- write_plan:"));
        assert!(!agent.contains("- todos:"));
        assert!(agent.contains("Plans live in `.robi/plans/`"));
        assert!(agent.contains("Tick a step the moment it is done"));
        // S4: verification is the shell, not a language server.
        assert!(agent.contains("Verify with the shell"));
        assert!(!agent.contains("call diagnostics"));
    }

    #[test]
    fn no_mode_prompt_carries_a_stored_plan_checklist() {
        // S9 removed the `<todos>` block: the checklist is a file the shell
        // reads, so no prompt source injects it.
        for mode in [AgentMode::Ask, AgentMode::Plan, AgentMode::Agent] {
            let prompt = prompt_for(mode, &[]);
            assert!(!prompt.contains("<todos"), "{mode:?}");
            assert!(!prompt.contains("<plan"), "{mode:?}");
        }
    }

    #[test]
    fn the_container_prompt_drops_the_host_working_directory() {
        let repo = temp_dir("container");
        let prompt = assemble_session(SessionPrompt {
            tools: &ToolRegistry::new(),
            user_prompt: None,
            config_dir: None,
            workspace: Some(repo.clone()),
            mode: AgentMode::Agent,
            max_bytes: DEFAULT_MAX_BYTES,
            container_sandbox: true,
            git: None,
        });
        // The host path is not mounted at that path inside the container, so
        // naming it invites a `cd` that fails.
        assert!(!prompt.contains("<cwd>"));
        assert!(prompt.contains("Every shell command starts in /workspace"));
        let _ = fs::remove_dir_all(repo);
    }

    #[test]
    fn the_os_prompt_keeps_the_host_working_directory() {
        let repo = temp_dir("os-mechanism");
        let prompt = assemble_session(SessionPrompt {
            tools: &ToolRegistry::new(),
            user_prompt: None,
            config_dir: None,
            workspace: Some(repo.clone()),
            mode: AgentMode::Agent,
            max_bytes: DEFAULT_MAX_BYTES,
            container_sandbox: false,
            git: None,
        });
        assert!(prompt.contains("<cwd>"));
        assert!(!prompt.contains("/workspace"));
        let _ = fs::remove_dir_all(repo);
    }

    #[test]
    fn the_assembled_prompt_matches_the_detected_search_backend() {
        // Either answer is correct; the two must not disagree, because the
        // built-in block is the only place the rule comes from.
        let prompt = prompt_for(AgentMode::Agent, &[]);
        assert_eq!(
            prompt.contains("Prefer `rg` to `grep`"),
            builtin::ripgrep_available()
        );
    }

    #[test]
    fn a_worktree_session_gets_the_git_block_before_the_shell_hints() {
        let registry = ToolRegistry::new();
        let prompt = assemble_session(SessionPrompt {
            tools: &registry,
            user_prompt: None,
            config_dir: None,
            workspace: None,
            mode: AgentMode::Agent,
            max_bytes: DEFAULT_MAX_BYTES,
            container_sandbox: false,
            git: Some("Branch: ENG-1\n\nRobi manages git for this session.".into()),
        });
        let git = prompt.find("<git>\nBranch: ENG-1").expect("git block");
        assert!(prompt[git..].contains("Robi manages git for this session.\n</git>"));
        assert!(git < prompt.find("<shell_editing>").unwrap());
        assert!(!prompt_for(AgentMode::Agent, &[]).contains("<git>"));
    }

    fn prompt_for(mode: AgentMode, tools: &[(&'static str, &'static str)]) -> String {
        let registry = ToolRegistry::new();
        for (name, description) in tools {
            registry
                .register(std::sync::Arc::new(NamedTool { name, description }))
                .unwrap();
        }
        assemble_session(SessionPrompt {
            tools: &registry,
            user_prompt: None,
            config_dir: None,
            workspace: None,
            mode,
            max_bytes: DEFAULT_MAX_BYTES,
            container_sandbox: false,
            git: None,
        })
    }
}
