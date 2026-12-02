-- Drops what nothing reads or writes any more: device revocation is a hard delete, and agents
-- no longer carry a role, profile or node. The hub's rename event is now `hub.changed`.

UPDATE events SET type = 'hub.changed' WHERE type = 'node.changed';

-- The partial index names `revoked_at`, so it has to go before the column.
DROP INDEX IF EXISTS devices_active_name;
ALTER TABLE devices DROP COLUMN revoked_at;
ALTER TABLE devices DROP COLUMN kind;
CREATE UNIQUE INDEX IF NOT EXISTS devices_name_unique ON devices(name);

ALTER TABLE agents DROP COLUMN role;
ALTER TABLE agents DROP COLUMN profile;
ALTER TABLE agents DROP COLUMN node;
