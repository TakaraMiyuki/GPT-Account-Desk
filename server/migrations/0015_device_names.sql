-- Keep valid names and use the permanent badge number where available.
-- Expired devices keep internal tombstones so their previous names can be reused.
UPDATE book_devices SET label='expired-device-'||id
 WHERE deadline<=unixepoch() AND length(CAST(label AS BLOB))>12;
UPDATE OR IGNORE book_devices SET label=printf('设备%02d',badge)
 WHERE length(CAST(label AS BLOB))>12 AND badge BETWEEN 1 AND 999999
   AND (deadline IS NULL OR deadline>unixepoch());

-- If a default is taken, assign unused numbers in badge order within each book.
-- N devices need at most N candidate numbers, even when every name collides.
WITH pending AS MATERIALIZED (
 SELECT id,book,row_number() OVER (PARTITION BY book ORDER BY badge,id) AS pos
 FROM book_devices WHERE length(CAST(label AS BLOB))>12
 AND (deadline IS NULL OR deadline>unixepoch())
), numbers AS (
 SELECT book,row_number() OVER (PARTITION BY book ORDER BY badge) AS n
 FROM book_devices WHERE book IN (SELECT book FROM pending)
), candidates AS (
 SELECT book,n,CASE WHEN n<=999999 THEN printf('设备%02d',n) ELSE 'D'||n END AS name
 FROM numbers
), available AS MATERIALIZED (
 SELECT book,name,row_number() OVER (PARTITION BY book ORDER BY n) AS pos
 FROM candidates c WHERE NOT EXISTS (
   SELECT 1 FROM book_devices d WHERE d.book=c.book AND d.label=c.name
 )
)
UPDATE book_devices SET label=a.name
 FROM pending p JOIN available a ON p.book=a.book AND p.pos=a.pos
 WHERE book_devices.id=p.id;
