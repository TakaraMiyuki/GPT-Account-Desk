-- Only administrative actions. Never record a member's sign-in history or any token material.
CREATE TABLE admin_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    team_id TEXT NOT NULL REFERENCES teams(id),
    action TEXT NOT NULL,
    actor TEXT NOT NULL DEFAULT 'cli',
    target TEXT NOT NULL,
    created_at INTEGER NOT NULL DEFAULT (unixepoch())
);
CREATE INDEX admin_log_team_idx ON admin_log(team_id, id);

CREATE TRIGGER log_device_created AFTER INSERT ON devices BEGIN
    INSERT INTO admin_log(team_id, action, target)
    SELECT team_id, 'device.created', NEW.id FROM users WHERE id=NEW.user_id;
END;
CREATE TRIGGER log_device_revoked AFTER UPDATE OF revoked_at ON devices
WHEN OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL BEGIN
    INSERT INTO admin_log(team_id, action, target)
    SELECT team_id, 'device.revoked', NEW.id FROM users WHERE id=NEW.user_id;
END;
CREATE TRIGGER log_role_change AFTER UPDATE OF role ON users
WHEN NEW.role != OLD.role BEGIN
    INSERT INTO admin_log(team_id, action, target)
    VALUES (NEW.team_id, 'role.' || OLD.role || '.' || NEW.role, NEW.id);
END;
CREATE TRIGGER log_member_disabled AFTER UPDATE OF disabled ON users
WHEN OLD.disabled=0 AND NEW.disabled=1 BEGIN
    INSERT INTO admin_log(team_id, action, target)
    VALUES (NEW.team_id, 'member.disabled', NEW.id);
END;
