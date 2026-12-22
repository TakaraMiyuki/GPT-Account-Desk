-- Ephemeral offers and leases, independent of the encrypted book revision.
ALTER TABLE device_books ADD COLUMN monitors TEXT NOT NULL DEFAULT '{}';
