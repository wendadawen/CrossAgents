-- Additive columns and indexes for indexed event/message and human_item/run lookups.

ALTER TABLE events ADD COLUMN message_id TEXT;
UPDATE events SET message_id = json_extract(data, '$.message_id') WHERE type = 'agent.input' AND message_id IS NULL;
CREATE INDEX IF NOT EXISTS idx_events_input_message_id ON events(message_id, seq) WHERE type = 'agent.input';

ALTER TABLE human_items ADD COLUMN run_id TEXT;
UPDATE human_items SET run_id = json_extract(data, '$.run_id') WHERE run_id IS NULL;
CREATE INDEX IF NOT EXISTS idx_human_items_run_id ON human_items(run_id) WHERE run_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_events_type_seq ON events(type, seq);
CREATE INDEX IF NOT EXISTS idx_events_agent_type_seq ON events(agent_id, type, seq);
