-- Personal vaults never inherit team membership, tokens, grants or invitations.
CREATE TABLE device_books(
 id TEXT PRIMARY KEY, enrollment TEXT NOT NULL UNIQUE, version INTEGER NOT NULL DEFAULT 0,
 payload TEXT NOT NULL DEFAULT '', changed INTEGER NOT NULL,
 ticket TEXT UNIQUE, wrapped TEXT, expires INTEGER
);
CREATE TABLE book_devices(
 id TEXT PRIMARY KEY, book TEXT NOT NULL REFERENCES device_books(id),
 label TEXT NOT NULL, auth TEXT NOT NULL UNIQUE, principal INTEGER NOT NULL CHECK(principal IN(0,1)),
 seen INTEGER NOT NULL, UNIQUE(book,label)
);
CREATE UNIQUE INDEX one_principal ON book_devices(book) WHERE principal=1;
