-- One immutable receipt per source frame or missing inclusive range. No raw protocol
-- payload or credentials are stored. This records the transport boundary only.
CREATE TABLE host_delivery_receipts (
    host_id TEXT NOT NULL,
    host_started_at TEXT NOT NULL,
    first_seq INTEGER NOT NULL CHECK(first_seq > 0),
    last_seq INTEGER NOT NULL CHECK(last_seq >= first_seq),
    evidence TEXT NOT NULL CHECK(evidence IN ('delivery_unknown', 'replay_evicted', 'prior_ack_unknown', 'replay_unknown', 'source_read_unknown', 'drain_unknown')),
    PRIMARY KEY (host_id, host_started_at, first_seq)
);

-- A replay of a previously claimed opaque stdout line is explicitly withheld, so a
-- persisted delta cannot be appended a second time. Its original outcome is unknown.
CREATE TABLE host_delivery_suppressed_replays (
    host_id TEXT NOT NULL,
    host_started_at TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK(seq > 0),
    PRIMARY KEY(host_id, host_started_at, seq)
);

-- Unbounded uncertainty is evidence, but does not authorize advancing a cursor.
CREATE TABLE host_delivery_unknown_boundaries (
    host_id TEXT NOT NULL,
    host_started_at TEXT NOT NULL,
    frontier INTEGER NOT NULL CHECK(frontier >= 0),
    kind TEXT NOT NULL CHECK(kind IN ('replay_window_unknown', 'connection_lost')),
    PRIMARY KEY(host_id, host_started_at, frontier, kind)
);
