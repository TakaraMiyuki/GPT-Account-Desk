-- A retry from the same device can finish an interrupted join or confirm a leave.
CREATE TABLE book_join_receipts(
 device TEXT PRIMARY KEY REFERENCES book_devices(id) ON DELETE CASCADE,
 ticket TEXT NOT NULL, wrapped TEXT NOT NULL, expires INTEGER NOT NULL
);
CREATE TABLE book_leave_receipts(
 auth TEXT PRIMARY KEY, expires INTEGER NOT NULL
);
