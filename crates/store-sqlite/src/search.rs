use std::collections::{HashMap, HashSet};

use crossagents_core::{
    AgentId, CoreError, EventKind, MessageId, OutputStream, SessionSearchHit, SessionSearchQuery,
};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::{SqliteStore, storage, time_from};

const MAX_INDEXED_DOC_BYTES: usize = 128 * 1024;

impl SqliteStore {
    pub(super) async fn search_sessions_impl(
        &self,
        query: &SessionSearchQuery,
    ) -> Result<Vec<SessionSearchHit>, CoreError> {
        let trimmed = query.query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        self.sync_session_search_index().await?;

        let terms: Vec<String> = trimmed
            .split_whitespace()
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .take(8)
            .collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let limit = query.limit.clamp(1, 50);
        // Fetch extra candidates so post-filtering (cwd normalization / secondary terms) still yields `limit`.
        let fetch_limit = (limit * 4).min(200) as i64;
        let agent_filter = query.agent.map(|id| id.to_string());
        let archived_sql = if query.include_archived {
            ""
        } else {
            " AND a.archived_at IS NULL"
        };
        let cwd_norm = query.cwd.as_deref().map(normalize_path_for_match);

        let (long, short): (Vec<&str>, Vec<&str>) = terms
            .iter()
            .map(String::as_str)
            .partition(|t| t.chars().count() >= 3);

        let short_patterns: Vec<String> = short.iter().map(|s| like_pattern(s)).collect();
        let mut rows: Vec<SqliteRow> = Vec::new();
        if !long.is_empty() {
            let short_sql: String = (0..short_patterns.len())
                .map(|i| format!(" AND d.text LIKE ?{} ESCAPE '\\'", i + 4))
                .collect();
            let fts_and = long
                .iter()
                .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
                .collect::<Vec<_>>()
                .join(" AND ");
            let sql = format!(
                "SELECT d.id, d.agent_id, d.message_id, d.seq, d.role, d.ts, d.text,
                        a.name AS agent_name, a.topic AS agent_topic, a.cwd AS agent_cwd, a.archived_at AS agent_archived
                 FROM session_search_fts f
                 JOIN session_search_docs d ON d.id = f.id
                 JOIN agents a ON a.id = d.agent_id
                 WHERE session_search_fts MATCH ?1
                   AND (?2 IS NULL OR d.agent_id = ?2){archived_sql}{short_sql}
                 ORDER BY bm25(session_search_fts), d.seq DESC
                 LIMIT ?3"
            );
            rows = query_search_rows(
                &self.pool,
                &sql,
                &fts_and,
                &agent_filter,
                fetch_limit,
                &short_patterns,
            )
            .await?;

            if rows.is_empty() && long.len() > 1 {
                let fts_or = long
                    .iter()
                    .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
                    .collect::<Vec<_>>()
                    .join(" OR ");
                rows = query_search_rows(
                    &self.pool,
                    &sql,
                    &fts_or,
                    &agent_filter,
                    fetch_limit,
                    &short_patterns,
                )
                .await?;
            }
        } else if let Some((first_short, rest_short)) = short_patterns.split_first() {
            let extra_short_sql: String = (0..rest_short.len())
                .map(|i| format!(" AND d.text LIKE ?{} ESCAPE '\\'", i + 4))
                .collect();
            let sql = format!(
                "SELECT d.id, d.agent_id, d.message_id, d.seq, d.role, d.ts, d.text,
                        a.name AS agent_name, a.topic AS agent_topic, a.cwd AS agent_cwd, a.archived_at AS agent_archived
                 FROM session_search_docs d
                 JOIN agents a ON a.id = d.agent_id
                 WHERE d.text LIKE ?1 ESCAPE '\\'
                   AND (?2 IS NULL OR d.agent_id = ?2){archived_sql}{extra_short_sql}
                 ORDER BY d.seq DESC
                 LIMIT ?3"
            );
            rows = query_search_rows(
                &self.pool,
                &sql,
                first_short,
                &agent_filter,
                fetch_limit,
                rest_short,
            )
            .await?;
        }

        let term_refs: Vec<&str> = terms.iter().map(String::as_str).collect();
        let short_lower: Vec<String> = short.iter().map(|s| s.to_lowercase()).collect();
        let mut hits = Vec::new();
        for row in rows {
            if hits.len() >= limit {
                break;
            }
            let text: String = row.try_get("text").map_err(storage)?;
            if !short_lower.is_empty() {
                let lower = text.to_lowercase();
                if !short_lower.iter().all(|s| lower.contains(s.as_str())) {
                    continue;
                }
            }
            let agent_cwd: String = row.try_get("agent_cwd").map_err(storage)?;
            if let Some(ref want_cwd) = cwd_norm {
                let norm = normalize_path_for_match(&agent_cwd);
                if norm != *want_cwd && !norm.starts_with(&format!("{want_cwd}/")) {
                    continue;
                }
            }
            let agent_id_raw: String = row.try_get("agent_id").map_err(storage)?;
            let Ok(agent_id) = agent_id_raw.parse::<AgentId>() else {
                continue;
            };
            let message_id: Option<MessageId> = row
                .try_get::<Option<String>, _>("message_id")
                .map_err(storage)?
                .and_then(|s| s.parse().ok());
            let ts_raw: String = row.try_get("ts").map_err(storage)?;
            let ts = time_from(&ts_raw)?;
            let seq: i64 = row.try_get("seq").map_err(storage)?;
            let role: String = row.try_get("role").map_err(storage)?;
            let agent_name: String = row.try_get("agent_name").map_err(storage)?;
            let topic: Option<String> = row.try_get("agent_topic").map_err(storage)?;
            let archived: bool = row
                .try_get::<Option<String>, _>("agent_archived")
                .map_err(storage)?
                .is_some();

            hits.push(SessionSearchHit {
                agent_id,
                agent_name,
                topic,
                cwd: agent_cwd,
                archived,
                message_id,
                role,
                snippet: extract_snippet(&text, &term_refs, 180),
                ts,
                seq: seq.max(0) as u64,
            });
        }
        Ok(hits)
    }

