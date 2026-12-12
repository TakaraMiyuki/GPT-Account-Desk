CREATE TABLE team_invites (
    id TEXT PRIMARY KEY,
    team_id TEXT NOT NULL REFERENCES teams(id),
    creator TEXT NOT NULL REFERENCES users(id),
    code_hash TEXT NOT NULL UNIQUE,
    role TEXT NOT NULL CHECK(role IN ('viewer','operator','member')),
    max_uses INTEGER NOT NULL CHECK(max_uses BETWEEN 1 AND 10),
    uses INTEGER NOT NULL DEFAULT 0 CHECK(uses BETWEEN 0 AND max_uses),
    expires_at INTEGER NOT NULL,
    revoked_at INTEGER
);
CREATE INDEX team_invites_expiry ON team_invites(team_id,expires_at);
CREATE TRIGGER invalidate_invites AFTER UPDATE OF role,disabled ON users
WHEN NEW.disabled=1 OR NEW.role NOT IN ('admin','owner') BEGIN
    UPDATE team_invites SET revoked_at=unixepoch() WHERE creator=NEW.id AND revoked_at IS NULL;
END;
