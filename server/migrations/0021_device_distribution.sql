-- No implicit grants for existing devices, including past account stewards.
CREATE TABLE book_grants (
    device TEXT NOT NULL REFERENCES book_devices(id) ON DELETE CASCADE,
    account TEXT NOT NULL,
    PRIMARY KEY(device, account)
) WITHOUT ROWID;
CREATE TABLE book_copies (
    book TEXT NOT NULL REFERENCES device_books(id) ON DELETE CASCADE,
    account TEXT NOT NULL,
    tag TEXT NOT NULL,
    ciphertext TEXT NOT NULL,
    PRIMARY KEY(book, account)
) WITHOUT ROWID;

-- The legacy performance envelope can contain the current login account.
ALTER TABLE book_devices ADD COLUMN badge_only TEXT;
