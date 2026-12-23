use std::path::Path;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;

use crate::{Session, SessionEvent, SessionId};

const SCHEMA_VERSION: i64 = 5;
const USER_MESSAGE_PREFIX: &str = r#"{"type":"user_message","#;
const CHECKPOINT_PREFIX: &str = r#"{"type":"checkpoint","#;
const REASONING_PREFIX: &str = r#"{"type":"reasoning","#;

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

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub session_id: String,
    pub title: String,
    pub provider: String,
    pub cwd: String,
    pub seq: u64,
    pub role: String,
    pub snippet: String,
    pub at: i64,
}

fn searchable_message(event: &SessionEvent) -> Option<(&'static str, &str)> {
    match event {
        SessionEvent::UserMessage { text, .. } => Some(("user", text)),
        SessionEvent::AssistantMessage { text, .. } => Some(("assistant", text)),
        _ => None,
    }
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

    pub fn last_interaction_times(&self) -> Result<Vec<(SessionId, i64)>, StoreError> {
        let mut sessions = self.conn.prepare("SELECT id FROM sessions")?;
        let mut newest_first = self
            .conn
            .prepare("SELECT at, payload FROM events WHERE session_id = ?1 ORDER BY seq DESC")?;
        let ids = sessions
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut times = Vec::new();
        for raw_id in ids {
            let Ok(id) = raw_id.parse() else {
                continue;
            };
            let mut rows = newest_first.query([&raw_id])?;
            while let Some(row) = rows.next()? {
                let payload = row.get::<_, String>(1)?;
                if serde_json::from_str::<SessionEvent>(&payload).is_ok_and(|event| event.is_interaction()) {
                    times.push((id, row.get(0)?));
                    break;
                }
            }
        }
        Ok(times)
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
            let (seq, at, rowid): (u64, i64, i64) = tx.query_row(
                "INSERT INTO events (session_id, seq, at, payload)
                 VALUES (?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM events WHERE session_id = ?1), CAST(unixepoch('subsec') * 1000 AS INTEGER), ?2)
                 RETURNING seq, at, rowid",
                params![id, serde_json::to_string(event)?],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            if let Some((role, text)) = searchable_message(event) {
                tx.execute(
                    "INSERT INTO message_search (rowid, session_id, seq, role, at, body)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![rowid, id, seq, role, at, text],
                )?;
            }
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

    pub fn count_user_messages(&self, session_id: SessionId) -> Result<usize, StoreError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM events
             WHERE session_id = ?1 AND substr(payload, 1, ?2) = ?3",
            params![session_id.to_string(), USER_MESSAGE_PREFIX.len() as i64, USER_MESSAGE_PREFIX],
            |row| row.get(0),
        )?;
        Ok(count as usize)
    }

    pub fn has_checkpoint(&self, session_id: SessionId, turn: usize) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM events
             WHERE session_id = ?1 AND substr(payload, 1, ?2) = ?3
               AND json_extract(payload, '$.turn') = ?4)",
            params![session_id.to_string(), CHECKPOINT_PREFIX.len() as i64, CHECKPOINT_PREFIX, turn as i64],
            |row| row.get(0),
        )?)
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
        let id = session_id.to_string();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rowids = event_rowids(&tx, &id, Some(from_seq))?;
        let deleted = tx.execute(
            "DELETE FROM events WHERE session_id = ?1 AND seq >= ?2",
            params![id, from_seq],
        )?;
        delete_search_rows(&tx, &rowids)?;
        tx.commit()?;
        Ok(deleted as u64)
    }

    pub fn delete_session(&mut self, session_id: SessionId) -> Result<(), StoreError> {
        let id = session_id.to_string();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rowids = event_rowids(&tx, &id, None)?;
        tx.execute("DELETE FROM events WHERE session_id = ?1", [&id])?;
        delete_search_rows(&tx, &rowids)?;
        tx.execute("DELETE FROM sessions WHERE id = ?1", [&id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn search_messages(
        &self,
        query: &str,
        cwd: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SearchHit>, StoreError> {
        let trimmed = query.trim();
        let pattern = format!("\"{}\"", trimmed.replace('"', "\"\""));
        let mut hits = self.conn.prepare(
            "SELECT message_search.session_id,
                    json_extract(sessions.payload, '$.title'),
                    json_extract(sessions.payload, '$.provider'),
                    json_extract(sessions.payload, '$.cwd'),
                    message_search.seq,
                    message_search.role,
                    message_search.body,
                    message_search.at
             FROM message_search
             JOIN sessions ON sessions.id = message_search.session_id
             WHERE message_search MATCH ?1
               AND (?2 IS NULL OR json_extract(sessions.payload, '$.cwd') = ?2)
             ORDER BY message_search.at DESC
             LIMIT ?3",
        )?;
        let rows = hits.query_map(params![pattern, cwd, limit as i64], |row| {
            search_hit_row(row, trimmed)
        })?;
        let mut results = Vec::new();
        for row in rows {
            results.push(row?);
        }
        Ok(results)
    }
}

fn search_hit_row(row: &rusqlite::Row, query: &str) -> rusqlite::Result<SearchHit> {
    let body: String = row.get(6)?;
    Ok(SearchHit {
        session_id: row.get(0)?,
        title: row.get(1)?,
        provider: row.get(2)?,
        cwd: row.get(3)?,
        seq: row.get(4)?,
        role: row.get(5)?,
        snippet: make_snippet(&body, query),
        at: row.get(7)?,
    })
}

const SNIPPET_WINDOW: usize = 80;

fn make_snippet(body: &str, query: &str) -> String {
    let chars: Vec<char> = body.chars().collect();
    let query_chars: Vec<char> = query.to_lowercase().chars().collect();
    let lower: Vec<char> = body.to_lowercase().chars().collect();
    let found = find_subsequence(&lower, &query_chars);
    let (start, end) = match found {
        Some(pos) => {
            let s = pos.saturating_sub(SNIPPET_WINDOW);
            let e = (pos + query_chars.len()).min(chars.len());
            (s, e)
        }
        None => (0, SNIPPET_WINDOW.min(chars.len())),
    };
    let mut out = String::new();
    if start > 0 {
        out.push_str("...");
    }
    for i in start..end {
        if found == Some(i) {
            out.push('\u{1}');
        }
        out.push(chars[i]);
        if let Some(pos) = found {
            if i + 1 == pos + query_chars.len() {
                out.push('\u{2}');
            }
        }
    }
    if end < chars.len() {
        out.push_str("...");
    }
    out
}

fn find_subsequence(haystack: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    (0..=haystack.len() - needle.len())
        .find(|&start| haystack[start..start + needle.len()] == *needle)
}

fn event_rowids(
    conn: &Connection,
    session_id: &str,
    from_seq: Option<u64>,
) -> Result<Vec<i64>, StoreError> {
    let mut stmt = match from_seq {
        Some(_) => conn.prepare(
            "SELECT rowid FROM events WHERE session_id = ?1 AND seq >= ?2",
        )?,
        None => conn.prepare("SELECT rowid FROM events WHERE session_id = ?1")?,
    };
    let mut rowids = Vec::new();
    if let Some(from_seq) = from_seq {
        for row in stmt.query_map(params![session_id, from_seq], |row| row.get::<_, i64>(0))? {
            rowids.push(row?);
        }
    } else {
        for row in stmt.query_map([session_id], |row| row.get::<_, i64>(0))? {
            rowids.push(row?);
        }
    }
    Ok(rowids)
}

fn delete_search_rows(conn: &Connection, rowids: &[i64]) -> Result<(), StoreError> {
    for rowid in rowids {
        conn.execute("DELETE FROM message_search WHERE rowid = ?1", [rowid])?;
    }
    Ok(())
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
    if version < 4 {
        tx.execute_batch(
            "CREATE VIRTUAL TABLE message_search USING fts5(
                 session_id UNINDEXED,
                 seq UNINDEXED,
                 role UNINDEXED,
                 at UNINDEXED,
                 body,
                 tokenize = 'trigram'
             );
             INSERT INTO message_search (rowid, session_id, seq, role, at, body)
             SELECT rowid, session_id, seq,
                    CASE json_extract(payload, '$.type')
                         WHEN 'user_message' THEN 'user'
                         ELSE 'assistant'
                    END,
                    at,
                    json_extract(payload, '$.text')
             FROM events
             WHERE json_extract(payload, '$.type') IN ('user_message', 'assistant_message');"
        )?;
    }
    let compacted = if version < 5 { compact_reasoning_runs(&tx)? } else { 0 };
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    if compacted > 0 {
        conn.execute_batch("VACUUM")?;
    }
    Ok(())
}

struct ReasoningRun {
    rowid: i64,
    session_id: String,
    event: SessionEvent,
    absorbed: bool,
}

fn finish_run(run: Option<ReasoningRun>, merged: &mut Vec<(i64, String)>) -> Result<(), StoreError> {
    if let Some(run) = run.filter(|run| run.absorbed) {
        merged.push((run.rowid, serde_json::to_string(&run.event)?));
    }
    Ok(())
}

fn compact_reasoning_runs(conn: &Connection) -> Result<usize, StoreError> {
    let mut merged: Vec<(i64, String)> = Vec::new();
    let mut absorbed_rowids: Vec<i64> = Vec::new();
    {
        let mut select =
            conn.prepare("SELECT rowid, session_id, payload FROM events ORDER BY session_id, seq")?;
        let mut rows = select.query([])?;
        let mut run: Option<ReasoningRun> = None;
        while let Some(row) = rows.next()? {
            let rowid: i64 = row.get(0)?;
            let session_id: String = row.get(1)?;
            let payload: String = row.get(2)?;
            let event = match payload.starts_with(REASONING_PREFIX) {
                true => serde_json::from_str::<SessionEvent>(&payload).ok(),
                false => None,
            };
            if let (Some(event), Some(head)) = (&event, run.as_mut()) {
                if head.session_id == session_id && head.event.absorb_reasoning(event) {
                    head.absorbed = true;
                    absorbed_rowids.push(rowid);
                    continue;
                }
            }
            finish_run(run.take(), &mut merged)?;
            run = event.map(|event| ReasoningRun { rowid, session_id, event, absorbed: false });
        }
        finish_run(run, &mut merged)?;
    }
    let mut update = conn.prepare("UPDATE events SET payload = ?2 WHERE rowid = ?1")?;
    for (rowid, payload) in &merged {
        update.execute(params![rowid, payload])?;
    }
    let mut delete = conn.prepare("DELETE FROM events WHERE rowid = ?1")?;
    for rowid in &absorbed_rowids {
        delete.execute([rowid])?;
    }
    Ok(absorbed_rowids.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Provider, SessionStatus};
    use std::time::Duration;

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
            mcp_servers: Vec::new(),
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
    fn driver_startup_events_do_not_refresh_the_last_interaction() {
        let path =
            std::env::temp_dir().join(format!("panorama-session-{}.db", uuid::Uuid::new_v4()));
        let mut store = EventStore::open(&path).unwrap();
        let add_session = |store: &EventStore| {
            let id = SessionId::new();
            let payload = format!(
                r#"{{"id":"{id}","provider":"claude","cwd":"p","title":"t","provider_session_id":null,"model":null,"created_at":1,"status":"idle"}}"#
            );
            store
                .conn
                .execute("INSERT INTO sessions (id, payload) VALUES (?1, ?2)", params![id.to_string(), payload])
                .unwrap();
            id
        };
        let talked = add_session(&store);
        let untouched = add_session(&store);
        let startup = SessionEvent::HookPhase { hook: None };
        let message = SessionEvent::UserMessage { text: "hi".into(), images: Vec::new() };
        store.append_events(talked, &[message, startup.clone()]).unwrap();
        store.append_events(untouched, &[startup]).unwrap();
        store.conn.execute("UPDATE events SET at = seq * 1000", []).unwrap();

        assert_eq!(store.last_interaction_times().unwrap(), vec![(talked, 1000)]);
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
            mcp_servers: Vec::new(),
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

    fn make_session(provider: Provider, cwd: &str, title: &str) -> Session {
        Session {
            id: SessionId::new(),
            provider,
            cwd: cwd.into(),
            title: title.into(),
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
            mcp_servers: Vec::new(),
            created_at: 123,
            status: SessionStatus::Idle,
        }
    }

    #[test]
    fn migration_backfills_search_index_from_existing_events() {
        let path =
            std::env::temp_dir().join(format!("panorama-session-{}.db", uuid::Uuid::new_v4()));
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY NOT NULL, payload TEXT NOT NULL);
             CREATE TABLE events (
                 session_id TEXT NOT NULL REFERENCES sessions(id),
                 seq INTEGER NOT NULL,
                 at INTEGER NOT NULL,
                 payload TEXT NOT NULL,
                 PRIMARY KEY (session_id, seq)
             );
             PRAGMA user_version = 3;",
        )
        .unwrap();
        let session = make_session(Provider::Claude, "D:/proj", "legacy");
        conn.execute(
            "INSERT INTO sessions (id, payload) VALUES (?1, ?2)",
            params![session.id.to_string(), serde_json::to_string(&session).unwrap()],
        )
        .unwrap();
        let events = vec![
            SessionEvent::UserMessage { text: "find the widget".into(), images: vec![] },
            SessionEvent::AssistantMessage { message_id: "m".into(), text: "the widget is here".into() },
            SessionEvent::TurnStarted,
            SessionEvent::Notice { text: "ignored".into() },
        ];
        for (index, event) in events.iter().enumerate() {
            conn.execute(
                "INSERT INTO events (session_id, seq, at, payload) VALUES (?1, ?2, ?3, ?4)",
                params![session.id.to_string(), index as i64 + 1, 1_000 + index as i64, serde_json::to_string(event).unwrap()],
            )
            .unwrap();
        }
        drop(conn);
        let store = EventStore::open(&path).unwrap();
        let hits = store.search_messages("widget", None, 50).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].role, "assistant");
        assert_eq!(hits[0].session_id, session.id.to_string());
        assert_eq!(hits[0].title, "legacy");
        assert_eq!(hits[0].provider, "claude");
        assert_eq!(hits[0].cwd, "D:/proj");
        assert!(hits.iter().all(|hit| hit.snippet.contains('\u{1}') && hit.snippet.contains('\u{2}')));
        drop(store);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn search_index_follows_insert_truncate_and_delete() {
        let path =
            std::env::temp_dir().join(format!("panorama-session-{}.db", uuid::Uuid::new_v4()));
        let mut store = EventStore::open(&path).unwrap();
        let session = make_session(Provider::Codex, "D:/proj", "index");
        store.create_session(&session).unwrap();
        let events = vec![
            SessionEvent::UserMessage { text: "zebra crossing".into(), images: vec![] },
            SessionEvent::AssistantMessage { message_id: "m".into(), text: "zebras roam".into() },
        ];
        store.append_events(session.id, &events).unwrap();
        assert_eq!(store.search_messages("zebra", None, 50).unwrap().len(), 2);

        store.truncate_events(session.id, 2).unwrap();
        assert_eq!(store.search_messages("zebra", None, 50).unwrap().len(), 1);

        store.append_events(session.id, &[SessionEvent::UserMessage { text: "zebra again".into(), images: vec![] }]).unwrap();
        assert_eq!(store.search_messages("zebra", None, 50).unwrap().len(), 2);

        store.delete_session(session.id).unwrap();
        assert_eq!(store.search_messages("zebra", None, 50).unwrap().len(), 0);
        drop(store);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn search_treats_fts_syntax_in_user_input_as_literal_text() {
        let path =
            std::env::temp_dir().join(format!("panorama-session-{}.db", uuid::Uuid::new_v4()));
        let mut store = EventStore::open(&path).unwrap();
        let session = make_session(Provider::Claude, "D:/proj", "syntax");
        store.create_session(&session).unwrap();
        store
            .append_events(
                session.id,
                &[SessionEvent::UserMessage { text: "say \"hi\" AND NOT (foo) * bar:baz".into(), images: vec![] }],
            )
            .unwrap();
        for query in ["\"", "\"\"", "AND", "(", ")", "*", "foo OR", "NEAR(", "col:x", "-", "^", "a", "''", "\\"] {
            store.search_messages(query, None, 50).unwrap();
        }
        assert_eq!(store.search_messages("\"hi\" AND NOT (foo)", None, 50).unwrap().len(), 1);
        assert_eq!(store.search_messages("bar:baz", None, 50).unwrap().len(), 1);
        drop(store);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn search_orders_by_recency_and_filters_by_cwd() {
        let path =
            std::env::temp_dir().join(format!("panorama-session-{}.db", uuid::Uuid::new_v4()));
        let mut store = EventStore::open(&path).unwrap();
        let older = make_session(Provider::Claude, "D:/old", "older");
        let newer = make_session(Provider::Claude, "D:/new", "newer");
        store.create_session(&older).unwrap();
        store.create_session(&newer).unwrap();
        store.append_events(
            older.id,
            &[SessionEvent::UserMessage { text: "needle in old".into(), images: vec![] }],
        )
        .unwrap();
        std::thread::sleep(Duration::from_millis(5));
        store.append_events(
            newer.id,
            &[SessionEvent::UserMessage { text: "needle in new".into(), images: vec![] }],
        )
        .unwrap();

        let hits = store.search_messages("needle", None, 50).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].session_id, newer.id.to_string());
        assert_eq!(hits[1].session_id, older.id.to_string());

        let scoped = store.search_messages("needle", Some("D:/new"), 50).unwrap();
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].session_id, newer.id.to_string());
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
            mcp_servers: Vec::new(),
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

    fn reasoning(id: &str, text: &str) -> SessionEvent {
        SessionEvent::Reasoning { message_id: id.into(), text: Some(text.into()), tokens: None }
    }

    #[test]
    fn counts_user_messages_and_finds_checkpoints_per_turn() {
        let path =
            std::env::temp_dir().join(format!("panorama-session-{}.db", uuid::Uuid::new_v4()));
        let mut store = EventStore::open(&path).unwrap();
        let session = make_session(Provider::Custom, "D:/proj", "count");
        store.create_session(&session).unwrap();
        store
            .append_events(
                session.id,
                &[
                    SessionEvent::UserMessage { text: "one".into(), images: vec![] },
                    SessionEvent::AssistantMessage { message_id: "m".into(), text: "user_message".into() },
                    SessionEvent::Checkpoint { turn: 0, files: 1, added: 1, removed: 0 },
                    SessionEvent::UserMessage { text: "two".into(), images: vec![] },
                ],
            )
            .unwrap();
        assert_eq!(store.count_user_messages(session.id).unwrap(), 2);
        assert!(store.has_checkpoint(session.id, 0).unwrap());
        assert!(!store.has_checkpoint(session.id, 1).unwrap());
        drop(store);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn migration_compacts_adjacent_reasoning_deltas_per_message() {
        let path =
            std::env::temp_dir().join(format!("panorama-session-{}.db", uuid::Uuid::new_v4()));
        let mut store = EventStore::open(&path).unwrap();
        let first = make_session(Provider::Custom, "D:/proj", "first");
        let second = make_session(Provider::Custom, "D:/proj", "second");
        store.create_session(&first).unwrap();
        store.create_session(&second).unwrap();
        store
            .append_events(
                first.id,
                &[
                    reasoning("m1", "th"),
                    reasoning("m1", "in"),
                    reasoning("m1", "k"),
                    reasoning("m2", "x"),
                    SessionEvent::AssistantMessage { message_id: "m2".into(), text: "done".into() },
                    reasoning("m2", "y"),
                ],
            )
            .unwrap();
        store.append_events(second.id, &[reasoning("m1", "a"), reasoning("m1", "b")]).unwrap();
        drop(store);
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", 4).unwrap();
        drop(conn);

        let store = EventStore::open(&path).unwrap();
        assert_eq!(
            store.load_events(first.id).unwrap(),
            vec![
                reasoning("m1", "think"),
                reasoning("m2", "x"),
                SessionEvent::AssistantMessage { message_id: "m2".into(), text: "done".into() },
                reasoning("m2", "y"),
            ]
        );
        assert_eq!(store.load_events(second.id).unwrap(), vec![reasoning("m1", "ab")]);
        assert_eq!(
            store.load_stored_events(first.id).unwrap().iter().map(|row| row.seq).collect::<Vec<u64>>(),
            vec![1, 4, 5, 6]
        );
        drop(store);
        std::fs::remove_file(path).unwrap();
    }
}
