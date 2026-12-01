-- Performance indexes and lifecycle columns for works, agents, events, and devices.

ALTER TABLE works ADD COLUMN archived_at TEXT;

ALTER TABLE agents ADD COLUMN updated_at TEXT;
UPDATE agents SET updated_at = created_at WHERE updated_at IS NULL;

ALTER TABLE events ADD COLUMN agent_id TEXT;
UPDATE events
SET agent_id = CASE
    WHEN type IN ('agent.created', 'agent.updated') THEN json_extract(data, '$.agent.id')
    WHEN type LIKE 'agent.%' OR type IN ('notice.recorded', 'notice.carried') THEN json_extract(data, '$.id')
    WHEN type = 'task.status_changed' THEN json_extract(data, '$.assignee')
    WHEN type = 'task.reviewer' THEN json_extract(data, '$.reviewer')
    WHEN type = 'task.rework_session' THEN json_extract(data, '$.agent')
    WHEN type = 'task.command' THEN json_extract(data, '$.by')
    WHEN type = 'task.rerouted' THEN json_extract(data, '$.to')
    WHEN type = 'task.handed_off' THEN json_extract(data, '$.handoff.to')
    WHEN type IN ('reminder.fired', 'watch.triggered') THEN json_extract(data, '$.owner')
    WHEN type = 'note.written' THEN json_extract(data, '$.author')
    WHEN type IN ('human.asked', 'human.answered') THEN json_extract(data, '$.item.from')
    ELSE NULL
END
WHERE agent_id IS NULL;
CREATE INDEX IF NOT EXISTS idx_events_agent_seq ON events(agent_id, seq);

DELETE FROM devices WHERE revoked_at IS NOT NULL;
