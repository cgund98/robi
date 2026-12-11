use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use robi_core::ids::{SessionId, WorkspaceId};
use sqlx::{sqlite::SqliteRow, Row, SqlitePool};
use tracing::error;
use uuid::Uuid;

use crate::domain::{
    chat_session::{
        model::{
            apply_session_update, AgentMode, BranchSource, ChatSession, CreateChatSessionCommand,
            McpAllow, MergeRequest, ModelConfig, PathRules, SandboxSource, SessionSandbox,
            SetupPhase, TurnDisplay, UpdateChatSessionCommand, Worktree, WorktreeState,
        },
        repo::ChatSessionRepository,
    },
    error::ServiceError,
    settings::Mechanism,
};

const SESSION_COLUMNS: &str = "id, workspace_id, title, path_allow_read, path_allow_write, path_deny_read, path_deny_write, allow_hosts, mcp_allows, mode, model_config, turn_display, created_at, updated_at, last_used_at, worktree_path, worktree_branch, worktree_base, worktree_base_ref, worktree_state, worktree_setup_phase, worktree_message, worktree_phase_started_at, worktree_merge, worktree_branch_source, sandbox_mechanism, sandbox_mechanism_source, deleting_at";

fn log_unknown(context: &'static str, err: impl std::fmt::Debug + 'static) -> ServiceError {
    if let Some(sql) = (&err as &dyn std::any::Any).downcast_ref::<sqlx::Error>() {
        crate::adapters::sqlite::log_connection_timeout(context, sql);
    }
    error!(?err, %context, "sqlite chat session repository error");
    ServiceError::Unknown
}

fn is_foreign_key(err: &sqlx::Error) -> bool {
    let sqlx::Error::Database(db) = err else {
        return false;
    };
    db.code().as_deref() == Some("787") || db.message().contains("FOREIGN KEY")
}

fn chat_session_from_row(
    context: &'static str,
    row: SqliteRow,
) -> Result<ChatSession, ServiceError> {
    let id: String = row.try_get("id").map_err(|err| log_unknown(context, err))?;
    let workspace_id: String = row
        .try_get("workspace_id")
        .map_err(|err| log_unknown(context, err))?;
    let title: Option<String> = row
        .try_get("title")
        .map_err(|err| log_unknown(context, err))?;
    let path_rules = PathRules {
        allow_read: decode_patterns(context, &row_text(context, &row, "path_allow_read")?)?,
        allow_write: decode_patterns(context, &row_text(context, &row, "path_allow_write")?)?,
        deny_read: decode_patterns(context, &row_text(context, &row, "path_deny_read")?)?,
        deny_write: decode_patterns(context, &row_text(context, &row, "path_deny_write")?)?,
    };
    let allow_hosts = decode_patterns(context, &row_text(context, &row, "allow_hosts")?)?;
    let mcp_allows = decode_allows(context, &row_text(context, &row, "mcp_allows")?)?;
    let mode = AgentMode::parse(&row_text(context, &row, "mode")?)
        .map_err(|err| log_unknown(context, err))?;
    let model_config = decode_model_config(context, &row_text(context, &row, "model_config")?)?;
    let turn_display = TurnDisplay::parse(&row_text(context, &row, "turn_display")?)
        .map_err(|err| log_unknown(context, err))?;
    let worktree = decode_worktree(context, &row)?;
    let sandbox = decode_sandbox(context, &row)?;
    let deleting_at: Option<String> = row
        .try_get("deleting_at")
        .map_err(|err| log_unknown(context, err))?;
    let deleting_at = deleting_at
        .map(|at| parse_timestamp(context, &at))
        .transpose()?;
    let created_at: String = row
        .try_get("created_at")
        .map_err(|err| log_unknown(context, err))?;
    let updated_at: String = row
        .try_get("updated_at")
        .map_err(|err| log_unknown(context, err))?;
    let last_used_at: String = row
        .try_get("last_used_at")
        .map_err(|err| log_unknown(context, err))?;

    Ok(ChatSession {
        id: SessionId::from_uuid(parse_uuid(context, &id)?),
        workspace_id: WorkspaceId::from_uuid(parse_uuid(context, &workspace_id)?),
        title,
        path_rules,
        allow_hosts,
        mcp_allows,
        mode,
        model_config,
        turn_display,
        worktree,
        sandbox,
        deleting_at,
        created_at: parse_timestamp(context, &created_at)?,
        updated_at: parse_timestamp(context, &updated_at)?,
        last_used_at: parse_timestamp(context, &last_used_at)?,
    })
}

fn row_text(
    context: &'static str,
    row: &SqliteRow,
    column: &'static str,
) -> Result<String, ServiceError> {
    row.try_get(column).map_err(|err| log_unknown(context, err))
}