    /// Incrementally brings `session_search_docs` and `session_search_fts` up to date with the
    /// latest `events.seq`. Batches streaming `agent.output` chunks per message in memory so
    /// catching up even thousands of chunks takes a single transaction and zero overhead on writes.
    async fn sync_session_search_index(&self) -> Result<(), CoreError> {
        let _sync_guard = self.search_sync.lock().await;
        let last_seq: i64 = sqlx::query_scalar(
            "SELECT CAST(value AS INTEGER) FROM session_search_meta WHERE key = 'last_seq'",
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(storage)?
        .unwrap_or(0);
        let max_seq: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(seq), 0) FROM events")
            .fetch_one(&self.pool)
            .await
            .map_err(storage)?;
        if last_seq >= max_seq {
            return Ok(());
        }

        // Seed the active turn's message_id per agent so output chunks arriving after `last_seq`
        // attach to the right turn even when `agent.turn_started` was in an earlier sync.
        let mut active_turn: HashMap<AgentId, MessageId> = HashMap::new();
        if last_seq > 0 {
            let prev_turns = sqlx::query(
                "SELECT e.agent_id, e.type, e.seq, e.data
                 FROM events e
                 JOIN (
                     SELECT agent_id, type, MAX(seq) AS max_seq
                     FROM events
                     WHERE seq <= ?1
                       AND agent_id IS NOT NULL
                       AND type IN ('agent.turn_started', 'agent.turn_completed', 'agent.input')
                     GROUP BY agent_id, type
                 ) latest ON e.seq = latest.max_seq",
            )
            .bind(last_seq)
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?;

            #[derive(Default)]
            struct AgentTurnState {
                turn_started: Option<(i64, MessageId)>,
                turn_completed_seq: Option<i64>,
                input: Option<(i64, MessageId)>,
            }

            let mut per_agent: HashMap<AgentId, AgentTurnState> = HashMap::new();
            for row in prev_turns {
                let agent_raw: String = row.try_get("agent_id").map_err(storage)?;
                let Ok(aid) = agent_raw.parse::<AgentId>() else {
                    continue;
                };
                let event_type: String = row.try_get("type").map_err(storage)?;
                let seq: i64 = row.try_get("seq").map_err(storage)?;
                let entry = per_agent.entry(aid).or_default();
                if event_type == "agent.turn_completed" {
                    entry.turn_completed_seq = Some(seq);
                    continue;
                }
                let raw: String = row.try_get("data").map_err(storage)?;
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else {
                    continue;
                };
                let Some(mid) = v
                    .get("message_id")
                    .and_then(|x| x.as_str())
                    .and_then(|s| s.parse::<MessageId>().ok())
                else {
                    continue;
                };
                match event_type.as_str() {
                    "agent.turn_started" => entry.turn_started = Some((seq, mid)),
                    "agent.input" => entry.input = Some((seq, mid)),
                    _ => {}
                }
            }
            // Only what happened after the last completion can still be the active turn.
            for (aid, state) in per_agent {
                let after_completion = |seq: i64| state.turn_completed_seq.is_none_or(|done| seq > done);
                let live_start = state.turn_started.filter(|&(seq, _)| after_completion(seq));
                let live_input = state.input.filter(|&(seq, _)| after_completion(seq));
                if let Some((_, mid)) = live_start.or(live_input) {
                    active_turn.insert(aid, mid);
                }
            }
        }

        let mut cursor = last_seq;
        while cursor < max_seq {
            let batch = sqlx::query(
                "SELECT seq, ts, type, data FROM events
                 WHERE seq > ?1 AND seq <= ?2
                 ORDER BY seq LIMIT 4000",
            )
            .bind(cursor)
            .bind(max_seq)
            .fetch_all(&self.pool)
            .await
            .map_err(storage)?;
            let Some(last) = batch.last() else {
                break;
            };
            let batch_end: i64 = last.try_get("seq").map_err(storage)?;

            struct DocDelta {
                agent_id: String,
                message_id: Option<String>,
                seq: i64,
                role: &'static str,
                ts: String,
                text: String,
                append: bool,
            }

            let mut deltas: HashMap<String, DocDelta> = HashMap::new();
            // Documents whose source went away (a cleared topic).
            let mut removals: HashSet<String> = HashSet::new();
            for row in batch {
                let event_type: String = row.try_get("type").map_err(storage)?;
                if event_type != "agent.input"
                    && event_type != "agent.turn_started"
                    && event_type != "agent.turn_completed"
                    && event_type != "agent.output"
                    && event_type != "agent.updated"
                {
                    continue;
                }
                let seq: i64 = row.try_get("seq").map_err(storage)?;
                let ts: String = row.try_get("ts").map_err(storage)?;
                let raw_data: String = row.try_get("data").map_err(storage)?;
                let Ok(data) = serde_json::from_str::<serde_json::Value>(&raw_data) else {
                    continue;
                };
                let wrapped = serde_json::json!({ "type": event_type, "data": data });
                let Ok(kind) = serde_json::from_value::<EventKind>(wrapped) else {
                    continue;
                };
                match kind {
                    EventKind::AgentTurnStarted { id, message_id } => {
                        active_turn.insert(id, message_id);
                    }
                    EventKind::AgentTurnCompleted { id, .. } => {
                        active_turn.remove(&id);
                    }
                    EventKind::AgentInput {
                        id,
                        message_id,
                        text,
                        ..
                    } => {
                        active_turn.entry(id).or_insert(message_id);
                        if text.trim().is_empty() {
                            continue;
                        }
                        let doc_id = format!("in:{id}:{message_id}");
                        deltas.insert(
                            doc_id,
                            DocDelta {
                                agent_id: id.to_string(),
                                message_id: Some(message_id.to_string()),
                                seq,
                                role: "user",
                                ts,
                                text: truncate_utf8(&text, MAX_INDEXED_DOC_BYTES).to_owned(),
                                append: false,
                            },
                        );
                    }
                    EventKind::AgentOutput {
                        id,
                        stream: OutputStream::Text,
                        text,
                    } => {
                        if text.is_empty() {
                            continue;
                        }
                        let msg_id = active_turn.get(&id).copied();
                        let doc_id = match msg_id {
                            Some(mid) => format!("out:{id}:{mid}"),
                            None => format!("out:{id}:unattributed"),
                        };
                        deltas
                            .entry(doc_id)
                            .and_modify(|d| {
                                if d.text.len() < MAX_INDEXED_DOC_BYTES {
                                    let room = MAX_INDEXED_DOC_BYTES - d.text.len();
                                    d.text.push_str(truncate_utf8(&text, room));
                                }
                                d.seq = seq;
                                d.ts = ts.clone();
                            })
                            .or_insert_with(|| DocDelta {
                                agent_id: id.to_string(),
                                message_id: msg_id.map(|m| m.to_string()),
                                seq,
                                role: "assistant",
                                ts,
                                text: truncate_utf8(&text, MAX_INDEXED_DOC_BYTES).to_owned(),
                                append: true,
                            });
                    }
                    EventKind::AgentUpdated { agent } => {
                        let doc_id = format!("topic:{}", agent.id);
                        let topic = agent.topic.as_deref().filter(|t| !t.trim().is_empty());
                        let Some(topic) = topic else {
                            deltas.remove(&doc_id);
                            removals.insert(doc_id);
                            continue;
                        };
                        removals.remove(&doc_id);
                        deltas.insert(
                            doc_id,
                            DocDelta {
                                agent_id: agent.id.to_string(),
                                message_id: None,
                                seq,
                                role: "topic",
                                ts,
                                text: truncate_utf8(topic, 2048).to_owned(),
                                append: false,
                            },
                        );
                    }
                    _ => {}
                }
            }

            let mut tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(storage)?;
            for doc_id in removals {
                sqlx::query("DELETE FROM session_search_docs WHERE id = ?")
                    .bind(&doc_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(storage)?;
                sqlx::query("DELETE FROM session_search_fts WHERE id = ?")
                    .bind(&doc_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(storage)?;
            }
            let mut live_agents: HashMap<String, bool> = HashMap::new();
            for (doc_id, delta) in deltas {
                let exists = match live_agents.get(&delta.agent_id) {
                    Some(&ok) => ok,
                    None => {
                        let ok: bool = sqlx::query_scalar::<_, i64>(
                            "SELECT EXISTS(SELECT 1 FROM agents WHERE id = ?)",
                        )
                        .bind(&delta.agent_id)
                        .fetch_one(&mut *tx)
                        .await
                        .map_err(storage)?
                            != 0;
                        live_agents.insert(delta.agent_id.clone(), ok);
                        ok
                    }
                };
                if !exists {
                    continue;
                }
                let mut fts_unchanged = false;
                let final_text = if delta.append {
                    let prev: Option<String> =
                        sqlx::query_scalar("SELECT text FROM session_search_docs WHERE id = ?")
                            .bind(&doc_id)
                            .fetch_optional(&mut *tx)
                            .await
                            .map_err(storage)?;
                    if let Some(mut existing) = prev {
                        let before_len = existing.len();
                        if before_len < MAX_INDEXED_DOC_BYTES {
                            let room = MAX_INDEXED_DOC_BYTES - before_len;
                            existing.push_str(truncate_utf8(&delta.text, room));
                        }
                        fts_unchanged = existing.len() == before_len;
                        existing
                    } else {
                        delta.text
                    }
                } else {
                    delta.text
                };

                sqlx::query(
                    "INSERT INTO session_search_docs (id, agent_id, message_id, seq, role, ts, text)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(id) DO UPDATE SET
                       seq = excluded.seq,
                       ts = excluded.ts,
                       text = excluded.text",
                )
                .bind(&doc_id)
                .bind(&delta.agent_id)
                .bind(&delta.message_id)
                .bind(delta.seq)
                .bind(delta.role)
                .bind(&delta.ts)
                .bind(&final_text)
                .execute(&mut *tx)
                .await
                .map_err(storage)?;

                if !fts_unchanged {
                    sqlx::query("DELETE FROM session_search_fts WHERE id = ?")
                        .bind(&doc_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(storage)?;
                    sqlx::query("INSERT INTO session_search_fts (id, text) VALUES (?, ?)")
                        .bind(&doc_id)
                        .bind(&final_text)
                        .execute(&mut *tx)
                        .await
                        .map_err(storage)?;
                }
            }

            sqlx::query(
                "INSERT INTO session_search_meta (key, value) VALUES ('last_seq', ?)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )
            .bind(batch_end.to_string())
            .execute(&mut *tx)
            .await
            .map_err(storage)?;
            tx.commit().await.map_err(storage)?;
            cursor = batch_end;
        }
        Ok(())
    }
}

async fn query_search_rows(
    pool: &sqlx::SqlitePool,
    sql: &str,
    primary_match: &str,
    agent_filter: &Option<String>,
    fetch_limit: i64,
    extra_short_patterns: &[String],
) -> Result<Vec<SqliteRow>, CoreError> {
    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(primary_match)
        .bind(agent_filter)
        .bind(fetch_limit);
    for pattern in extra_short_patterns {
        query = query.bind(pattern);
    }
    query.fetch_all(pool).await.map_err(storage)
}

fn like_pattern(term: &str) -> String {
    format!(
        "%{}%",
        term.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}

fn normalize_path_for_match(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn extract_snippet(text: &str, terms: &[&str], max_chars: usize) -> String {
    // Collapse whitespace so multi-line messages read cleanly in search results.
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = collapsed.chars().collect();
    if chars.len() <= max_chars {
        return collapsed;
    }
    let lower_chars: Vec<char> = collapsed.to_lowercase().chars().collect();
    let mut hit_pos: Option<usize> = None;
    for term in terms {
        let needle: Vec<char> = term.to_lowercase().chars().collect();
        if needle.is_empty() || needle.len() > lower_chars.len() {
            continue;
        }
        if let Some(pos) = lower_chars
            .windows(needle.len())
            .position(|w| w == needle.as_slice())
        {
            hit_pos = Some(match hit_pos {
                Some(prev) => prev.min(pos),
                None => pos,
            });
        }
    }
    let anchor = hit_pos.unwrap_or(0);
    let half = max_chars / 2;
    let start = anchor.saturating_sub(half);
    let end = (start + max_chars).min(chars.len());
    let start = end.saturating_sub(max_chars);
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out
}
