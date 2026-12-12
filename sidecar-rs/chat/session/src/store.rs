use std::path::Path;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;

use crate::{Session, SessionEvent, SessionId};

const SCHEMA_VERSION: i64 = 3;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("session not found: {0}")]
    NotFound(SessionId),
    #[error("unsupported session database version: {0}")]
    UnsupportedVersion(i64),
}

#[derive(Debug, Clone, Serialize)]
pub struct StoredEvent {
    pub seq: u64,
    pub at: i64,
    pub event: SessionEvent,
}

pub struct EventStore {
    conn: Connection,
}

impl EventStore {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    pub fn create_session(&self, session: &Session) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO sessions (id, payload) VALUES (?1, ?2)",
            params![session.id.to_string(), serde_json::to_string(session)?],
        )?;
        Ok(())
    }

    pub fn update_session(&mut self, session: &Session) -> Result<(), StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let payload: Option<String> = tx
            .query_row(
                "SELECT payload FROM sessions WHERE id = ?1",
                [session.id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        let mut stored: Session =
            serde_json::from_str(&payload.ok_or(StoreError::NotFound(session.id))?)?;
        stored.status.clone_from(&session.status);
        stored
            .provider_session_id
            .clone_from(&session.provider_session_id);
        stored.model.clone_from(&session.model);
        stored.provider = session.provider;
        stored.account.clone_from(&session.account);
        stored.effort = session.effort;
        stored.permission_mode = session.permission_mode;
        stored.parked_threads.clone_from(&session.parked_threads);
        stored.fast = session.fast;
        stored.commands.clone_from(&session.commands);
        stored.context.clone_from(&session.context);
        stored.subagents.clone_from(&session.subagents);
        stored.shells.clone_from(&session.shells);
        stored.title.clone_from(&session.title);
        tx.execute(
            "UPDATE sessions SET payload = ?2 WHERE id = ?1",
            params![session.id.to_string(), serde_json::to_string(&stored)?],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_sessions(&self) -> Result<Vec<Session>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT payload FROM sessions ORDER BY rowid")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut sessions = Vec::new();
        for row in rows {
            sessions.push(serde_json::from_str(&row?)?);
        }
        Ok(sessions)
    }

    pub fn append_events(
        &mut self,
        session_id: SessionId,
        events: &[SessionEvent],
    ) -> Result<Vec<Option<StoredEvent>>, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = session_id.to_string();
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1)",
            [&id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(StoreError::NotFound(session_id));
        }
        let mut stored = Vec::new();
        for event in events {
            if matches!(
                event,
                SessionEvent::AssistantTextDelta { .. } | SessionEvent::ToolOutputDelta { .. }
            ) {
                stored.push(None);
                continue;
            }
            let (seq, at): (u64, i64) = tx.query_row(
                "INSERT INTO events (session_id, seq, at, payload)
                 VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM events WHERE session_id = ?1), CAST(unixepoch('subsec') * 1000 AS INTEGER), ?2)
                 RETURNING seq, at",
                params![id, serde_json::to_string(event)?],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            stored.push(Some(StoredEvent {
                seq,
                at,
                event: event.clone(),
            }));
        }
        tx.commit()?;
        Ok(stored)
    }

    pub fn load_stored_events(&self, session_id: SessionId) -> Result<Vec<StoredEvent>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT seq, at, payload FROM events WHERE session_id = ?1 ORDER BY seq",
        )?;
        let rows = stmt.query_map([session_id.to_string()], |row| {
            Ok((row.get::<_, u64>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?))
        })?;
        let mut stored = Vec::new();
        for row in rows {
            let (seq, at, payload) = row?;
            stored.push(StoredEvent {
                seq,
                at,
                event: serde_json::from_str(&payload)?,
            });
        }
        Ok(stored)
    }

    pub fn load_events(&self, session_id: SessionId) -> Result<Vec<SessionEvent>, StoreError> {
        Ok(self
            .load_stored_events(session_id)?
            .into_iter()
            .map(|stored| stored.event)
            .collect())
    }

    pub fn truncate_events(
        &mut self,
        session_id: SessionId,
        from_seq: u64,
    ) -> Result<u64, StoreError> {
        let deleted = self.conn.execute(
            "DELETE FROM events WHERE session_id = ?1 AND seq >= ?2",
            params![session_id.to_string(), from_seq],
        )?;
        Ok(deleted as u64)
    }
}

fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(StoreError::UnsupportedVersion(version));
    }
    if version == 0 {
        tx.execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY NOT NULL, payload TEXT NOT NULL);
             CREATE TABLE events (
                 session_id TEXT NOT NULL REFERENCES sessions(id),
                 seq INTEGER NOT NULL,
                 at INTEGER NOT NULL,
                 payload TEXT NOT NULL,
                 PRIMARY KEY (session_id, seq)
             );",
        )?;
    }
    if version < 2 {
        tx.execute_batch(
            "UPDATE sessions SET payload = json_set(payload, '$.account', json('null'))
             WHERE json_type(payload, '$.account') IS NULL;",
        )?;
    }
    if version < 3 {
        tx.execute_batch(
            "UPDATE sessions SET payload = json_set(payload, '$.parked_threads', json('[]'))
             WHERE json_type(payload, '$.parked_threads') IS NULL;",
        )?;
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Provider, SessionStatus};

    #[test]
    fn migration_from_empty_database() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn).unwrap();
        migrate(&mut conn).unwrap();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
    }

    #[test]
    fn migration_adds_account_to_existing_sessions() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY NOT NULL, payload TEXT NOT NULL);
             CREATE TABLE events (
                 session_id TEXT NOT NULL REFERENCES sessions(id),
                 seq INTEGER NOT NULL,
                 at INTEGER NOT NULL,
                 payload TEXT NOT NULL,
                 PRIMARY KEY (session_id, seq)
             );
             PRAGMA user_version = 1;",
        )
        .unwrap();
        let id = SessionId::new();
        let legacy = format!(
            r#"{{"id":"{id}","provider":"claude","cwd":"p","title":"t","provider_session_id":null,"model":null,"created_at":1,"status":"idle"}}"#
        );
        conn.execute(
            "INSERT INTO sessions (id, payload) VALUES (?1, ?2)",
            params![id.to_string(), legacy],
        )
        .unwrap();
        migrate(&mut conn).unwrap();
        let version: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        let payload: String = conn
            .query_row("SELECT payload FROM sessions", [], |row| row.get(0))
            .unwrap();
        let session: Session = serde_json::from_str(&payload).unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(session.account, None);
        assert!(payload.contains(r#""account":null"#));
    }

    #[test]
    fn migration_adds_parked_threads_to_existing_sessions() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY NOT NULL, payload TEXT NOT NULL);
             CREATE TABLE events (
                 session_id TEXT NOT NULL REFERENCES sessions(id),
                 seq INTEGER NOT NULL,
                 at INTEGER NOT NULL,
                 payload TEXT NOT NULL,
                 PRIMARY KEY (session_id, seq)
             );
             PRAGMA user_version = 2;",
        )
        .unwrap();
        let id = SessionId::new();
        let legacy = format!(
            r#"{{"id":"{id}","provider":"codex","cwd":"p","title":"t","provider_session_id":"native","model":null,"account":null,"created_at":1,"status":"idle"}}"#
        );
        conn.execute(
            "INSERT INTO sessions (id, payload) VALUES (?1, ?2)",
            params![id.to_string(), legacy],
        )
        .unwrap();
        migrate(&mut conn).unwrap();
        let payload: String = conn
            .query_row("SELECT payload FROM sessions", [], |row| row.get(0))
            .unwrap();
        let session: Session = serde_json::from_str(&payload).unwrap();
        assert!(payload.contains(r#""parked_threads":[]"#));
        assert_eq!(session.provider_session_id.as_deref(), Some("native"));
        assert_eq!(session.effort, None);
        assert_eq!(session.permission_mode, None);
    }

    #[test]
    fn event_store_round_trip() {
        let path =
            std::env::temp_dir().join(format!("panorama-session-{}.db", uuid::Uuid::new_v4()));
        let mut store = EventStore::open(&path).unwrap();
        let mut session = Session {
            id: SessionId::new(),
            provider: Provider::Claude,
            cwd: "project".into(),
            title: "initial".into(),
            provider_session_id: None,
            model: None,
            account: None,
            effort: None,
            permission_mode: None,
            parked_threads: Vec::new(),
            fast: false,
            commands: Vec::new(),
            context: None,
            subagents: Vec::new(),
            shells: Vec::new(),
            created_at: 123,
            status: SessionStatus::Idle,
        };
        store.create_session(&session).unwrap();
        session.title = "updated".into();
        session.status = SessionStatus::Running;
        session.provider_session_id = Some("remote".into());
        session.model = Some("model".into());
        session.provider = Provider::Codex;
        session.account = Some("acct".into());
        session.effort = Some(crate::Effort::Max);
        session.permission_mode = Some(crate::PermissionMode::Bypass);
        session.parked_threads = vec![crate::ParkedThread {
            provider: Provider::Claude,
            provider_session_id: "old".into(),
            synced_events: 4,
        }];
        store.update_session(&session).unwrap();
        let events = [
            SessionEvent::TurnStarted,
            SessionEvent::AssistantTextDelta {
                message_id: "m".into(),
                text: "partial".into(),
            },
            SessionEvent::AssistantMessage {
                message_id: "m".into(),
                text: "final".into(),
            },
            SessionEvent::ToolOutputDelta {
                call_id: "c".into(),
                text: "partial".into(),
            },
            SessionEvent::TurnInterrupted,
        ];
        store.append_events(session.id, &events[..3]).unwrap();
        store.append_events(session.id, &events[3..]).unwrap();
        drop(store);
        let store = EventStore::open(&path).unwrap();
        assert_eq!(store.list_sessions().unwrap(), vec![session.clone()]);
        assert_eq!(
            store.load_events(session.id).unwrap(),
            vec![events[0].clone(), events[2].clone(), events[4].clone()]
        );
        drop(store);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn append_events_batch_inserts_rows_with_consecutive_seqs() {
        let path =
            std::env::temp_dir().join(format!("panorama-session-{}.db", uuid::Uuid::new_v4()));
        let mut store = EventStore::open(&path).unwrap();
        let session = Session {
            id: SessionId::new(),
            provider: Provider::Claude,
            cwd: "project".into(),
            title: "batch".into(),
            provider_session_id: None,
            model: None,
            account: None,
            effort: None,
            permission_mode: None,
            parked_threads: Vec::new(),
            fast: false,
            commands: Vec::new(),
            context: None,
            subagents: Vec::new(),
            shells: Vec::new(),
            created_at: 123,
            status: SessionStatus::Idle,
        };
        store.create_session(&session).unwrap();
        let events = [
            SessionEvent::TurnStarted,
            SessionEvent::AssistantMessage {
                message_id: "m".into(),
                text: "final".into(),
            },
            SessionEvent::TurnInterrupted,
        ];
        let stored = store.append_events(session.id, &events).unwrap();
        assert_eq!(
            stored
                .iter()
                .map(|row| row.as_ref().expect("persisted event").seq)
                .collect::<Vec<u64>>(),
            vec![1, 2, 3]
        );
        assert_eq!(store.load_events(session.id).unwrap(), events.to_vec());
        drop(store);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn truncate_events_deletes_from_seq_onward() {
        let path =
            std::env::temp_dir().join(format!("panorama-session-{}.db", uuid::Uuid::new_v4()));
        let mut store = EventStore::open(&path).unwrap();
        let session = Session {
            id: SessionId::new(),
            provider: Provider::Claude,
            cwd: "project".into(),
            title: "truncate".into(),
            provider_session_id: None,
            model: None,
            account: None,
            effort: None,
            permission_mode: None,
            parked_threads: Vec::new(),
            fast: false,
            commands: Vec::new(),
            context: None,
            subagents: Vec::new(),
            shells: Vec::new(),
            created_at: 123,
            status: SessionStatus::Idle,
        };
        store.create_session(&session).unwrap();
        let events = vec![
            SessionEvent::UserMessage { text: "one".into(), images: vec![] },
            SessionEvent::TurnStarted,
            SessionEvent::UserMessage { text: "two".into(), images: vec![] },
            SessionEvent::TurnCompleted { usage: None, cost_usd: None },
        ];
        store.append_events(session.id, &events).unwrap();
        let deleted = store.truncate_events(session.id, 3).unwrap();
        assert_eq!(deleted, 2);
        let remaining = store.load_events(session.id).unwrap();
        assert_eq!(
            remaining,
            vec![events[0].clone(), events[1].clone()]
        );
        drop(store);
        std::fs::remove_file(path).unwrap();
    }
}
