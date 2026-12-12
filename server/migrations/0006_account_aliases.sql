-- Only an administrator with an independently verified ID mapping can merge.
-- A tombstone redirects observations and usage, never encrypted payloads.
ALTER TABLE accounts ADD COLUMN merged_into TEXT REFERENCES accounts(remote_id) ON DELETE CASCADE
    CHECK (merged_into IS NULL OR (deleted_at IS NOT NULL AND merged_into != remote_id
          AND secret_ciphertext IS NULL AND identity_key IS NULL AND revision = 0));
CREATE INDEX accounts_merged_idx ON accounts(team_id,merged_into) WHERE merged_into IS NOT NULL;
CREATE TRIGGER validate_account_merge BEFORE UPDATE OF merged_into ON accounts
WHEN NEW.merged_into IS NOT NULL BEGIN
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1 FROM accounts target WHERE target.remote_id=NEW.merged_into
          AND target.team_id=NEW.team_id AND target.deleted_at IS NULL
          AND target.secret_ciphertext IS NOT NULL AND target.identity_key IS NOT NULL
    ) OR OLD.merged_into IS NOT NULL OR OLD.deleted_at IS NOT NULL
      OR OLD.secret_ciphertext IS NOT NULL OR OLD.identity_key IS NOT NULL
    THEN RAISE(ABORT,'invalid account merge') END;
END;
