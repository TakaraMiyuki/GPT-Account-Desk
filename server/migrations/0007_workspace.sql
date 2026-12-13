ALTER TABLE devices ADD COLUMN last_seen INTEGER;
ALTER TABLE accounts ADD COLUMN team_number INTEGER;
ALTER TABLE accounts ADD COLUMN assignee TEXT REFERENCES users(id);
ALTER TABLE accounts ADD COLUMN maintenance INTEGER NOT NULL DEFAULT 0;
ALTER TABLE accounts ADD COLUMN control_version INTEGER NOT NULL DEFAULT 0;
WITH ranked AS (
    SELECT remote_id, row_number() OVER (PARTITION BY team_id ORDER BY deleted_at IS NOT NULL, created_at, rowid) AS n FROM accounts
)
UPDATE accounts SET team_number=(SELECT n FROM ranked WHERE ranked.remote_id=accounts.remote_id);
CREATE UNIQUE INDEX account_number ON accounts(team_id,team_number);
ALTER TABLE teams ADD COLUMN last_number INTEGER NOT NULL DEFAULT 0;
UPDATE teams SET last_number=COALESCE((SELECT max(team_number) FROM accounts WHERE team_id=teams.id AND deleted_at IS NULL),0);
UPDATE accounts SET team_number=NULL WHERE deleted_at IS NOT NULL;
CREATE TRIGGER assign_account_number AFTER INSERT ON accounts BEGIN
 UPDATE teams SET last_number=last_number+1 WHERE id=NEW.team_id;
 UPDATE accounts SET team_number=(SELECT last_number FROM teams WHERE id=NEW.team_id),assignee=NEW.owner_user_id WHERE remote_id=NEW.remote_id;
END;
CREATE TABLE account_claims(
 account_id TEXT NOT NULL REFERENCES accounts(remote_id) ON DELETE CASCADE,
 user_id TEXT NOT NULL REFERENCES users(id), requested_at INTEGER NOT NULL,
 PRIMARY KEY(account_id,user_id)
);
CREATE TABLE account_access(
 account_id TEXT NOT NULL REFERENCES accounts(remote_id) ON DELETE CASCADE,
 user_id TEXT NOT NULL REFERENCES users(id), level INTEGER NOT NULL CHECK(level BETWEEN 0 AND 5),
 PRIMARY KEY(account_id,user_id)
);
-- 0 hidden, 1 status, 2 report, 3 read encrypted bundle, 4 maintain, 5 delete.
-- The role is a ceiling. Attribution and pending claims never confer privileges.
CREATE VIEW effective_access AS
 SELECT a.team_id, a.remote_id, u.id AS user_id,
 CASE WHEN u.role IN ('owner','admin') THEN 5
 ELSE min(CASE u.role WHEN 'viewer' THEN 1 WHEN 'operator' THEN 2 ELSE 5 END,
          coalesce(g.level,CASE WHEN a.owner_user_id=u.id THEN 5 ELSE 2 END)) END AS level
 FROM accounts a JOIN users u ON a.team_id=u.team_id AND u.disabled=0
 LEFT JOIN account_access g ON g.account_id=a.remote_id AND g.user_id=u.id;
ALTER TABLE member_usage ADD COLUMN device_id TEXT REFERENCES devices(id);
ALTER TABLE member_usage ADD COLUMN attempt TEXT;
CREATE TABLE device_activity(
 device_id TEXT PRIMARY KEY REFERENCES devices(id),
 account_id TEXT NOT NULL REFERENCES accounts(remote_id) ON DELETE CASCADE,
 verified_at INTEGER NOT NULL, uncertain INTEGER NOT NULL DEFAULT 0
);
CREATE TRIGGER clear_device_activity AFTER UPDATE OF revoked_at ON devices WHEN NEW.revoked_at IS NOT NULL BEGIN
 DELETE FROM device_activity WHERE device_id=NEW.id;
 DELETE FROM member_usage WHERE device_id=NEW.id;
END;
CREATE TRIGGER clear_member_activity AFTER UPDATE OF role,disabled ON users WHEN NEW.disabled=1 OR NEW.role='viewer' BEGIN
 DELETE FROM device_activity WHERE device_id IN (SELECT id FROM devices WHERE user_id=NEW.id);
 DELETE FROM account_claims WHERE user_id=NEW.id;
END;
CREATE TRIGGER clear_account_activity AFTER UPDATE OF deleted_at ON accounts WHEN NEW.deleted_at IS NOT NULL BEGIN
 DELETE FROM device_activity WHERE account_id=NEW.remote_id;
 DELETE FROM account_claims WHERE account_id=NEW.remote_id;
END;
CREATE TRIGGER restrict_activity AFTER INSERT ON account_access WHEN NEW.level<2 BEGIN
 DELETE FROM device_activity WHERE account_id=NEW.account_id AND device_id IN (SELECT id FROM devices WHERE user_id=NEW.user_id);
 DELETE FROM member_usage WHERE account_id=NEW.account_id AND user_id=NEW.user_id;
 DELETE FROM account_claims WHERE account_id=NEW.account_id AND user_id=NEW.user_id;
END;
CREATE INDEX observations_verified ON observations(account_id,online_verified_at DESC,id DESC);
