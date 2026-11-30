-- The schema. Ids are UUID strings, timestamps RFC 3339 strings, structured values JSON text.
-- Records that carry many fields (runs, tasks, accounts, ...) keep the whole record as JSON in
-- `data`; the columns beside it are what queries filter on.

CREATE TABLE agents (
    id          TEXT PRIMARY KEY NOT NULL,
    name        TEXT NOT NULL UNIQUE,
    -- Whether a person chose the name or the hub made it up.
    name_source TEXT NOT NULL DEFAULT 'generated',
    plugin      TEXT NOT NULL,
    driver      TEXT,
    model       TEXT,
    role        TEXT NOT NULL,
    -- The workspace the agent belongs to, and where it works now.
    home        TEXT NOT NULL,
    cwd         TEXT NOT NULL,
    config      TEXT NOT NULL DEFAULT 'null',
    status      TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    profile     TEXT NOT NULL DEFAULT '{}',
    -- A chat's own title.
    topic       TEXT,
    archived_at TEXT,
    -- The node (device id) the agent runs on; NULL is the hub's built-in node.
    node        TEXT
);
-- Names compare ignoring case ("Luna" and "luna" are one agent).
CREATE UNIQUE INDEX agents_name_nocase ON agents(name COLLATE NOCASE);

-- What holds an agent: one row per agent, so taking it is one insert that fails when
-- another run (or task) has it.
CREATE TABLE agent_claims (
    agent_id TEXT PRIMARY KEY NOT NULL,
    run_id   TEXT NOT NULL,
    task_id  TEXT,
    role     TEXT NOT NULL,
    fresh    INTEGER NOT NULL DEFAULT 0,
    since    TEXT NOT NULL
);
CREATE INDEX agent_claims_run ON agent_claims(run_id);

CREATE TABLE works (
    id         TEXT PRIMARY KEY NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    data       TEXT NOT NULL
);

CREATE TABLE runs (
    id          TEXT PRIMARY KEY NOT NULL,
    status      TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    data        TEXT NOT NULL
);
CREATE INDEX runs_created_at ON runs(created_at);
CREATE UNIQUE INDEX runs_one_open_per_work
ON runs(json_extract(data, '$.work_id'))
WHERE json_extract(data, '$.work_id') IS NOT NULL
  AND status NOT IN ('completed', 'failed', 'cancelled');

CREATE TABLE tasks (
    id          TEXT PRIMARY KEY NOT NULL,
    run_id      TEXT NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
    status      TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    data        TEXT NOT NULL
);
CREATE INDEX tasks_run_id ON tasks(run_id);

-- What a run left behind in its workspace, kept after the run itself is deleted: deleting a
-- run removes its record and tasks, never what it did.
CREATE TABLE run_history (
    run_id     TEXT PRIMARY KEY NOT NULL,
    work_id    TEXT,
    repo       TEXT NOT NULL,
    status     TEXT NOT NULL,
    -- 1 once the run itself was deleted; the record then stays, read-only.
    deleted    INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    ended_at   TEXT,
    data       TEXT NOT NULL
);
CREATE INDEX run_history_repo ON run_history(repo, created_at DESC);
CREATE INDEX run_history_work ON run_history(work_id);

CREATE TABLE events (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    id      TEXT NOT NULL UNIQUE,
    ts      TEXT NOT NULL,
    schema  INTEGER NOT NULL,
    type    TEXT NOT NULL,
    data    TEXT NOT NULL
);
CREATE INDEX events_type ON events(type);

-- Vendor accounts that agents bind to.
CREATE TABLE accounts (
    id          TEXT PRIMARY KEY NOT NULL,
    provider    TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    data        TEXT NOT NULL
);

-- Reminders and watches agents set for themselves.
CREATE TABLE reminders (
    id       TEXT PRIMARY KEY NOT NULL,
    owner    TEXT NOT NULL,
    due_at   TEXT NOT NULL,
    data     TEXT NOT NULL
);
CREATE INDEX reminders_due ON reminders (due_at);

CREATE TABLE watches (
    id       TEXT PRIMARY KEY NOT NULL,
    owner    TEXT NOT NULL,
    data     TEXT NOT NULL
);

-- Questions and notices agents put in front of the person.
CREATE TABLE human_items (
    id          TEXT PRIMARY KEY NOT NULL,
    status      TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    data        TEXT NOT NULL
);
CREATE INDEX human_items_status ON human_items (status);

-- Shared notes. `run_id` is '' for team notes.
CREATE TABLE notes (
    scope   TEXT NOT NULL,
    run_id  TEXT NOT NULL,
    key     TEXT NOT NULL,
    data    TEXT NOT NULL,
    PRIMARY KEY (scope, run_id, key)
);

-- Notices waiting to be carried to an agent. Recording is separate from waking.
-- A row stays until the turn that carried it ends successfully. carried_by is that
-- message; a newer line for the same topic clears it. wake_tries counts automatic
-- wakes that failed or were interrupted. At 2 the row only rides the next wake.
-- The same agent and topic replaces the line; first_at is left as it was.
CREATE TABLE pending_notices (
    agent      TEXT NOT NULL,
    topic      TEXT NOT NULL,
    line       TEXT NOT NULL,
    class      TEXT NOT NULL,
    first_at   TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    carried_by TEXT,
    wake_tries INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (agent, topic)
);
CREATE INDEX pending_notices_agent ON pending_notices (agent, updated_at);

CREATE TABLE devices (
    id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('client','node')),
    level TEXT NOT NULL CHECK(level IN ('read','write','admin')),
    token_hash TEXT NOT NULL UNIQUE, created_at TEXT NOT NULL,
    last_seen_at TEXT, revoked_at TEXT,
    -- The system a device last reported (x-crossagents-client-os); NULL until it does.
    os TEXT
);
CREATE UNIQUE INDEX devices_active_name ON devices(name) WHERE revoked_at IS NULL;

CREATE TABLE unavailable_models (
    plugin TEXT NOT NULL, account TEXT NOT NULL, model TEXT NOT NULL,
    observed_at TEXT NOT NULL, error TEXT NOT NULL,
    PRIMARY KEY (plugin, account, model)
);

-- Context windows the CLI reported, per plugin + account + model, so a new session starts
-- with the real window instead of a guess from the model's name.
CREATE TABLE context_windows (
    plugin TEXT NOT NULL, account TEXT NOT NULL, model TEXT NOT NULL,
    size INTEGER NOT NULL, observed_at TEXT NOT NULL,
    PRIMARY KEY (plugin, account, model)
);

CREATE TABLE egress_records (
    account TEXT NOT NULL,
    egress_ip TEXT,
    asn TEXT,
    country TEXT,
    at TEXT NOT NULL
);
CREATE INDEX egress_records_account_at ON egress_records(account, at);

-- Cross-session full-text search index (trigram FTS5 for English + CJK substring search).
CREATE TABLE session_search_docs (
    id         TEXT PRIMARY KEY NOT NULL,
    agent_id   TEXT NOT NULL,
    message_id TEXT,
    seq        INTEGER NOT NULL,
    role       TEXT NOT NULL,
    ts         TEXT NOT NULL,
    text       TEXT NOT NULL
);
CREATE INDEX session_search_docs_agent ON session_search_docs(agent_id, seq);

CREATE VIRTUAL TABLE session_search_fts USING fts5(
    id UNINDEXED,
    text,
    tokenize = 'trigram'
);

CREATE TABLE session_search_meta (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
);
