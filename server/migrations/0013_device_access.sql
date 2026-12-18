DROP INDEX one_principal;
ALTER TABLE book_devices ADD COLUMN suspended INTEGER NOT NULL DEFAULT 0 CHECK(suspended IN(0,1));
-- Each K8 owns its own single-use invitation. Preserve unexpired legacy codes.
CREATE TABLE book_invitations(
 issuer TEXT PRIMARY KEY REFERENCES book_devices(id) ON DELETE CASCADE,
 ticket TEXT NOT NULL UNIQUE, wrapped TEXT NOT NULL, expires INTEGER NOT NULL,
 deadline INTEGER, principal INTEGER NOT NULL CHECK(principal IN(0,1))
);
INSERT INTO book_invitations(issuer,ticket,wrapped,expires,deadline,principal)
 SELECT d.id,b.ticket,b.wrapped,b.expires,b.invitation_end,0
 FROM device_books b JOIN book_devices d ON d.book=b.id AND d.principal=1
 WHERE b.ticket IS NOT NULL AND b.wrapped IS NOT NULL AND b.expires IS NOT NULL;
UPDATE device_books SET ticket=NULL,wrapped=NULL,expires=NULL,invitation_end=NULL;
