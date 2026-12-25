-- Only databases that actually ran schema 21 used a deadline to mean
-- restricted delivery. Upgrading directly from 20 preserves legacy K6.
ALTER TABLE book_devices ADD COLUMN external INTEGER NOT NULL DEFAULT 0
    CHECK (external IN (0,1) AND (external=0 OR (deadline IS NOT NULL AND principal=0)));
ALTER TABLE book_invitations ADD COLUMN external INTEGER NOT NULL DEFAULT 0
    CHECK (external IN (0,1) AND (external=0 OR (deadline IS NOT NULL AND principal=0)));
UPDATE book_devices SET external=1 WHERE deadline IS NOT NULL
    AND (SELECT user_version FROM pragma_user_version)=21;
UPDATE book_invitations SET external=1 WHERE deadline IS NOT NULL
    AND (SELECT user_version FROM pragma_user_version)=21;
