-- The compact, backwards-compatible latest message remains on device_books.
ALTER TABLE device_books ADD COLUMN announcement_epoch INTEGER NOT NULL DEFAULT 0;
CREATE TABLE book_announcements(
 seq INTEGER PRIMARY KEY AUTOINCREMENT,
 book TEXT NOT NULL REFERENCES device_books(id) ON DELETE CASCADE,
 id TEXT NOT NULL, root TEXT NOT NULL,
 envelope TEXT NOT NULL, document TEXT,
 current INTEGER NOT NULL DEFAULT 1, pinned INTEGER NOT NULL DEFAULT 0,
 UNIQUE(book,id)
);
CREATE UNIQUE INDEX book_announcement_current ON book_announcements(book,root) WHERE current=1;
CREATE INDEX book_announcement_page ON book_announcements(book,seq);
INSERT INTO book_announcements(book,id,root,envelope)
 SELECT id,json_extract(announcement,'$.id'),json_extract(announcement,'$.id'),announcement
 FROM device_books WHERE announcement IS NOT NULL;
UPDATE device_books SET announcement_epoch=1 WHERE announcement IS NOT NULL;
-- A part is staged by one device, then bound to one post for its entire lifetime.
CREATE TABLE book_announcement_images(
 book TEXT NOT NULL REFERENCES device_books(id) ON DELETE CASCADE,
 id TEXT NOT NULL, part INTEGER NOT NULL, parts INTEGER NOT NULL,
 publisher TEXT NOT NULL, created INTEGER NOT NULL, root TEXT, ciphertext TEXT NOT NULL,
 PRIMARY KEY(book,id,part)
);
CREATE INDEX book_announcement_images_root ON book_announcement_images(book,root,created);
