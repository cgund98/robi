//! SQLite behind [`ChangeRequestRepository`].

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use robi_core::ids::SessionId;
use sqlx::{sqlite::SqliteRow, Row, SqlitePool};
use tracing::error;
use uuid::Uuid;

use crate::domain::change_request::{
    ChangeRequestRecord, ChangeRequestRepository, ChangeRequestState, FeedbackDisposition,
    FeedbackMark, FeedbackMarks,
};
use crate::domain::error::ServiceError;

const COLUMNS: &str = "change_requests.id, change_requests.session_id, forge, host, project, remote, number, url, source_branch, target_branch, change_requests.title, state, last_synced_at, change_requests.created_at, change_requests.updated_at";

pub struct SqliteChangeRequestRepository {
    pool: Arc<SqlitePool>,
}

impl SqliteChangeRequestRepository {
    pub fn new(pool: Arc<SqlitePool>) -> Self {
        Self { pool }
    }
}

fn log_unknown(context: &'static str, err: impl std::fmt::Debug) -> ServiceError {
    error!(?err, %context, "sqlite change request repository error");
    ServiceError::Unknown
}

fn is_unique(err: &sqlx::Error) -> bool {
    let sqlx::Error::Database(db) = err else {
        return false;
    };
    db.message().contains("UNIQUE")
}

fn text(context: &'static str, row: &SqliteRow, column: &str) -> Result<String, ServiceError> {
    row.try_get(column).map_err(|err| log_unknown(context, err))
}

fn time(context: &'static str, value: &str) -> Result<DateTime<Utc>, ServiceError> {
    DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&Utc))
        .map_err(|err| log_unknown(context, err))
}

fn from_row(context: &'static str, row: SqliteRow) -> Result<ChangeRequestRecord, ServiceError> {
    let session: String = text(context, &row, "session_id")?;
    let state = text(context, &row, "state")?;
    let number: i64 = row
        .try_get("number")
        .map_err(|err| log_unknown(context, err))?;
    let synced: Option<String> = row
        .try_get("last_synced_at")
        .map_err(|err| log_unknown(context, err))?;
    Ok(ChangeRequestRecord {
        id: text(context, &row, "id")?,
        session_id: SessionId::from_uuid(
            Uuid::parse_str(&session).map_err(|err| log_unknown(context, err))?,
        ),
        forge: text(context, &row, "forge")?,
        host: text(context, &row, "host")?,
        project: text(context, &row, "project")?,
        remote: text(context, &row, "remote")?,
        number: u64::try_from(number).map_err(|err| log_unknown(context, err))?,
        url: text(context, &row, "url")?,
        source_branch: text(context, &row, "source_branch")?,
        target_branch: text(context, &row, "target_branch")?,
        title: text(context, &row, "title")?,
        state: ChangeRequestState::parse(&state)
            .ok_or_else(|| log_unknown(context, format!("unknown state {state}")))?,
        last_synced_at: synced
            .as_deref()
            .map(|value| time(context, value))
            .transpose()?,
        created_at: time(context, &text(context, &row, "created_at")?)?,
        updated_at: time(context, &text(context, &row, "updated_at")?)?,
    })
}

#[async_trait]
impl ChangeRequestRepository for SqliteChangeRequestRepository {
    async fn latest_for(
        &self,
        session: SessionId,
    ) -> Result<Option<ChangeRequestRecord>, ServiceError> {
        let row = sqlx::query(&format!(
            "SELECT {COLUMNS} FROM change_requests WHERE session_id = ?1 \
             ORDER BY (state IN ('draft', 'open')) DESC, created_at DESC LIMIT 1"
        ))
        .bind(session.to_string())
        .fetch_optional(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("latest_for", err))?;
        row.map(|row| from_row("latest_for", row)).transpose()
    }