/// The worktree columns, as one value. `worktree_path` null means none.
fn decode_worktree(
    context: &'static str,
    row: &SqliteRow,
) -> Result<Option<Worktree>, ServiceError> {
    let path: Option<String> = row
        .try_get("worktree_path")
        .map_err(|err| log_unknown(context, err))?;
    let Some(path) = path else {
        return Ok(None);
    };
    let state = WorktreeState::parse(&row_text(context, row, "worktree_state")?)
        .map_err(|err| log_unknown(context, err))?;
    let phase: Option<String> = row
        .try_get("worktree_setup_phase")
        .map_err(|err| log_unknown(context, err))?;
    let setup_phase = match phase {
        Some(phase) => Some(SetupPhase::parse(&phase).map_err(|err| log_unknown(context, err))?),
        None => None,
    };
    let text_or_empty = |column: &'static str| -> Result<String, ServiceError> {
        let value: Option<String> = row
            .try_get(column)
            .map_err(|err| log_unknown(context, err))?;
        Ok(value.unwrap_or_default())
    };
    let message: Option<String> = row
        .try_get("worktree_message")
        .map_err(|err| log_unknown(context, err))?;
    let started: Option<String> = row
        .try_get("worktree_phase_started_at")
        .map_err(|err| log_unknown(context, err))?;
    let phase_started_at = match started {
        Some(value) => Some(parse_timestamp(context, &value)?),
        None => None,
    };
    let merge: Option<String> = row
        .try_get("worktree_merge")
        .map_err(|err| log_unknown(context, err))?;
    let merge = match merge {
        Some(text) => Some(serde_json::from_str(&text).map_err(|err| log_unknown(context, err))?),
        None => None,
    };
    let branch_source = BranchSource::parse(&row_text(context, row, "worktree_branch_source")?)
        .map_err(|err| log_unknown(context, err))?;
    Ok(Some(Worktree {
        path,
        branch: text_or_empty("worktree_branch")?,
        base: text_or_empty("worktree_base")?,
        base_ref: text_or_empty("worktree_base_ref")?,
        state,
        setup_phase,
        message,
        phase_started_at,
        merge,
        branch_source,
    }))
}

fn encode_merge(merge: Option<&MergeRequest>) -> Result<Option<String>, ServiceError> {
    merge
        .map(|merge| {
            serde_json::to_string(merge).map_err(|err| log_unknown("encode worktree merge", err))
        })
        .transpose()
}

/// The sandbox columns, as one value. A null mechanism is a Default session
/// that has not run a sandboxed command; a null source reads as `default`.
fn decode_sandbox(context: &'static str, row: &SqliteRow) -> Result<SessionSandbox, ServiceError> {
    let mechanism: Option<String> = row
        .try_get("sandbox_mechanism")
        .map_err(|err| log_unknown(context, err))?;
    let source: Option<String> = row
        .try_get("sandbox_mechanism_source")
        .map_err(|err| log_unknown(context, err))?;
    Ok(SessionSandbox {
        mechanism: mechanism.as_deref().and_then(Mechanism::parse_strict),
        source: SandboxSource::parse(source.as_deref()),
    })
}

fn decode_patterns(context: &'static str, value: &str) -> Result<Vec<String>, ServiceError> {
    serde_json::from_str(value).map_err(|err| log_unknown(context, err))
}

fn encode_patterns(patterns: &[String]) -> Result<String, ServiceError> {
    serde_json::to_string(patterns).map_err(|err| log_unknown("encode path rules", err))
}

fn decode_allows(context: &'static str, value: &str) -> Result<Vec<McpAllow>, ServiceError> {
    serde_json::from_str(value).map_err(|err| log_unknown(context, err))
}

fn encode_allows(allows: &[McpAllow]) -> Result<String, ServiceError> {
    serde_json::to_string(allows).map_err(|err| log_unknown("encode mcp allows", err))
}

fn decode_model_config(context: &'static str, value: &str) -> Result<ModelConfig, ServiceError> {
    serde_json::from_str(value).map_err(|err| log_unknown(context, err))
}

fn encode_model_config(config: &ModelConfig) -> Result<String, ServiceError> {
    serde_json::to_string(config).map_err(|err| log_unknown("encode model config", err))
}

fn parse_uuid(context: &'static str, value: &str) -> Result<Uuid, ServiceError> {
    Uuid::parse_str(value).map_err(|err| log_unknown(context, err))
}

fn parse_timestamp(context: &'static str, value: &str) -> Result<DateTime<Utc>, ServiceError> {
    DateTime::parse_from_rfc3339(value)
        .map(|timestamp| timestamp.with_timezone(&Utc))
        .map_err(|err| log_unknown(context, err))
}

pub struct SqliteChatSessionRepository {
    pool: Arc<SqlitePool>,
}

