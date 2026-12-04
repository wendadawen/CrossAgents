-- The authority's per-request receipt and optional human card. A receipt is
-- inserted exactly once. Only a pending receipt can be resolved by its owner.
CREATE TABLE approval_records (
    key      TEXT PRIMARY KEY NOT NULL,
    card_id  TEXT UNIQUE,
    vendor_identity TEXT UNIQUE,
    pending  INTEGER NOT NULL CHECK (pending IN (0, 1)),
    data     TEXT NOT NULL
);
CREATE INDEX approval_records_pending ON approval_records (pending) WHERE pending = 1;

-- Historical open cards do not identify a verifiable live permission waiter.
-- They cannot be authorized after an upgrade; leave their decision evidence unknown.
UPDATE human_items
SET status = 'dismissed',
    data = json_set(data, '$.status', 'dismissed', '$.answered_at',
                    strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
WHERE status = 'open' AND json_extract(data, '$.action') = 'approval';
