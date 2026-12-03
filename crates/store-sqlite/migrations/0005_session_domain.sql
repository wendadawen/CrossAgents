-- An old ungrouped round gets its own group once, retaining the round and lead IDs.
INSERT INTO works (id, created_at, updated_at, archived_at, data)
SELECT r.id, r.created_at, r.updated_at, NULL, json_object(
    'id', r.id, 'title', json_extract(r.data, '$.title'),
    'repo', json_extract(r.data, '$.repo'), 'lead', json_extract(r.data, '$.planner'),
    'team', json((SELECT json_group_array(value) FROM (
        SELECT value FROM json_each(r.data, '$.config.team')
        UNION SELECT json_extract(r.data, '$.config.worker')
        UNION SELECT json_extract(r.data, '$.config.reviewer')
    ) WHERE value IS NOT NULL AND value != json_extract(r.data, '$.planner'))),
    'created_at', r.created_at, 'updated_at', r.updated_at
)
FROM runs AS r WHERE json_extract(r.data, '$.work_id') IS NULL;
UPDATE runs SET data = json_set(data, '$.work_id', id)
WHERE json_extract(data, '$.work_id') IS NULL;
UPDATE run_history SET work_id = run_id, data = json_set(data, '$.work_id', run_id)
WHERE work_id IS NULL AND EXISTS (SELECT 1 FROM works WHERE id = run_history.run_id);

-- Preserve legacy session ids and history. Only persisted membership makes an existing
-- session a team session. This migration runs once in SQLx's migration transaction.
ALTER TABLE agents ADD COLUMN session_domain TEXT NOT NULL DEFAULT 'solo'
    CHECK (session_domain IN ('solo', 'team'));

UPDATE agents SET session_domain = 'team' WHERE id IN (
    SELECT json_extract(data, '$.lead') FROM works
    UNION SELECT member.value FROM works, json_each(works.data, '$.team') AS member
    UNION SELECT json_extract(data, '$.planner') FROM runs
    UNION SELECT json_extract(data, '$.config.worker') FROM runs
    UNION SELECT json_extract(data, '$.config.reviewer') FROM runs
    UNION SELECT member.value FROM runs, json_each(runs.data, '$.config.team') AS member
    UNION SELECT json_extract(data, '$.assignee') FROM tasks
    UNION SELECT json_extract(data, '$.reviewer') FROM tasks
    UNION SELECT agent_id FROM agent_claims
);

ALTER TABLE agents ADD COLUMN team_work_id TEXT;
-- A live execution claim is the strongest persisted ownership evidence.
UPDATE agents SET team_work_id = (
    SELECT json_extract(r.data, '$.work_id') FROM agent_claims AS c
    JOIN runs AS r ON r.id = c.run_id
    WHERE c.agent_id = agents.id AND r.status NOT IN ('completed', 'failed', 'cancelled')
) WHERE session_domain = 'team';
UPDATE agents SET team_work_id = (
    SELECT w.id FROM works AS w
    WHERE json_extract(w.data, '$.lead') = agents.id
       OR EXISTS (SELECT 1 FROM json_each(w.data, '$.team') WHERE value = agents.id)
    ORDER BY (w.archived_at IS NULL) DESC, w.updated_at DESC, w.id DESC LIMIT 1
) WHERE session_domain = 'team' AND team_work_id IS NULL;

-- Historic executors can outlive their roster seat; preserve their original group association.
UPDATE agents SET team_work_id = (
    SELECT json_extract(r.data, '$.work_id') FROM runs AS r
    WHERE json_extract(r.data, '$.work_id') IS NOT NULL AND (
        json_extract(r.data, '$.planner') = agents.id
        OR json_extract(r.data, '$.config.worker') = agents.id
        OR json_extract(r.data, '$.config.reviewer') = agents.id
        OR EXISTS (SELECT 1 FROM json_each(r.data, '$.config.team') WHERE value = agents.id)
        OR EXISTS (SELECT 1 FROM tasks AS t WHERE t.run_id = r.id AND (
            json_extract(t.data, '$.assignee') = agents.id OR json_extract(t.data, '$.reviewer') = agents.id
        ))
    )
    ORDER BY r.updated_at DESC, r.id DESC LIMIT 1
) WHERE session_domain = 'team' AND team_work_id IS NULL;

-- Product identity is assigned only at insertion. Ownership can be assigned once, in
-- the transaction that creates the group or adds a newly created teammate.
CREATE TRIGGER agents_session_identity_immutable
BEFORE UPDATE OF session_domain, team_work_id ON agents
WHEN NEW.session_domain != OLD.session_domain
  OR (OLD.team_work_id IS NOT NULL AND NEW.team_work_id IS NOT OLD.team_work_id)
  OR (NEW.session_domain = 'solo' AND NEW.team_work_id IS NOT NULL)
BEGIN
    SELECT RAISE(ABORT, 'session identity is immutable');
END;

CREATE TRIGGER agents_solo_no_work
BEFORE INSERT ON agents
WHEN NEW.session_domain = 'solo' AND NEW.team_work_id IS NOT NULL
BEGIN
    SELECT RAISE(ABORT, 'solo sessions cannot belong to a work group');
END;

-- Team notes are namespaced by their author's persisted work group. Notes whose author
-- no longer has a group remain in history, visible to the person from the notes API.
ALTER TABLE notes RENAME COLUMN run_id TO context_id;
UPDATE notes SET
    context_id = COALESCE((SELECT team_work_id FROM agents WHERE id = json_extract(notes.data, '$.author')), ''),
    data = json_set(data, '$.work_id', (SELECT team_work_id FROM agents WHERE id = json_extract(notes.data, '$.author')))
WHERE scope = 'team';

-- An outstanding proposal from the retired conversion workflow is historical from now on.
UPDATE human_items
SET status = 'dismissed',
    data = json_set(data, '$.status', 'dismissed', '$.answered_at', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
WHERE json_extract(data, '$.action') = 'work' AND status = 'open';