impl SqliteChatSessionRepository {
    pub fn new(pool: Arc<SqlitePool>) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl ChatSessionRepository for SqliteChatSessionRepository {
    async fn create_chat_session(
        &self,
        command: CreateChatSessionCommand,
    ) -> Result<ChatSession, ServiceError> {
        let id = SessionId::new();
        let now = Utc::now();
        let timestamp = now.to_rfc3339();
        let path_rules = PathRules::default();
        let allow_read = encode_patterns(&path_rules.allow_read)?;
        let allow_write = encode_patterns(&path_rules.allow_write)?;
        let deny_read = encode_patterns(&path_rules.deny_read)?;
        let deny_write = encode_patterns(&path_rules.deny_write)?;
        let allow_hosts = encode_patterns(&[])?;
        let model_config = encode_model_config(&command.model_config)?;
        let sandbox = SessionSandbox::created(command.sandbox_mechanism);

        sqlx::query(
            r#"
            INSERT INTO chat_sessions (
                id, workspace_id, title, path_allow_read, path_allow_write,
                path_deny_read, path_deny_write, allow_hosts, mcp_allows, mode, model_config, created_at,
                updated_at, last_used_at, sandbox_mechanism, sandbox_mechanism_source
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
            "#,
        )
        .bind(id.to_string())
        .bind(command.workspace_id.to_string())
        .bind(&command.title)
        .bind(&allow_read)
        .bind(&allow_write)
        .bind(&deny_read)
        .bind(&deny_write)
        .bind(&allow_hosts)
        .bind("[]")
        .bind(command.mode.as_str())
        .bind(&model_config)
        .bind(&timestamp)
        .bind(&timestamp)
        .bind(&timestamp)
        .bind(sandbox.mechanism.map(Mechanism::as_str))
        .bind(sandbox.source.as_str())
        .execute(self.pool.as_ref())
        .await
        .map_err(|err| {
            if is_foreign_key(&err) {
                return ServiceError::NotFound(command.workspace_id.to_string());
            }
            log_unknown("create_chat_session: insert", err)
        })?;

        Ok(ChatSession {
            id,
            workspace_id: command.workspace_id,
            title: command.title,
            path_rules,
            allow_hosts: Vec::new(),
            mcp_allows: Vec::new(),
            mode: command.mode,
            model_config: command.model_config,
            turn_display: TurnDisplay::Idle,
            worktree: None,
            sandbox,
            deleting_at: None,
            created_at: now,
            updated_at: now,
            last_used_at: now,
        })
    }

    async fn get_chat_session(&self, id: SessionId) -> Result<Option<ChatSession>, ServiceError> {
        let row = sqlx::query(&format!(
            "SELECT {SESSION_COLUMNS} FROM chat_sessions WHERE id = ?1"
        ))
        .bind(id.to_string())
        .fetch_optional(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("get_chat_session: select", err))?;

        row.map(|row| chat_session_from_row("get_chat_session: map row", row))
            .transpose()
    }

    async fn list_chat_sessions(
        &self,
        workspace_id: Option<WorkspaceId>,
    ) -> Result<Vec<ChatSession>, ServiceError> {
        let rows = sqlx::query(&format!(
            "SELECT {SESSION_COLUMNS} FROM chat_sessions WHERE (?1 IS NULL OR workspace_id = ?1) ORDER BY last_used_at DESC, id DESC"
        ))
        .bind(workspace_id.map(|id| id.to_string()))
        .fetch_all(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("list_chat_sessions: select", err))?;

        rows.into_iter()
            .map(|row| chat_session_from_row("list_chat_sessions: map row", row))
            .collect()
    }

    async fn update_chat_session(
        &self,
        command: UpdateChatSessionCommand,
    ) -> Result<ChatSession, ServiceError> {
        let Some(mut session) = self.get_chat_session(command.id).await? else {
            return Err(ServiceError::NotFound(command.id.to_string()));
        };
        if !apply_session_update(&mut session, &command) {
            return Ok(session);
        }
        session.updated_at = Utc::now();
        let allow_read = encode_patterns(&session.path_rules.allow_read)?;
        let allow_write = encode_patterns(&session.path_rules.allow_write)?;
        let deny_read = encode_patterns(&session.path_rules.deny_read)?;
        let deny_write = encode_patterns(&session.path_rules.deny_write)?;
        let allow_hosts = encode_patterns(&session.allow_hosts)?;
        let model_config = encode_model_config(&session.model_config)?;
        sqlx::query(
            r#"
            UPDATE chat_sessions
            SET title = ?1,
                path_allow_read = ?2,
                path_allow_write = ?3,
                path_deny_read = ?4,
                path_deny_write = ?5,
                allow_hosts = ?6,
                mcp_allows = ?7,
                mode = ?8,
                model_config = ?9,
                updated_at = ?10
            WHERE id = ?11
            "#,
        )
        .bind(&session.title)
        .bind(&allow_read)
        .bind(&allow_write)
        .bind(&deny_read)
        .bind(&deny_write)
        .bind(&allow_hosts)
        .bind(&encode_allows(&session.mcp_allows)?)
        .bind(session.mode.as_str())
        .bind(&model_config)
        .bind(session.updated_at.to_rfc3339())
        .bind(command.id.to_string())
        .execute(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("update_chat_session: update", err))?;

        Ok(session)
    }

    async fn set_title_if_unset(
        &self,
        id: SessionId,
        title: String,
    ) -> Result<Option<ChatSession>, ServiceError> {
        let updated_at = Utc::now().to_rfc3339();
        let result = sqlx::query(
            r#"
            UPDATE chat_sessions
            SET title = ?1, updated_at = ?2
            WHERE id = ?3 AND title IS NULL
            "#,
        )
        .bind(&title)
        .bind(&updated_at)
        .bind(id.to_string())
        .execute(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("set_title_if_unset: update", err))?;

        if result.rows_affected() == 1 {
            let session = self
                .get_chat_session(id)
                .await?
                .ok_or_else(|| ServiceError::NotFound(id.to_string()))?;
            return Ok(Some(session));
        }

        match self.get_chat_session(id).await? {
            Some(_) => Ok(None),
            None => Err(ServiceError::NotFound(id.to_string())),
        }
    }

    async fn delete_chat_session(&self, id: SessionId) -> Result<(), ServiceError> {
        let result = sqlx::query("DELETE FROM chat_sessions WHERE id = ?1")
            .bind(id.to_string())
            .execute(self.pool.as_ref())
            .await
            .map_err(|err| log_unknown("delete_chat_session: delete", err))?;

        if result.rows_affected() == 0 {
            return Err(ServiceError::NotFound(id.to_string()));
        }

        Ok(())
    }

    async fn set_deleting(
        &self,
        id: SessionId,
        deleting_at: Option<DateTime<Utc>>,
    ) -> Result<(), ServiceError> {
        let result = sqlx::query("UPDATE chat_sessions SET deleting_at = ?1 WHERE id = ?2")
            .bind(deleting_at.map(|at| at.to_rfc3339()))
            .bind(id.to_string())
            .execute(self.pool.as_ref())
            .await
            .map_err(|err| log_unknown("set_deleting: update", err))?;
        if result.rows_affected() == 0 {
            return Err(ServiceError::NotFound(id.to_string()));
        }
        Ok(())
    }

    async fn set_turn_display(
        &self,
        id: SessionId,
        display: TurnDisplay,
    ) -> Result<(), ServiceError> {
        let result = sqlx::query(
            r#"
            UPDATE chat_sessions
            SET turn_display = ?1, turn_settled = ?2
            WHERE id = ?3
            "#,
        )
        .bind(display.as_str())
        .bind(display.is_settled())
        .bind(id.to_string())
        .execute(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("set_turn_display: update", err))?;
        if result.rows_affected() == 0 {
            return Err(ServiceError::NotFound(id.to_string()));
        }
        Ok(())
    }

    async fn list_unsettled_chat_sessions(&self) -> Result<Vec<ChatSession>, ServiceError> {
        let rows = sqlx::query(&format!(
            "SELECT {SESSION_COLUMNS} FROM chat_sessions WHERE turn_settled = 0 ORDER BY last_used_at DESC, id DESC"
        ))
        .fetch_all(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("list_unsettled_chat_sessions: select", err))?;

        rows.into_iter()
            .map(|row| chat_session_from_row("list_unsettled_chat_sessions: map row", row))
            .collect()
    }

    async fn set_worktree(&self, id: SessionId, worktree: Worktree) -> Result<(), ServiceError> {
        let result = sqlx::query(
            r#"
            UPDATE chat_sessions
            SET worktree_path = ?1,
                worktree_branch = ?2,
                worktree_base = ?3,
                worktree_base_ref = ?4,
                worktree_state = ?5,
                worktree_setup_phase = ?6,
                worktree_message = ?7,
                worktree_phase_started_at = ?8,
                worktree_merge = ?9,
                worktree_branch_source = ?10,
                updated_at = ?11
            WHERE id = ?12
            "#,
        )
        .bind(&worktree.path)
        .bind(&worktree.branch)
        .bind(&worktree.base)
        .bind(&worktree.base_ref)
        .bind(worktree.state.as_str())
        .bind(worktree.setup_phase.map(|phase| phase.as_str()))
        .bind(worktree.message.as_deref())
        .bind(worktree.setup_phase.map(|_| {
            worktree
                .phase_started_at
                .unwrap_or_else(Utc::now)
                .to_rfc3339()
        }))
        .bind(encode_merge(worktree.merge.as_ref())?)
        .bind(worktree.branch_source.as_str())
        .bind(Utc::now().to_rfc3339())
        .bind(id.to_string())
        .execute(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("set_worktree: update", err))?;
        if result.rows_affected() == 0 {
            return Err(ServiceError::NotFound(id.to_string()));
        }
        Ok(())
    }

    async fn set_worktree_state(
        &self,
        id: SessionId,
        state: WorktreeState,
        phase: Option<SetupPhase>,
        message: Option<String>,
    ) -> Result<(), ServiceError> {
        // The start time stays while the state and the phase stay, and resets
        // when either changes, so a retry of the same phase counts from zero.
        let result = sqlx::query(
            r#"
            UPDATE chat_sessions
            SET worktree_phase_started_at = CASE
                    WHEN ?2 IS NULL THEN NULL
                    WHEN worktree_state = ?1 AND worktree_setup_phase IS ?2
                        AND worktree_phase_started_at IS NOT NULL
                        THEN worktree_phase_started_at
                    ELSE ?4
                END,
                worktree_state = ?1,
                worktree_setup_phase = ?2,
                worktree_message = ?3,
                updated_at = ?4
            WHERE id = ?5
            "#,
        )
        .bind(state.as_str())
        .bind(phase.map(|phase| phase.as_str()))
        .bind(message.as_deref())
        .bind(Utc::now().to_rfc3339())
        .bind(id.to_string())
        .execute(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("set_worktree_state: update", err))?;
        if result.rows_affected() == 0 {
            return Err(ServiceError::NotFound(id.to_string()));
        }
        Ok(())
    }

    async fn set_worktree_merge(
        &self,
        id: SessionId,
        merge: Option<MergeRequest>,
    ) -> Result<(), ServiceError> {
        let result = sqlx::query(
            r#"
            UPDATE chat_sessions SET worktree_merge = ?1, updated_at = ?2 WHERE id = ?3
            "#,
        )
        .bind(encode_merge(merge.as_ref())?)
        .bind(Utc::now().to_rfc3339())
        .bind(id.to_string())
        .execute(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("set_worktree_merge: update", err))?;
        if result.rows_affected() == 0 {
            return Err(ServiceError::NotFound(id.to_string()));
        }
        Ok(())
    }

    async fn set_worktree_branch(
        &self,
        id: SessionId,
        branch: String,
        source: BranchSource,
    ) -> Result<(), ServiceError> {
        let result = sqlx::query(
            r#"
            UPDATE chat_sessions
            SET worktree_branch = ?1, worktree_branch_source = ?2, updated_at = ?3
            WHERE id = ?4
            "#,
        )
        .bind(&branch)
        .bind(source.as_str())
        .bind(Utc::now().to_rfc3339())
        .bind(id.to_string())
        .execute(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("set_worktree_branch: update", err))?;
        if result.rows_affected() == 0 {
            return Err(ServiceError::NotFound(id.to_string()));
        }
        Ok(())
    }

    async fn store_sandbox_mechanism(
        &self,
        id: SessionId,
        mechanism: Mechanism,
    ) -> Result<Mechanism, ServiceError> {
        // Compare-and-set. A second caller's write matches no row, and it reads
        // back the value the first one stored.
        sqlx::query(
            r#"
            UPDATE chat_sessions
            SET sandbox_mechanism = ?1, updated_at = ?2
            WHERE id = ?3 AND sandbox_mechanism IS NULL
            "#,
        )
        .bind(mechanism.as_str())
        .bind(Utc::now().to_rfc3339())
        .bind(id.to_string())
        .execute(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("store_sandbox_mechanism: update", err))?;

        let row = sqlx::query("SELECT sandbox_mechanism FROM chat_sessions WHERE id = ?1")
            .bind(id.to_string())
            .fetch_optional(self.pool.as_ref())
            .await
            .map_err(|err| log_unknown("store_sandbox_mechanism: select", err))?
            .ok_or_else(|| ServiceError::NotFound(id.to_string()))?;
        let stored: Option<String> = row
            .try_get("sandbox_mechanism")
            .map_err(|err| log_unknown("store_sandbox_mechanism: read", err))?;
        // A row this code just wrote, or one an earlier version wrote. Either
        // way what the row holds is what wins; an unreadable value cannot be,
        // because the column was null a moment ago and only this query sets it.
        Ok(stored
            .as_deref()
            .and_then(Mechanism::parse_strict)
            .unwrap_or(mechanism))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use robi_core::ids::{SessionId, WorkspaceId};
    use sqlx::SqlitePool;
    use uuid::Uuid;

    use super::*;
    use crate::adapters::sqlite;

    async fn repository() -> SqliteChatSessionRepository {
        let url = format!(
            "sqlite://file:robi-{}?mode=memory&cache=shared",
            Uuid::now_v7().simple()
        );
        let pool = sqlite::init_pool(&url).await.expect("in-memory pool opens");
        SqliteChatSessionRepository::new(Arc::new(pool))
    }

    async fn insert_workspace(pool: &SqlitePool, id: &str) {
        sqlx::query(
            r#"
            INSERT INTO workspaces (id, name, root, created_at)
            VALUES (?1, 'test', ?2, '2024-01-01T00:00:00+00:00')
            "#,
        )
        .bind(id)
        .bind(format!("/tmp/robi-test-{id}"))
        .execute(pool)
        .await
        .expect("insert workspace");
    }

    async fn insert_chat_session(
        pool: &SqlitePool,
        id: &str,
        workspace_id: &str,
        last_used_at: &str,
    ) {
        sqlx::query(
            r#"
            INSERT INTO chat_sessions (id, workspace_id, title, created_at, updated_at, last_used_at)
            VALUES (?1, ?2, '', ?3, ?3, ?4)
            "#,
        )
        .bind(id)
        .bind(workspace_id)
        .bind(last_used_at)
        .bind(last_used_at)
        .execute(pool)
        .await
        .expect("insert session");
    }

    #[tokio::test]
    async fn create_and_get_round_trip() {
        let repo = repository().await;
        let workspace_id = WorkspaceId::new();
        insert_workspace(repo.pool.as_ref(), &workspace_id.to_string()).await;
        let created = repo
            .create_chat_session(CreateChatSessionCommand {
                workspace_id,
                title: Some("Round trip".into()),
                mode: AgentMode::Plan,
                model_config: ModelConfig {
                    plan: crate::domain::chat_session::model::ModeOverride {
                        model: Some("glm-5.2".into()),
                        reasoning_effort: Some("high".into()),
                    },
                    ..ModelConfig::default()
                },
                sandbox_mechanism: None,
            })
            .await
            .unwrap();

        let loaded = repo.get_chat_session(created.id).await.unwrap().unwrap();
        assert_eq!(loaded, created);
        assert!(repo
            .get_chat_session(SessionId::new())
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn an_override_is_stored_at_create_and_a_default_leaves_it_empty() {
        let repo = repository().await;
        let workspace_id = WorkspaceId::new();
        insert_workspace(repo.pool.as_ref(), &workspace_id.to_string()).await;

        let default = repo
            .create_chat_session(CreateChatSessionCommand {
                workspace_id,
                title: None,
                mode: AgentMode::Agent,
                model_config: ModelConfig::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();
        assert_eq!(default.sandbox.mechanism, None);
        assert_eq!(default.sandbox.source, SandboxSource::Default);

        let overridden = repo
            .create_chat_session(CreateChatSessionCommand {
                workspace_id,
                title: None,
                mode: AgentMode::Agent,
                model_config: ModelConfig::default(),
                sandbox_mechanism: Some(Mechanism::MicroVm),
            })
            .await
            .unwrap();
        let loaded = repo.get_chat_session(overridden.id).await.unwrap().unwrap();
        assert_eq!(loaded.sandbox.mechanism, Some(Mechanism::MicroVm));
        assert_eq!(loaded.sandbox.source, SandboxSource::Override);
    }

    #[tokio::test]
    async fn the_mechanism_is_stored_once_and_the_first_value_wins() {
        let repo = repository().await;
        let workspace_id = WorkspaceId::new();
        insert_workspace(repo.pool.as_ref(), &workspace_id.to_string()).await;
        let created = repo
            .create_chat_session(CreateChatSessionCommand {
                workspace_id,
                title: None,
                mode: AgentMode::Agent,
                model_config: ModelConfig::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();

        let first = repo
            .store_sandbox_mechanism(created.id, Mechanism::Container)
            .await
            .unwrap();
        assert_eq!(first, Mechanism::Container);
        let second = repo
            .store_sandbox_mechanism(created.id, Mechanism::MicroVm)
            .await
            .unwrap();
        assert_eq!(second, Mechanism::Container, "the first write is the value");
        let loaded = repo.get_chat_session(created.id).await.unwrap().unwrap();
        assert_eq!(loaded.sandbox.mechanism, Some(Mechanism::Container));
        assert_eq!(
            loaded.sandbox.source,
            SandboxSource::Default,
            "storing a value does not turn it into an override"
        );
    }

    #[tokio::test]
    async fn a_null_source_reads_as_default() {
        let repo = repository().await;
        let workspace_id = WorkspaceId::new();
        insert_workspace(repo.pool.as_ref(), &workspace_id.to_string()).await;
        let created = repo
            .create_chat_session(CreateChatSessionCommand {
                workspace_id,
                title: None,
                mode: AgentMode::Agent,
                model_config: ModelConfig::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();
        // A row written before the column existed: both halves null.
        sqlx::query("UPDATE chat_sessions SET sandbox_mechanism = NULL, sandbox_mechanism_source = NULL WHERE id = ?1")
            .bind(created.id.to_string())
            .execute(repo.pool.as_ref())
            .await
            .unwrap();
        let loaded = repo.get_chat_session(created.id).await.unwrap().unwrap();
        assert_eq!(loaded.sandbox.mechanism, None);
        assert_eq!(loaded.sandbox.source, SandboxSource::Default);
    }

    #[tokio::test]
    async fn a_worktree_survives_every_write_and_read() {
        let repo = repository().await;
        let workspace_id = WorkspaceId::new();
        insert_workspace(repo.pool.as_ref(), &workspace_id.to_string()).await;
        let created = repo
            .create_chat_session(CreateChatSessionCommand {
                workspace_id,
                title: None,
                mode: AgentMode::Agent,
                model_config: ModelConfig::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();
        assert_eq!(created.worktree, None);

        let worktree = Worktree {
            path: "/work/app/.robi/worktrees/5e6f7a8b".into(),
            branch: "robi/5e6f7a8b".into(),
            base: "a".repeat(40),
            base_ref: "origin/main".into(),
            state: WorktreeState::Preparing,
            setup_phase: Some(SetupPhase::Host),
            message: None,
            phase_started_at: Some(
                DateTime::parse_from_rfc3339("2026-12-08T10:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc),
            ),
            merge: None,
            branch_source: Default::default(),
        };
        repo.set_worktree(created.id, worktree.clone())
            .await
            .unwrap();
        let loaded = repo.get_chat_session(created.id).await.unwrap().unwrap();
        assert_eq!(loaded.worktree.as_ref(), Some(&worktree));

        // Same state and phase: the start time stays.
        repo.set_worktree_state(
            created.id,
            WorktreeState::Preparing,
            Some(SetupPhase::Host),
            None,
        )
        .await
        .unwrap();
        let loaded = repo.get_chat_session(created.id).await.unwrap().unwrap();
        assert_eq!(
            loaded.worktree.unwrap().phase_started_at,
            worktree.phase_started_at
        );

        // A new phase restarts the clock.
        repo.set_worktree_state(
            created.id,
            WorktreeState::Preparing,
            Some(SetupPhase::Sandbox),
            None,
        )
        .await
        .unwrap();
        let loaded = repo.get_chat_session(created.id).await.unwrap().unwrap();
        assert_ne!(
            loaded.worktree.unwrap().phase_started_at,
            worktree.phase_started_at
        );

        repo.set_worktree_state(
            created.id,
            WorktreeState::SetupFailed,
            Some(SetupPhase::Sandbox),
            Some("`pnpm install` exited with 1".into()),
        )
        .await
        .unwrap();
        let loaded = repo.get_chat_session(created.id).await.unwrap().unwrap();
        assert_eq!(
            loaded.worktree.unwrap().message.as_deref(),
            Some("`pnpm install` exited with 1")
        );

        repo.set_worktree_state(created.id, WorktreeState::Ready, None, None)
            .await
            .unwrap();
        let loaded = repo.get_chat_session(created.id).await.unwrap().unwrap();
        let stored = loaded.worktree.unwrap();
        assert_eq!(stored.state, WorktreeState::Ready);
        assert_eq!(stored.setup_phase, None);
        assert_eq!(stored.message, None);
        assert_eq!(stored.phase_started_at, None);

        assert_eq!(stored.branch_source, BranchSource::Generated);
        repo.set_worktree_branch(created.id, "ENG-123".into(), BranchSource::User)
            .await
            .unwrap();
        let loaded = repo.get_chat_session(created.id).await.unwrap().unwrap();
        let renamed = loaded.worktree.unwrap();
        assert_eq!(renamed.branch, "ENG-123");
        assert_eq!(renamed.branch_source, BranchSource::User);

        assert!(matches!(
            repo.set_worktree_state(SessionId::new(), WorktreeState::Ready, None, None)
                .await,
            Err(ServiceError::NotFound(_))
        ));
    }

    #[tokio::test]
    async fn a_display_write_settles_the_row_it_stores() {
        let repo = repository().await;
        let workspace_id = WorkspaceId::new();
        insert_workspace(repo.pool.as_ref(), &workspace_id.to_string()).await;
        let created = repo
            .create_chat_session(CreateChatSessionCommand {
                workspace_id,
                title: None,
                mode: AgentMode::Agent,
                model_config: ModelConfig::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();

        // A fresh row is unsettled: nothing has compared it to a transcript yet.
        let unsettled = repo.list_unsettled_chat_sessions().await.unwrap();
        assert_eq!(unsettled.len(), 1);
        assert_eq!(unsettled[0].id, created.id);

        // A turn in flight leaves it unsettled, so the next start repairs it.
        repo.set_turn_display(created.id, TurnDisplay::Pending)
            .await
            .unwrap();
        assert_eq!(repo.list_unsettled_chat_sessions().await.unwrap().len(), 1);

        // The write that ends the turn is the one that settles it.
        repo.set_turn_display(created.id, TurnDisplay::Idle)
            .await
            .unwrap();
        assert!(repo
            .list_unsettled_chat_sessions()
            .await
            .unwrap()
            .is_empty());
        let loaded = repo.get_chat_session(created.id).await.unwrap().unwrap();
        assert_eq!(loaded.turn_display, TurnDisplay::Idle);
    }

    #[tokio::test]
    async fn create_without_a_title_stores_null() {
        let repo = repository().await;
        let workspace_id = WorkspaceId::new();
        insert_workspace(repo.pool.as_ref(), &workspace_id.to_string()).await;
        let created = repo
            .create_chat_session(CreateChatSessionCommand {
                workspace_id,
                title: None,
                mode: AgentMode::Agent,
                model_config: ModelConfig::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();

        assert_eq!(created.title, None);
        let loaded = repo.get_chat_session(created.id).await.unwrap().unwrap();
        assert_eq!(loaded.title, None);
    }

    #[tokio::test]
    async fn list_orders_by_last_used_then_id() {
        let repo = repository().await;
        let workspace_id = WorkspaceId::new().to_string();
        insert_workspace(repo.pool.as_ref(), &workspace_id).await;
        let early = "00000000-0000-7000-8000-000000000001";
        let tie_low = "00000000-0000-7000-8000-000000000002";
        let tie_mid = "00000000-0000-7000-8000-000000000003";
        let tie_high = "00000000-0000-7000-8000-000000000004";
        let tied_at = "2024-01-01T00:00:00+00:00";

        insert_chat_session(
            repo.pool.as_ref(),
            early,
            &workspace_id,
            "2020-01-01T00:00:00+00:00",
        )
        .await;
        insert_chat_session(repo.pool.as_ref(), tie_low, &workspace_id, tied_at).await;
        insert_chat_session(repo.pool.as_ref(), tie_mid, &workspace_id, tied_at).await;
        insert_chat_session(repo.pool.as_ref(), tie_high, &workspace_id, tied_at).await;

        let ids: Vec<_> = repo
            .list_chat_sessions(None)
            .await
            .unwrap()
            .into_iter()
            .map(|session| session.id.to_string())
            .collect();

        assert_eq!(
            ids,
            vec![
                tie_high.to_string(),
                tie_mid.to_string(),
                tie_low.to_string(),
                early.to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn list_filters_by_workspace() {
        let repo = repository().await;
        let keep = WorkspaceId::new();
        let other = WorkspaceId::new();
        insert_workspace(repo.pool.as_ref(), &keep.to_string()).await;
        insert_workspace(repo.pool.as_ref(), &other.to_string()).await;
        insert_chat_session(
            repo.pool.as_ref(),
            &SessionId::new().to_string(),
            &keep.to_string(),
            "2024-01-01T00:00:00+00:00",
        )
        .await;
        insert_chat_session(
            repo.pool.as_ref(),
            &SessionId::new().to_string(),
            &other.to_string(),
            "2024-06-01T00:00:00+00:00",
        )
        .await;

        let listed = repo.list_chat_sessions(Some(keep)).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].workspace_id, keep);
    }

    #[tokio::test]
    async fn update_changes_title_and_leaves_last_used_at() {
        let repo = repository().await;
        let workspace_id = WorkspaceId::new();
        insert_workspace(repo.pool.as_ref(), &workspace_id.to_string()).await;
        let created = repo
            .create_chat_session(CreateChatSessionCommand {
                workspace_id,
                title: Some("Before".into()),
                mode: AgentMode::Agent,
                model_config: ModelConfig::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();

        let updated = repo
            .update_chat_session(UpdateChatSessionCommand::rename(created.id, "After"))
            .await
            .unwrap();

        assert_eq!(updated.title.as_deref(), Some("After"));
        assert_eq!(updated.last_used_at, created.last_used_at);
        assert_eq!(updated.created_at, created.created_at);
        assert_eq!(updated.workspace_id, created.workspace_id);
        assert!(updated.updated_at >= created.updated_at);

        let missing = SessionId::new();
        assert_eq!(
            repo.update_chat_session(UpdateChatSessionCommand::rename(missing, "Nope"))
                .await
                .unwrap_err(),
            ServiceError::NotFound(missing.to_string())
        );
    }

    #[tokio::test]
    async fn set_title_if_unset_leaves_an_existing_title_and_last_used_at() {
        let repo = repository().await;
        let workspace_id = WorkspaceId::new();
        insert_workspace(repo.pool.as_ref(), &workspace_id.to_string()).await;
        let created = repo
            .create_chat_session(CreateChatSessionCommand {
                workspace_id,
                title: None,
                mode: AgentMode::Agent,
                model_config: ModelConfig::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();

        let named = repo
            .set_title_if_unset(created.id, "Parser cleanup".into())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(named.title.as_deref(), Some("Parser cleanup"));
        assert_eq!(named.last_used_at, created.last_used_at);
        assert!(named.updated_at >= created.updated_at);

        assert!(repo
            .set_title_if_unset(created.id, "Other".into())
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            repo.get_chat_session(created.id)
                .await
                .unwrap()
                .unwrap()
                .title
                .as_deref(),
            Some("Parser cleanup")
        );

        let missing = SessionId::new();
        assert_eq!(
            repo.set_title_if_unset(missing, "Nope".into())
                .await
                .unwrap_err(),
            ServiceError::NotFound(missing.to_string())
        );
    }

    #[test]
    fn path_rule_columns_default_to_empty_lists() {
        let sql = include_str!("../../../migrations/0001_chat_sessions.sql");
        assert!(sql.contains("path_deny_read TEXT NOT NULL DEFAULT '[]'"));
        assert!(sql.contains("path_deny_write TEXT NOT NULL DEFAULT '[]'"));
    }

    #[tokio::test]
    async fn create_stores_default_path_rules_and_patch_replaces_one_list() {
        let repo = repository().await;
        let workspace_id = WorkspaceId::new();
        insert_workspace(repo.pool.as_ref(), &workspace_id.to_string()).await;
        let created = repo
            .create_chat_session(CreateChatSessionCommand {
                workspace_id,
                title: None,
                mode: AgentMode::Agent,
                model_config: ModelConfig::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();
        assert_eq!(created.path_rules, PathRules::default());

        let updated = repo
            .update_chat_session(UpdateChatSessionCommand {
                id: created.id,
                title: None,
                allow_read: Some(vec![r"^src/\.env$".into()]),
                allow_write: None,
                deny_read: None,
                deny_write: None,
                allow_hosts: None,
                mcp_allows: None,
                mode: None,
                model_config: None,
            })
            .await
            .unwrap();
        assert_eq!(updated.path_rules.allow_read, vec![r"^src/\.env$"]);
        assert!(updated.path_rules.allow_write.is_empty());
        assert_eq!(updated.path_rules.deny_read, created.path_rules.deny_read);
        assert_eq!(updated.last_used_at, created.last_used_at);
        assert!(updated.updated_at >= created.updated_at);
    }

    #[tokio::test]
    async fn delete_missing_is_not_found_and_present_cascades_messages() {
        let repo = repository().await;
        let missing = SessionId::new();
        assert_eq!(
            repo.delete_chat_session(missing).await.unwrap_err(),
            ServiceError::NotFound(missing.to_string())
        );

        let workspace_id = WorkspaceId::new();
        insert_workspace(repo.pool.as_ref(), &workspace_id.to_string()).await;
        let session = repo
            .create_chat_session(CreateChatSessionCommand {
                workspace_id,
                title: None,
                mode: AgentMode::Agent,
                model_config: ModelConfig::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();
        sqlx::query(
            r#"
            INSERT INTO chat_messages (id, chat_session_id, position, body)
            VALUES (?1, ?2, 0, '{}')
            "#,
        )
        .bind(Uuid::now_v7().to_string())
        .bind(session.id.to_string())
        .execute(repo.pool.as_ref())
        .await
        .expect("insert message");

        repo.delete_chat_session(session.id).await.unwrap();

        let remaining: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM chat_messages WHERE chat_session_id = ?1")
                .bind(session.id.to_string())
                .fetch_one(repo.pool.as_ref())
                .await
                .expect("count messages");
        assert_eq!(remaining, 0);
        assert!(repo.get_chat_session(session.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn create_fails_when_the_workspace_row_is_absent() {
        let repo = repository().await;
        let workspace_id = WorkspaceId::new();
        let error = repo
            .create_chat_session(CreateChatSessionCommand {
                workspace_id,
                title: None,
                mode: AgentMode::Agent,
                model_config: ModelConfig::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap_err();
        assert_eq!(error, ServiceError::NotFound(workspace_id.to_string()));
    }
}
