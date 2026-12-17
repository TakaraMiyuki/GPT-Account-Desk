-- Opaque per-device summaries never change the account book revision.
ALTER TABLE book_devices ADD COLUMN performance TEXT;
