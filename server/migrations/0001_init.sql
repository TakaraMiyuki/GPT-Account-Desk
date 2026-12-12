PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS teams (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    team_id TEXT NOT NULL REFERENCES teams(id),
    name TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    token_prefix TEXT NOT NULL,
    disabled INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS users_team_idx ON users(team_id);

CREATE TABLE IF NOT EXISTS accounts (
    remote_id TEXT PRIMARY KEY,
    team_id TEXT NOT NULL REFERENCES teams(id),
    label TEXT NOT NULL,
    plan TEXT NOT NULL,
    owner_user_id TEXT NOT NULL REFERENCES users(id),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    deleted_at INTEGER
);

CREATE INDEX IF NOT EXISTS accounts_team_idx ON accounts(team_id, created_at);

CREATE TABLE IF NOT EXISTS observations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    team_id TEXT NOT NULL REFERENCES teams(id),
    account_id TEXT NOT NULL REFERENCES accounts(remote_id),
    user_id TEXT NOT NULL REFERENCES users(id),
    observed_at INTEGER NOT NULL,
    plan TEXT NOT NULL,
    availability TEXT NOT NULL,
    state TEXT NOT NULL,
    quota_json TEXT,
    online_verified_at INTEGER,
    received_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS observations_account_idx
    ON observations(account_id, observed_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS observations_team_idx
    ON observations(team_id, observed_at);

CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    team_id TEXT NOT NULL REFERENCES teams(id),
    kind TEXT NOT NULL,
    account_id TEXT,
    payload_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS events_team_idx ON events(team_id, id);
CREATE INDEX IF NOT EXISTS events_created_idx ON events(created_at);
