-- Activity is projected from the persistent event clock by agent and event kind.
CREATE INDEX idx_events_agent_type_ts ON events(agent_id, type, ts DESC)
    WHERE agent_id IS NOT NULL;