    async fn insert(&self, record: &ChangeRequestRecord) -> Result<(), ServiceError> {
        let result = sqlx::query(
            r#"
            INSERT INTO change_requests (
                id, session_id, forge, host, project, remote, number, url,
                source_branch, target_branch, title, state, last_synced_at,
                created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
            "#,
        )
        .bind(&record.id)
        .bind(record.session_id.to_string())
        .bind(&record.forge)
        .bind(&record.host)
        .bind(&record.project)
        .bind(&record.remote)
        .bind(i64::try_from(record.number).unwrap_or(i64::MAX))
        .bind(&record.url)
        .bind(&record.source_branch)
        .bind(&record.target_branch)
        .bind(&record.title)
        .bind(record.state.as_str())
        .bind(record.last_synced_at.map(|time| time.to_rfc3339()))
        .bind(record.created_at.to_rfc3339())
        .bind(record.updated_at.to_rfc3339())
        .execute(self.pool.as_ref())
        .await;
        match result {
            Ok(_) => Ok(()),
            Err(err) if is_unique(&err) => Err(ServiceError::Conflict(
                "this chat already has an open pull request".into(),
            )),
            Err(err) => Err(log_unknown("insert", err)),
        }
    }

    async fn update(&self, record: &ChangeRequestRecord) -> Result<(), ServiceError> {
        let result = sqlx::query(
            r#"
            UPDATE change_requests
            SET title = ?1, state = ?2, target_branch = ?3, url = ?4,
                last_synced_at = ?5, updated_at = ?6
            WHERE id = ?7
            "#,
        )
        .bind(&record.title)
        .bind(record.state.as_str())
        .bind(&record.target_branch)
        .bind(&record.url)
        .bind(record.last_synced_at.map(|time| time.to_rfc3339()))
        .bind(Utc::now().to_rfc3339())
        .bind(&record.id)
        .execute(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("update", err))?;
        if result.rows_affected() == 0 {
            return Err(ServiceError::NotFound(record.id.clone()));
        }
        Ok(())
    }

    async fn open_since(
        &self,
        since: DateTime<Utc>,
    ) -> Result<Vec<ChangeRequestRecord>, ServiceError> {
        let rows = sqlx::query(&format!(
            "SELECT {COLUMNS} FROM change_requests \
             JOIN chat_sessions ON chat_sessions.id = change_requests.session_id \
             WHERE change_requests.state IN ('draft', 'open') \
               AND chat_sessions.last_used_at >= ?1 \
             ORDER BY chat_sessions.last_used_at DESC"
        ))
        .bind(since.to_rfc3339())
        .fetch_all(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("open_since", err))?;
        rows.into_iter()
            .map(|row| from_row("open_since", row))
            .collect()
    }
}

#[async_trait]
impl FeedbackMarks for SqliteChangeRequestRepository {
    async fn marks(&self, change_request_id: &str) -> Result<Vec<FeedbackMark>, ServiceError> {
        let rows = sqlx::query(
            "SELECT feedback_id, updated_at, disposition, decided_at \
             FROM change_request_feedback WHERE change_request_id = ?1",
        )
        .bind(change_request_id)
        .fetch_all(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("marks", err))?;
        rows.into_iter()
            .map(|row| {
                let disposition = text("marks", &row, "disposition")?;
                Ok(FeedbackMark {
                    feedback_id: text("marks", &row, "feedback_id")?,
                    updated_at: text("marks", &row, "updated_at")?,
                    disposition: FeedbackDisposition::parse(&disposition).ok_or_else(|| {
                        log_unknown("marks", format!("unknown disposition {disposition}"))
                    })?,
                    decided_at: time("marks", &text("marks", &row, "decided_at")?)?,
                })
            })
            .collect()
    }

