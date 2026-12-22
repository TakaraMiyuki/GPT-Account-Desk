-- Each device publishes only its own encrypted layout.
ALTER TABLE book_devices ADD COLUMN cluster_layout TEXT;
