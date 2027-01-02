use super::*;
use sqlx::SqliteConnection;

pub(super) const LIMIT: usize = 512 * 1024;
const MAX_COUNT: i64 = 64;

pub(super) fn conflict() -> ApiError {
    ApiError::conflict("另一台设备刚完成同步，请重试。")
}

// All reads and changes to a head are made in the book's BEGIN IMMEDIATE
// transaction. The server never receives keys or plaintext patches.
pub(super) struct Head {
    pub version: i64,
    pub count: i64,
    bytes: usize,
    samples: bool,
    mixed: bool,
    refresh_legacy: bool,
}

impl Head {
    pub async fn load(db: &mut SqliteConnection, book: &str, now: i64) -> Result<Self, ApiError> {
        let (version, mixed): (i64, bool) = sqlx::query_as(
            "SELECT version, EXISTS(SELECT 1 FROM book_devices d WHERE d.book=device_books.id
               AND external=0 AND (deadline IS NULL OR deadline>?1)
               AND (delta_v1=0 OR EXISTS(SELECT 1 FROM book_invitations WHERE issuer=d.id AND external=0 AND expires>?1)))
             FROM device_books WHERE id=?2"
        ).bind(now).bind(book).fetch_one(&mut *db).await?;
        let (count, bytes, samples, oldest): (i64, i64, bool, Option<i64>) = sqlx::query_as(
            "SELECT COUNT(*),COALESCE(SUM(length(CAST(ciphertext AS BLOB))),0),COALESCE(MAX(samples),0),MIN(created) FROM book_deltas WHERE book=?"
        ).bind(book).fetch_one(&mut *db).await?;
        Ok(Self {
            version,
            count,
            bytes: bytes as usize,
            samples,
            mixed,
            refresh_legacy: samples && oldest.is_some_and(|t| now.saturating_sub(t) >= 300),
        })
    }
    pub fn has_rows(&self) -> bool {
        self.count > 0 && !self.samples
    }
    pub fn snapshot(&self) -> i64 {
        if self.has_rows() {
            self.version - self.count
        } else {
            self.version
        }
    }
    fn remaining(&self) -> usize {
        if self.count >= MAX_COUNT
            || self.version <= 0
            || (self.count > 0 && self.samples != self.mixed)
        {
            0
        } else {
            LIMIT.saturating_sub(self.bytes)
        }
    }
    pub fn accepts(&self, version: i64, samples: bool, size: usize) -> bool {
        version == self.version && samples == self.mixed && size <= self.remaining()
    }
    pub fn checkpoint(&self) -> bool {
        self.count > 0 && (self.remaining() < 1024 || self.refresh_legacy)
    }
    pub async fn append(
        &mut self,
        db: &mut SqliteConnection,
        book: &str,
        samples: bool,
        cipher: &str,
    ) -> Result<(), ApiError> {
        sqlx::query(
            "INSERT INTO book_deltas(book,sequence,base,samples,ciphertext) VALUES (?,?,?,?,?)",
        )
        .bind(book)
        .bind(self.count + 1)
        .bind(self.version)
        .bind(samples)
        .bind(cipher)
        .execute(db)
        .await?;
        self.count += 1;
        self.bytes += cipher.len();
        self.samples = samples;
        Ok(())
    }
    pub async fn response(
        &self,
        db: &mut SqliteConnection,
        book: &str,
        known: i64,
        cursor: i64,
    ) -> Result<Value, ApiError> {
        let since = if self.has_rows() && known <= self.version {
            known.saturating_sub(self.snapshot()).max(0)
        } else if self.samples && known == self.version && (0..=self.count).contains(&cursor) {
            cursor
        } else {
            0
        };
        let entries: Vec<(i64, i64, String)> = sqlx::query_as(
            "SELECT sequence,base,ciphertext FROM book_deltas WHERE book=? AND sequence>? ORDER BY sequence"
        ).bind(book).bind(since).fetch_all(db).await?;
        Ok(json!({
            "snapshot":self.snapshot(), "count":self.count, "entries":entries,
            "samples":self.samples, "mixed":self.mixed, "remaining":self.remaining(),
            "checkpoint":self.checkpoint()
        }))
    }
}
