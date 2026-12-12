ALTER TABLE accounts ADD COLUMN revision INTEGER NOT NULL DEFAULT 0;
ALTER TABLE accounts ADD COLUMN key_version INTEGER;
ALTER TABLE accounts ADD COLUMN identity_key TEXT;
ALTER TABLE accounts ADD COLUMN secret_nonce TEXT;
ALTER TABLE accounts ADD COLUMN secret_ciphertext TEXT;

CREATE UNIQUE INDEX IF NOT EXISTS accounts_team_identity_idx
    ON accounts(team_id, identity_key)
    WHERE identity_key IS NOT NULL AND deleted_at IS NULL;
