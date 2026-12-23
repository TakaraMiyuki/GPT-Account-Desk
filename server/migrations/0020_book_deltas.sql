ALTER TABLE book_devices ADD COLUMN delta_v1 INTEGER NOT NULL DEFAULT 0;
CREATE TABLE book_deltas (
    book TEXT NOT NULL REFERENCES device_books(id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL,
    base INTEGER NOT NULL,
    samples INTEGER NOT NULL,
    created INTEGER NOT NULL DEFAULT (unixepoch()),
    ciphertext TEXT NOT NULL,
    PRIMARY KEY(book, sequence)
) WITHOUT ROWID;
