ALTER TABLE users ADD COLUMN role TEXT NOT NULL DEFAULT 'member'
    CHECK (role IN ('viewer', 'operator', 'member', 'admin', 'owner'));
ALTER TABLE teams ADD COLUMN event_floor INTEGER NOT NULL DEFAULT 0;

CREATE TABLE devices (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id),
    label TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    token_prefix TEXT NOT NULL,
    revoked_at INTEGER,
    created_at INTEGER NOT NULL
);
CREATE INDEX devices_user_idx ON devices(user_id);
INSERT INTO devices (id, user_id, label, token_hash, token_prefix, created_at)
    SELECT id, id, '默认设备', token_hash, token_prefix, created_at FROM users;
-- Keep legacy NOT NULL columns as inert placeholders for migrated databases.
UPDATE users SET token_hash = 'migrated:' || id, token_prefix = '';

-- A member has one last selection. An account may have many members.
CREATE TABLE member_usage (
    user_id TEXT PRIMARY KEY REFERENCES users(id),
    account_id TEXT NOT NULL REFERENCES accounts(remote_id) ON DELETE CASCADE,
    marked_at INTEGER NOT NULL
);
CREATE INDEX member_usage_account_idx ON member_usage(account_id);
CREATE TRIGGER clear_deleted_usage AFTER UPDATE OF deleted_at ON accounts
WHEN NEW.deleted_at IS NOT NULL BEGIN
    DELETE FROM member_usage WHERE account_id = NEW.remote_id;
END;
CREATE TRIGGER clear_disabled_usage AFTER UPDATE OF disabled, role ON users
WHEN NEW.disabled = 1 OR NEW.role = 'viewer' BEGIN
    DELETE FROM member_usage WHERE user_id = NEW.id;
END;
CREATE TRIGGER clear_revoked_usage AFTER UPDATE OF revoked_at ON devices
WHEN NOT EXISTS (SELECT 1 FROM devices WHERE user_id=NEW.user_id AND revoked_at IS NULL) BEGIN
    DELETE FROM member_usage WHERE user_id=NEW.user_id;
END;