    async fn mark(&self, change_request_id: &str, mark: &FeedbackMark) -> Result<(), ServiceError> {
        sqlx::query(
            r#"
            INSERT INTO change_request_feedback (
                change_request_id, feedback_id, updated_at, disposition, decided_at
            ) VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT (change_request_id, feedback_id) DO UPDATE SET
                updated_at = excluded.updated_at,
                disposition = excluded.disposition,
                decided_at = excluded.decided_at
            "#,
        )
        .bind(change_request_id)
        .bind(&mark.feedback_id)
        .bind(&mark.updated_at)
        .bind(mark.disposition.as_str())
        .bind(mark.decided_at.to_rfc3339())
        .execute(self.pool.as_ref())
        .await
        .map_err(|err| log_unknown("mark", err))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::{
        chat_session::repo::SqliteChatSessionRepository, sqlite,
        workspace::repo::SqliteWorkspaceRepository,
    };
    use crate::domain::chat_session::lease::MemoryLocks;
    use crate::domain::chat_session::model::{AgentMode, CreateChatSessionCommand};
    use crate::domain::chat_session::service::ChatSessionService;
    use crate::domain::workspace::service::WorkspaceService;

    async fn setup() -> (
        SqliteChangeRequestRepository,
        Arc<ChatSessionService>,
        SessionId,
    ) {
        let url = format!(
            "sqlite://file:robi-cr-{}?mode=memory&cache=shared",
            Uuid::now_v7().simple()
        );
        let pool = Arc::new(sqlite::init_pool(&url).await.unwrap());
        let workspaces = Arc::new(SqliteWorkspaceRepository::new(Arc::clone(&pool)));
        let root = std::env::temp_dir().join(format!("robi-cr-{}", Uuid::now_v7().simple()));
        std::fs::create_dir_all(&root).unwrap();
        let opened = WorkspaceService {
            repository: workspaces.clone(),
            asset_cleaner: None,
        }
        .open_workspace(root.to_str().unwrap())
        .await
        .unwrap();
        let sessions = Arc::new(ChatSessionService {
            locks: Arc::new(MemoryLocks::new()),
            repository: Arc::new(SqliteChatSessionRepository::new(Arc::clone(&pool))),
            workspaces,
            events: None,
            session_cleaner: None,
        });
        let chat = sessions
            .create_chat_session(CreateChatSessionCommand {
                workspace_id: opened.workspace.id,
                title: None,
                mode: AgentMode::Agent,
                model_config: Default::default(),
                sandbox_mechanism: None,
            })
            .await
            .unwrap();
        (SqliteChangeRequestRepository::new(pool), sessions, chat.id)
    }

    fn record(session: SessionId, number: u64, state: ChangeRequestState) -> ChangeRequestRecord {
        let now = Utc::now();
        ChangeRequestRecord {
            id: Uuid::now_v7().to_string(),
            session_id: session,
            forge: "github".into(),
            host: "github.com".into(),
            project: "acme/app".into(),
            remote: "origin".into(),
            number,
            url: format!("https://github.com/acme/app/pull/{number}"),
            source_branch: "ENG-1".into(),
            target_branch: "main".into(),
            title: "T".into(),
            state,
            last_synced_at: Some(now),
            created_at: now,
            updated_at: now,
        }
    }

    #[tokio::test]
    async fn one_open_request_per_session_and_the_open_one_is_latest() {
        let (repo, sessions, session) = setup().await;
        let first = record(session, 1, ChangeRequestState::Open);
        repo.insert(&first).await.unwrap();
        let second = record(session, 2, ChangeRequestState::Draft);
        assert!(matches!(
            repo.insert(&second).await,
            Err(ServiceError::Conflict(_))
        ));

        let mut merged = first.clone();
        merged.state = ChangeRequestState::Merged;
        repo.update(&merged).await.unwrap();
        repo.insert(&second).await.unwrap();
        assert_eq!(repo.latest_for(session).await.unwrap().unwrap().number, 2);
        let open = repo
            .open_since(Utc::now() - chrono::Duration::days(1))
            .await
            .unwrap();
        assert_eq!(
            open.iter().map(|row| row.number).collect::<Vec<_>>(),
            vec![2]
        );
        drop(sessions);
    }

    #[tokio::test]
    async fn a_feedback_mark_is_replaced_and_goes_with_its_request() {
        let (repo, sessions, session) = setup().await;
        let request = record(session, 7, ChangeRequestState::Open);
        repo.insert(&request).await.unwrap();
        let mark = |updated: &str, disposition| FeedbackMark {
            feedback_id: "PRRT_1".into(),
            updated_at: updated.into(),
            disposition,
            decided_at: Utc::now(),
        };
        repo.mark(&request.id, &mark("t1", FeedbackDisposition::Dismissed))
            .await
            .unwrap();
        repo.mark(&request.id, &mark("t2", FeedbackDisposition::Sent))
            .await
            .unwrap();
        let marks = repo.marks(&request.id).await.unwrap();
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].updated_at, "t2");
        assert_eq!(marks[0].disposition, FeedbackDisposition::Sent);

        sessions.delete_chat_session(session).await.unwrap();
        assert!(repo.marks(&request.id).await.unwrap().is_empty());
    }
}
