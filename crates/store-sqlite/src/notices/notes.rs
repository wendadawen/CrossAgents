use crossagents_core::{CoreError, Note, NoteScope, RunId};

use crate::{SqliteStore, storage};

fn note_context(
    scope: NoteScope,
    run: Option<RunId>,
    work: Option<crossagents_core::WorkId>,
) -> String {
    match scope {
        NoteScope::Run => run.map(|id| id.to_string()).unwrap_or_default(),
        NoteScope::Team => work.map(|id| id.to_string()).unwrap_or_default(),
    }
}

fn scope_name(scope: NoteScope) -> &'static str {
    match scope {
        NoteScope::Run => "run",
        NoteScope::Team => "team",
    }
}

impl SqliteStore {
    pub(crate) async fn put_note_impl(&self, note: &Note) -> Result<(), CoreError> {
        sqlx::query(
            "INSERT INTO notes (scope, context_id, key, data) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(scope, context_id, key) DO UPDATE SET data = ?4",
        )
        .bind(scope_name(note.scope))
        .bind(note_context(note.scope, note.run_id, note.work_id))
        .bind(&note.key)
        .bind(serde_json::to_string(note).map_err(storage)?)
        .execute(&self.pool)
        .await
        .map_err(storage)?;
        Ok(())
    }

    pub(crate) async fn get_note_impl(
        &self,
        scope: NoteScope,
        run_id: Option<RunId>,
        work_id: Option<crossagents_core::WorkId>,
        key: &str,
    ) -> Result<Option<Note>, CoreError> {
        let data: Option<String> = sqlx::query_scalar(
            "SELECT data FROM notes WHERE scope = ?1 AND context_id = ?2 AND key = ?3",
        )
        .bind(scope_name(scope))
        .bind(note_context(scope, run_id, work_id))
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?;
        data.map(|d| serde_json::from_str(&d).map_err(storage))
            .transpose()
    }

    pub(crate) async fn list_notes_impl(
        &self,
        scope: NoteScope,
        run_id: Option<RunId>,
        work_id: Option<crossagents_core::WorkId>,
        prefix: &str,
    ) -> Result<Vec<Note>, CoreError> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT data FROM notes WHERE scope = ?1 AND (?4 OR context_id = ?2) AND substr(key, 1, length(?3)) = ?3 ORDER BY key",
        )
        .bind(scope_name(scope))
        .bind(note_context(scope, run_id, work_id))
        .bind(prefix)
        .bind(scope == NoteScope::Team && work_id.is_none())
        .fetch_all(&self.pool)
        .await
        .map_err(storage)?;
        rows.iter()
            .map(|d| serde_json::from_str(d).map_err(storage))
            .collect()
    }

    pub(crate) async fn delete_note_impl(
        &self,
        scope: NoteScope,
        run_id: Option<RunId>,
        work_id: Option<crossagents_core::WorkId>,
        key: &str,
    ) -> Result<(), CoreError> {
        sqlx::query("DELETE FROM notes WHERE scope = ?1 AND context_id = ?2 AND key = ?3")
            .bind(scope_name(scope))
            .bind(note_context(scope, run_id, work_id))
            .bind(key)
            .execute(&self.pool)
            .await
            .map_err(storage)?;
        Ok(())
    }
}
