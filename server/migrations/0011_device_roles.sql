-- K8 is still the unique principal. A non-null deadline distinguishes K6 from K7.
ALTER TABLE book_devices ADD COLUMN deadline INTEGER;
ALTER TABLE book_devices ADD COLUMN joined INTEGER NOT NULL DEFAULT 0;
ALTER TABLE book_devices ADD COLUMN badge INTEGER NOT NULL DEFAULT 0;
UPDATE book_devices SET badge=(SELECT count(*) FROM book_devices d WHERE d.book=book_devices.book AND d.rowid<=book_devices.rowid);
CREATE UNIQUE INDEX device_badges ON book_devices(book,badge);
ALTER TABLE device_books ADD COLUMN last_badge INTEGER NOT NULL DEFAULT 0;
UPDATE device_books SET last_badge=(SELECT count(*) FROM book_devices d WHERE d.book=device_books.id);
ALTER TABLE device_books ADD COLUMN invitation_end INTEGER;
ALTER TABLE device_books ADD COLUMN registry TEXT;
ALTER TABLE device_books ADD COLUMN claims TEXT NOT NULL DEFAULT '{}';
