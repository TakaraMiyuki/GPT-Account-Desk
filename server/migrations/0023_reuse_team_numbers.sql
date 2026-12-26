-- Keep historical numbers visible in the archive. Only live accounts reserve them.
DROP INDEX account_number;
CREATE UNIQUE INDEX account_number ON accounts(team_id, team_number)
    WHERE deleted_at IS NULL;

DROP TRIGGER assign_account_number;
CREATE TRIGGER assign_account_number AFTER INSERT ON accounts
WHEN NEW.deleted_at IS NULL
BEGIN
    -- The first gap is either 1 or the successor of an occupied number.
    UPDATE accounts
    SET team_number = CASE
        WHEN NOT EXISTS (
            SELECT 1 FROM accounts
            WHERE team_id = NEW.team_id AND deleted_at IS NULL AND team_number = 1
        ) THEN 1
        ELSE (
            SELECT a.team_number + 1 FROM accounts a
            WHERE a.team_id = NEW.team_id AND a.deleted_at IS NULL AND a.team_number > 0
              AND NOT EXISTS (
                  SELECT 1 FROM accounts b
                  WHERE b.team_id = a.team_id AND b.deleted_at IS NULL
                    AND b.team_number = a.team_number + 1
              )
            ORDER BY a.team_number LIMIT 1
        )
    END, assignee = NEW.owner_user_id
    WHERE remote_id = NEW.remote_id;

    UPDATE teams SET last_number = max(last_number, (
        SELECT team_number FROM accounts WHERE remote_id = NEW.remote_id
    )) WHERE id = NEW.team_id;
END;
