-- Keep only the latest encrypted announcement, independent of account revisions.
ALTER TABLE device_books ADD COLUMN announcement TEXT;
