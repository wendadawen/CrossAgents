-- Only a nonempty roster whose every owned member already has the same explicit policy
-- proves a common authorization. Missing, mixed and unrecognized choices remain unresolved.
UPDATE works AS w
SET data = json_set(data, '$.team_permission', (
    SELECT MIN(json_extract(a.config, '$.permission'))
    FROM json_each(w.data, '$.team') m
    JOIN agents a ON a.id = m.value AND a.team_work_id = w.id
    WHERE a.id != json_extract(w.data, '$.lead')
))
WHERE json_extract(w.data, '$.team_permission') IS NULL
AND json_array_length(w.data, '$.team') > 0
AND NOT EXISTS (
    SELECT 1 FROM json_each(w.data, '$.team') m
    LEFT JOIN agents a ON a.id = m.value AND a.team_work_id = w.id
    WHERE a.id IS NULL OR a.id = json_extract(w.data, '$.lead')
      OR json_extract(a.config, '$.permission') IS NULL
      OR json_extract(a.config, '$.permission') NOT IN ('guard', 'deny', 'bypass')
)
AND (SELECT COUNT(DISTINCT json_extract(a.config, '$.permission'))
    FROM json_each(w.data, '$.team') m JOIN agents a ON a.id = m.value) = 1;

-- The Work is the only persisted choice. Agent configuration is otherwise untouched.
UPDATE agents AS a
SET config = json_remove(config, '$.permission')
WHERE EXISTS (
    SELECT 1 FROM works w
    WHERE w.id = a.team_work_id
      AND json_extract(w.data, '$.team_permission') IS NOT NULL
      AND json_extract(w.data, '$.lead') != a.id
      AND EXISTS (SELECT 1 FROM json_each(w.data, '$.team') WHERE value = a.id)
);

-- A running process may have been launched under a different choice than its current Work.
-- Keep its permission receipt separate from user-controlled agent settings.
ALTER TABLE agents ADD COLUMN worker_session_permission TEXT;

-- Work JSON is authoritative. Project its current choice for SQL reads and config writes.
-- Both paths reach the Work through its indexed primary key, so no policy index is needed.
ALTER TABLE works ADD COLUMN team_permission TEXT
    GENERATED ALWAYS AS (json_extract(data, '$.team_permission')) VIRTUAL;
