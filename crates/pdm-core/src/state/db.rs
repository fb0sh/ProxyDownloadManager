use crate::types::*;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;

const SELECT_ALL_SQL: &str =
    "SELECT id, url, file_name, save_path, total_size, downloaded, status, last_try, \
            created_at, proxy_name, connections, parts, resumable, headers, final_url, \
            content_type, etag, last_modified, rate_limit_bps, error_code, error_message, \
            http_status, retry_count, last_error_at \
     FROM downloads";

const SELECT_BY_ID_SQL: &str =
    "SELECT id, url, file_name, save_path, total_size, downloaded, status, last_try, \
            created_at, proxy_name, connections, parts, resumable, headers, final_url, \
            content_type, etag, last_modified, rate_limit_bps, error_code, error_message, \
            http_status, retry_count, last_error_at \
     FROM downloads WHERE id=?1";

const SELECT_LIVE_SQL: &str =
    "SELECT id, url, file_name, save_path, total_size, downloaded, status, last_try, \
            created_at, proxy_name, connections, parts, resumable, headers, final_url, \
            content_type, etag, last_modified, rate_limit_bps, error_code, error_message, \
            http_status, retry_count, last_error_at \
     FROM downloads WHERE status IN ('downloading','connecting','retrying','merging')";

const SELECT_ACTIVE_DUPLICATE_URL_SQL: &str = "SELECT id FROM downloads \
     WHERE (url=?1 OR (final_url != '' AND final_url=?1)) \
       AND status IN ('downloading','connecting','retrying','merging','queued','paused') \
     LIMIT 1";

const SELECT_RESERVED_PATHS_SQL: &str = "SELECT save_path FROM downloads \
     WHERE status IN ('downloading','connecting','retrying','merging','queued','paused')";

const INSERT_SQL: &str =
    "INSERT INTO downloads (id, url, file_name, save_path, total_size, downloaded, status, last_try, \
                            created_at, proxy_name, connections, parts, resumable, \
                            headers, final_url, content_type, etag, last_modified, rate_limit_bps, \
                            error_code, error_message, http_status, retry_count, last_error_at) \
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, \
             ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)";

const UPDATE_SQL: &str =
    "UPDATE downloads SET url=?1, file_name=?2, save_path=?3, total_size=?4, downloaded=?5, \
                          status=?6, last_try=?7, created_at=?8, proxy_name=?9, \
                          connections=?10, parts=?11, resumable=?12, \
                          headers=?13, final_url=?14, content_type=?15, etag=?16, \
                          last_modified=?17, rate_limit_bps=?18, error_code=?19, \
                          error_message=?20, http_status=?21, retry_count=?22, last_error_at=?23 \
     WHERE id=?24";

const FLUSH_DOWNLOADED_SQL: &str = "UPDATE downloads SET downloaded=?1 \
     WHERE id=?2 AND status IN ('downloading','connecting','retrying','merging')";

const SELECT_PARTS_SQL: &str = "SELECT parts, total_size FROM downloads WHERE id=?1";

const FLUSH_PARTS_SQL: &str = "UPDATE downloads SET downloaded=?1, parts=?2 \
     WHERE id=?3 AND status IN ('downloading','connecting','retrying','merging')";

const UPDATE_TOTAL_IF_UNKNOWN_SQL: &str =
    "UPDATE downloads SET total_size=?1 WHERE id=?2 AND total_size=0";

const UPDATE_STATUS_IF_LIVE_SQL: &str = "UPDATE downloads SET status=?1 \
     WHERE id=?2 AND status NOT IN ('paused','completed') AND status NOT LIKE 'failed%'";

const SELECT_TOTAL_SIZE_SQL: &str = "SELECT total_size FROM downloads WHERE id=?1";

const RESET_PARTS_SINGLE_SQL: &str = "UPDATE downloads SET parts=?1, downloaded=?2, resumable=0 \
     WHERE id=?3 AND status IN ('downloading','queued','connecting','retrying','merging')";

const UPDATE_CONNECTIONS_SQL: &str = "UPDATE downloads SET connections=?1 WHERE id=?2";
const UPDATE_RATE_LIMIT_SQL: &str = "UPDATE downloads SET rate_limit_bps=?1 WHERE id=?2";
const UPDATE_PROXY_NAME_SQL: &str = "UPDATE downloads SET proxy_name=?1 WHERE id=?2";
const UPDATE_SOURCE_SQL: &str = "UPDATE downloads SET url=?1, final_url=?2, headers=?3, \
     etag=?4, last_modified=?5, content_type=?6 WHERE id=?7";

const DELETE_SQL: &str = "DELETE FROM downloads WHERE id=?1";

const MAX_ID_SQL: &str = "SELECT COALESCE(MAX(id), 0) FROM downloads";

fn row_get_str(row: &rusqlite::Row, idx: usize) -> String {
    row.get::<_, String>(idx).unwrap_or_default()
}

fn row_to_item(row: &rusqlite::Row) -> rusqlite::Result<DownloadItem> {
    let status_str: String = row.get(6)?;
    let parts_str: String = row.get(11)?;
    let resumable: Option<i32> = row.get(12)?;
    let headers_str: String = row.get(13).unwrap_or_else(|_| "{}".into());
    let http_status: Option<i64> = row.get::<_, Option<i64>>(21).unwrap_or(None);

    Ok(DownloadItem {
        id: row.get(0)?,
        url: row.get(1)?,
        file_name: row.get(2)?,
        save_path: row.get(3)?,
        total_size: row.get(4)?,
        downloaded: row.get(5)?,
        status: parse_status(&status_str),
        last_try: row.get(7)?,
        created_at: row.get(8)?,
        proxy_name: row.get(9)?,
        connections: row.get(10)?,
        parts: serde_json::from_str(&parts_str).unwrap_or_default(),
        resumable: resumable.map(|v| v != 0),
        headers: serde_json::from_str(&headers_str).unwrap_or_default(),
        final_url: row_get_str(row, 14),
        content_type: row_get_str(row, 15),
        etag: row_get_str(row, 16),
        last_modified: row_get_str(row, 17),
        rate_limit_bps: row.get(18).unwrap_or(0),
        error_code: row_get_str(row, 19),
        error_message: row_get_str(row, 20),
        http_status: http_status.map(|v| v as u16),
        retry_count: row.get(22).unwrap_or(0),
        last_error_at: row_get_str(row, 23),
    })
}

fn build_parts_from_ranges(
    ranges: &[(u64, u64)],
    part_downloaded: &[u64],
) -> Vec<crate::types::DownloadPart> {
    ranges
        .iter()
        .zip(part_downloaded.iter())
        .enumerate()
        .map(|(i, (&(start, end), &d))| {
            let len = end.saturating_sub(start);
            let status = if d >= len && len > 0 {
                crate::types::PartStatus::Completed
            } else if d > 0 {
                crate::types::PartStatus::Downloading
            } else {
                crate::types::PartStatus::Pending
            };
            crate::types::DownloadPart {
                index: i as u32,
                start,
                end,
                downloaded: d,
                temp_path: String::new(),
                status,
                retries: 0,
            }
        })
        .collect()
}

fn flush_one_progress(
    conn: &Connection,
    id: u64,
    downloaded: u64,
    part_downloaded: Option<&[u64]>,
    cached_ranges: Option<&[(u64, u64)]>,
) -> PdmResult<()> {
    let Some(part_downloaded) = part_downloaded else {
        let mut stmt = conn
            .prepare_cached(FLUSH_DOWNLOADED_SQL)
            .map_err(PdmError::from)?;
        stmt.execute(params![downloaded, id])
            .map_err(PdmError::from)?;
        return Ok(());
    };
    // Fast path: when runtime already cached the immutable part ranges, build
    // the JSON directly in memory — zero SQLite SELECT and zero JSON parse.
    let parts = if let Some(ranges) =
        cached_ranges.filter(|r| !r.is_empty() && r.len() == part_downloaded.len())
    {
        build_parts_from_ranges(ranges, part_downloaded)
    } else {
        let row: Option<(String, u64)> = {
            let mut stmt = conn
                .prepare_cached(SELECT_PARTS_SQL)
                .map_err(PdmError::from)?;
            stmt.query_row(params![id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
                .map_err(PdmError::from)?
        };
        let Some((parts_str, total_size)) = row else {
            return Ok(());
        };
        let mut parts: Vec<crate::types::DownloadPart> =
            serde_json::from_str(&parts_str).unwrap_or_default();
        if parts.is_empty() && !part_downloaded.is_empty() {
            parts = vec![crate::types::DownloadPart {
                index: 0,
                start: 0,
                end: total_size,
                downloaded: part_downloaded.first().copied().unwrap_or(0),
                temp_path: String::new(),
                status: crate::types::PartStatus::Downloading,
                retries: 0,
            }];
        } else {
            for (i, d) in part_downloaded.iter().enumerate() {
                if let Some(part) = parts.get_mut(i) {
                    part.downloaded = *d;
                    let len = part.end.saturating_sub(part.start);
                    if *d >= len && len > 0 {
                        part.status = crate::types::PartStatus::Completed;
                    } else if *d > 0 {
                        part.status = crate::types::PartStatus::Downloading;
                    }
                }
            }
        }
        parts
    };
    let parts_str = serde_json::to_string(&parts).map_err(PdmError::from)?;
    let mut stmt = conn
        .prepare_cached(FLUSH_PARTS_SQL)
        .map_err(PdmError::from)?;
    stmt.execute(params![downloaded, parts_str, id])
        .map_err(PdmError::from)?;
    Ok(())
}

pub struct Db {
    conn: Mutex<Connection>,
}

impl Db {
    fn db_path() -> PathBuf {
        let home = crate::state::gob::state_dir()
            .parent()
            .unwrap_or(&std::path::PathBuf::from("."))
            .to_path_buf();
        home.join("state/downloads.db")
    }

    pub fn new() -> PdmResult<Self> {
        let path = Self::db_path();
        Self::from_path(&path)
    }

    /// Test helper — create Db at specific path
    pub(crate) fn from_path(path: &std::path::Path) -> PdmResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(PdmError::from)?;
        }
        let conn = Connection::open(path).map_err(PdmError::from)?;
        let db = Db {
            conn: Mutex::new(conn),
        };
        db.init()?;
        Ok(db)
    }

    fn init(&self) -> PdmResult<()> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        conn.execute_batch(
            "PRAGMA busy_timeout=5000;
             PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA temp_store=MEMORY;
             PRAGMA cache_size=-16000;
             PRAGMA mmap_size=67108864;
             CREATE TABLE IF NOT EXISTS downloads (
                id INTEGER PRIMARY KEY,
                url TEXT NOT NULL,
                file_name TEXT NOT NULL,
                save_path TEXT NOT NULL,
                total_size INTEGER NOT NULL DEFAULT 0,
                downloaded INTEGER NOT NULL DEFAULT 0,
                status TEXT NOT NULL DEFAULT 'queued',
                last_try TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL,
                proxy_name TEXT NOT NULL DEFAULT '',
                connections INTEGER NOT NULL DEFAULT 4,
                parts TEXT NOT NULL DEFAULT '[]',
                resumable INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_downloads_status ON downloads(status);",
        )
        .map_err(PdmError::from)?;
        migrate_columns(&conn)?;
        Ok(())
    }

    /// Return the maximum download ID in the database, or 0 if empty.
    /// Used to initialize the worker pool's ID counter across restarts.
    pub fn max_id(&self) -> PdmResult<u64> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let mut stmt = conn.prepare_cached(MAX_ID_SQL).map_err(PdmError::from)?;
        let max: u64 = stmt
            .query_row([], |row| row.get(0))
            .map_err(PdmError::from)?;
        Ok(max)
    }

    pub fn list_downloads(&self) -> PdmResult<Vec<DownloadItem>> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let mut stmt = conn
            .prepare_cached(SELECT_ALL_SQL)
            .map_err(PdmError::from)?;

        let rows = stmt.query_map([], row_to_item).map_err(PdmError::from)?;

        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(PdmError::from)?);
        }
        Ok(items)
    }

    /// Targeted query for startup recovery: only live rows instead of scanning
    /// the entire historical table.
    pub fn list_live_downloads(&self) -> PdmResult<Vec<DownloadItem>> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let mut stmt = conn
            .prepare_cached(SELECT_LIVE_SQL)
            .map_err(PdmError::from)?;
        let rows = stmt.query_map([], row_to_item).map_err(PdmError::from)?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(PdmError::from)?);
        }
        Ok(items)
    }

    /// Targeted query for active/queued/paused duplicate URL detection.
    pub fn find_active_duplicate_url(&self, url: &str) -> PdmResult<Option<u64>> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let mut stmt = conn
            .prepare_cached(SELECT_ACTIVE_DUPLICATE_URL_SQL)
            .map_err(PdmError::from)?;
        stmt.query_row(params![url], |row| row.get(0))
            .optional()
            .map_err(PdmError::from)
    }

    /// Return all `save_path`s currently claimed by live, queued, or paused downloads.
    pub fn list_reserved_save_paths(&self) -> PdmResult<HashSet<String>> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let mut stmt = conn
            .prepare_cached(SELECT_RESERVED_PATHS_SQL)
            .map_err(PdmError::from)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(PdmError::from)?;
        let mut set = HashSet::new();
        for row in rows {
            set.insert(row.map_err(PdmError::from)?);
        }
        Ok(set)
    }

    pub fn insert_download(&self, item: &DownloadItem) -> PdmResult<()> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let parts_str = serde_json::to_string(&item.parts).map_err(PdmError::from)?;
        let headers_str = serde_json::to_string(&item.headers).unwrap_or_else(|_| "{}".into());
        let mut stmt = conn.prepare_cached(INSERT_SQL).map_err(PdmError::from)?;
        stmt.execute(params![
            item.id,
            item.url,
            item.file_name,
            item.save_path,
            item.total_size,
            item.downloaded,
            status_to_string(&item.status),
            item.last_try,
            item.created_at,
            item.proxy_name,
            item.connections,
            parts_str,
            item.resumable.map(|v| if v { 1 } else { 0 }),
            headers_str,
            item.final_url,
            item.content_type,
            item.etag,
            item.last_modified,
            item.rate_limit_bps,
            item.error_code,
            item.error_message,
            item.http_status.map(|v| v as i64),
            item.retry_count,
            item.last_error_at,
        ])
        .map_err(PdmError::from)?;
        Ok(())
    }

    pub fn get_by_id(&self, id: u64) -> PdmResult<Option<DownloadItem>> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let mut stmt = conn
            .prepare_cached(SELECT_BY_ID_SQL)
            .map_err(PdmError::from)?;

        stmt.query_row(params![id], row_to_item)
            .optional()
            .map_err(PdmError::from)
    }

    /// Flush progress: `downloaded` and `parts` land in one statement under one
    /// lock, so the two columns can never describe different histories (the old
    /// two-statement flush is what crash recovery had to paper over).
    pub fn flush_progress(
        &self,
        id: u64,
        downloaded: u64,
        part_downloaded: Option<&[u64]>,
    ) -> PdmResult<()> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        flush_one_progress(&conn, id, downloaded, part_downloaded, None)
    }

    /// Flush a batch of active downloads inside a single SQLite transaction.
    pub fn flush_progress_batch(
        &self,
        entries: &[(u64, u64, Option<Vec<u64>>)],
    ) -> PdmResult<usize> {
        if entries.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock().map_err(PdmError::from)?;
        let tx = conn.transaction().map_err(PdmError::from)?;
        let mut flushed = 0usize;
        for (id, downloaded, parts) in entries {
            flush_one_progress(&tx, *id, *downloaded, parts.as_deref(), None)?;
            flushed += 1;
        }
        tx.commit().map_err(PdmError::from)?;
        Ok(flushed)
    }

    /// Flush a batch of active downloads with runtime-cached part ranges so
    /// SQLite only executes `UPDATE` (skipping `SELECT` + JSON parse per row).
    #[allow(clippy::type_complexity)]
    pub(crate) fn flush_progress_batch_with_ranges(
        &self,
        entries: &[(u64, u64, Option<Vec<u64>>, Option<Vec<(u64, u64)>>)],
    ) -> PdmResult<usize> {
        if entries.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock().map_err(PdmError::from)?;
        let tx = conn.transaction().map_err(PdmError::from)?;
        let mut flushed = 0usize;
        for (id, downloaded, parts, ranges) in entries {
            flush_one_progress(&tx, *id, *downloaded, parts.as_deref(), ranges.as_deref())?;
            flushed += 1;
        }
        tx.commit().map_err(PdmError::from)?;
        Ok(flushed)
    }

    /// Targeted single-column update (avoids full-row JSON roundtrip and never
    /// clobbers concurrent `status`/`downloaded`/`parts` updates).
    pub fn update_connections(&self, id: u64, connections: u32) -> PdmResult<()> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let mut stmt = conn
            .prepare_cached(UPDATE_CONNECTIONS_SQL)
            .map_err(PdmError::from)?;
        let changed = stmt
            .execute(params![connections, id])
            .map_err(PdmError::from)?;
        if changed == 0 {
            return Err(PdmError::NotFound(id));
        }
        Ok(())
    }

    /// Targeted single-column update for per-download rate limit.
    pub fn update_rate_limit(&self, id: u64, rate_limit_bps: u64) -> PdmResult<()> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let mut stmt = conn
            .prepare_cached(UPDATE_RATE_LIMIT_SQL)
            .map_err(PdmError::from)?;
        let changed = stmt
            .execute(params![rate_limit_bps, id])
            .map_err(PdmError::from)?;
        if changed == 0 {
            return Err(PdmError::NotFound(id));
        }
        Ok(())
    }

    /// Targeted single-column update for proxy selection.
    pub fn update_proxy_name(&self, id: u64, proxy_name: &str) -> PdmResult<()> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let mut stmt = conn
            .prepare_cached(UPDATE_PROXY_NAME_SQL)
            .map_err(PdmError::from)?;
        let changed = stmt
            .execute(params![proxy_name, id])
            .map_err(PdmError::from)?;
        if changed == 0 {
            return Err(PdmError::NotFound(id));
        }
        Ok(())
    }

    /// Targeted source metadata update for `refresh_url` without touching
    /// `status`, `downloaded`, or `parts`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update_source(
        &self,
        id: u64,
        url: &str,
        final_url: &str,
        headers: &std::collections::HashMap<String, String>,
        etag: &str,
        last_modified: &str,
        content_type: &str,
    ) -> PdmResult<()> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let headers_str = serde_json::to_string(headers).unwrap_or_else(|_| "{}".into());
        let mut stmt = conn
            .prepare_cached(UPDATE_SOURCE_SQL)
            .map_err(PdmError::from)?;
        let changed = stmt
            .execute(params![
                url,
                final_url,
                headers_str,
                etag,
                last_modified,
                content_type,
                id,
            ])
            .map_err(PdmError::from)?;
        if changed == 0 {
            return Err(PdmError::NotFound(id));
        }
        Ok(())
    }

    /// Targeted update for HLS segment count discovery without deserializing parts/headers.
    pub fn update_total_size_if_unknown(&self, id: u64, total: u64) -> PdmResult<()> {
        if total == 0 {
            return Ok(());
        }
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let mut stmt = conn
            .prepare_cached(UPDATE_TOTAL_IF_UNKNOWN_SQL)
            .map_err(PdmError::from)?;
        stmt.execute(params![total, id]).map_err(PdmError::from)?;
        Ok(())
    }

    /// Targeted status update for phase changes on live rows without deserializing parts/headers.
    pub fn update_status_if_live(&self, id: u64, status: &DownloadStatus) -> PdmResult<()> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let mut stmt = conn
            .prepare_cached(UPDATE_STATUS_IF_LIVE_SQL)
            .map_err(PdmError::from)?;
        stmt.execute(params![status_to_string(status), id])
            .map_err(PdmError::from)?;
        Ok(())
    }

    /// Replace parts with a single Progress Map cell (Single / degrade).
    pub fn reset_parts_to_single(&self, id: u64, downloaded: u64) -> PdmResult<()> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let total_size: Option<u64> = {
            let mut stmt = conn
                .prepare_cached(SELECT_TOTAL_SIZE_SQL)
                .map_err(PdmError::from)?;
            stmt.query_row(params![id], |r| r.get(0))
                .optional()
                .map_err(PdmError::from)?
        };
        let Some(total_size) = total_size else {
            return Ok(());
        };
        let parts = vec![crate::types::DownloadPart {
            index: 0,
            start: 0,
            end: total_size,
            downloaded,
            temp_path: String::new(),
            status: if downloaded >= total_size && total_size > 0 {
                crate::types::PartStatus::Completed
            } else if downloaded > 0 {
                crate::types::PartStatus::Downloading
            } else {
                crate::types::PartStatus::Pending
            },
            retries: 0,
        }];
        let parts_str = serde_json::to_string(&parts).map_err(PdmError::from)?;
        // 'queued' included: a degrade can fire before the DownloadStarted
        // event flipped the admission-queued row to downloading.
        // resumable=0: the reset means the server's Range support failed (or
        // was never there) — future resumes must go straight to Single
        // instead of degrading through another truncate.
        let mut stmt = conn
            .prepare_cached(RESET_PARTS_SINGLE_SQL)
            .map_err(PdmError::from)?;
        stmt.execute(params![parts_str, downloaded, id])
            .map_err(PdmError::from)?;
        Ok(())
    }

    pub fn update_download(&self, item: &DownloadItem) -> PdmResult<()> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let parts_str = serde_json::to_string(&item.parts).map_err(PdmError::from)?;
        let headers_str = serde_json::to_string(&item.headers).unwrap_or_else(|_| "{}".into());
        let mut stmt = conn.prepare_cached(UPDATE_SQL).map_err(PdmError::from)?;
        stmt.execute(params![
            item.url,
            item.file_name,
            item.save_path,
            item.total_size,
            item.downloaded,
            status_to_string(&item.status),
            item.last_try,
            item.created_at,
            item.proxy_name,
            item.connections,
            parts_str,
            item.resumable.map(|v| if v { 1 } else { 0 }),
            headers_str,
            item.final_url,
            item.content_type,
            item.etag,
            item.last_modified,
            item.rate_limit_bps,
            item.error_code,
            item.error_message,
            item.http_status.map(|v| v as i64),
            item.retry_count,
            item.last_error_at,
            item.id,
        ])
        .map_err(PdmError::from)?;
        Ok(())
    }

    pub fn delete_download(&self, id: u64) -> PdmResult<()> {
        let conn = self.conn.lock().map_err(PdmError::from)?;
        let mut stmt = conn.prepare_cached(DELETE_SQL).map_err(PdmError::from)?;
        stmt.execute(params![id]).map_err(PdmError::from)?;
        Ok(())
    }
}

fn parse_status(s: &str) -> DownloadStatus {
    match s {
        "downloading" => DownloadStatus::Downloading,
        "paused" => DownloadStatus::Paused,
        "completed" => DownloadStatus::Completed,
        "connecting" => DownloadStatus::Connecting,
        "retrying" => DownloadStatus::Retrying,
        "merging" => DownloadStatus::Merging,
        s if s.starts_with("failed") => {
            let msg = s.strip_prefix("failed:").unwrap_or("");
            DownloadStatus::Failed(msg.to_string())
        }
        _ => DownloadStatus::Queued,
    }
}

fn status_to_string(s: &DownloadStatus) -> String {
    match s {
        DownloadStatus::Downloading => "downloading".to_string(),
        DownloadStatus::Paused => "paused".to_string(),
        DownloadStatus::Completed => "completed".to_string(),
        DownloadStatus::Failed(msg) => format!("failed:{}", msg),
        DownloadStatus::Queued => "queued".to_string(),
        DownloadStatus::Connecting => "connecting".to_string(),
        DownloadStatus::Retrying => "retrying".to_string(),
        DownloadStatus::Merging => "merging".to_string(),
    }
}

fn migrate_columns(conn: &rusqlite::Connection) -> PdmResult<()> {
    let existing = {
        let mut stmt = conn
            .prepare("PRAGMA table_info(downloads)")
            .map_err(PdmError::from)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(PdmError::from)?;
        let mut names = std::collections::HashSet::new();
        for row in rows {
            names.insert(row.map_err(PdmError::from)?);
        }
        names
    };
    let wanted = [
        ("headers", "TEXT NOT NULL DEFAULT '{}'"),
        ("final_url", "TEXT NOT NULL DEFAULT ''"),
        ("content_type", "TEXT NOT NULL DEFAULT ''"),
        ("etag", "TEXT NOT NULL DEFAULT ''"),
        ("last_modified", "TEXT NOT NULL DEFAULT ''"),
        ("rate_limit_bps", "INTEGER NOT NULL DEFAULT 0"),
        ("error_code", "TEXT NOT NULL DEFAULT ''"),
        ("error_message", "TEXT NOT NULL DEFAULT ''"),
        ("http_status", "INTEGER"),
        ("retry_count", "INTEGER NOT NULL DEFAULT 0"),
        ("last_error_at", "TEXT NOT NULL DEFAULT ''"),
    ];
    for (name, decl) in wanted {
        if !existing.contains(name) {
            conn.execute(
                &format!("ALTER TABLE downloads ADD COLUMN {} {}", name, decl),
                [],
            )
            .map_err(PdmError::from)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db() -> Db {
        let dir = std::env::temp_dir().join(format!("pdm_test_{}_{}", std::process::id(), rand()));
        std::fs::create_dir_all(&dir).ok();
        let path = dir.join("test.db");
        Db::from_path(&path).expect("Failed to create test DB")
    }

    fn rand() -> u64 {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos() as u64
    }

    fn sample_item(id: u64) -> DownloadItem {
        DownloadItem {
            id,
            url: format!("https://example.com/file{}.zip", id),
            file_name: format!("file{}.zip", id),
            save_path: format!("/tmp/file{}.zip", id),
            total_size: 1000,
            downloaded: 0,
            status: DownloadStatus::Queued,
            connections: 4,
            resumable: Some(true),
            created_at: "2026-01-01".to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn test_insert_and_list() {
        let db = test_db();
        let item = sample_item(1);
        db.insert_download(&item).unwrap();
        let items = db.list_downloads().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, 1);
        assert_eq!(items[0].file_name, "file1.zip");
    }

    #[test]
    fn test_update() {
        let db = test_db();
        let mut item = sample_item(1);
        db.insert_download(&item).unwrap();
        item.downloaded = 500;
        item.status = DownloadStatus::Downloading;
        db.update_download(&item).unwrap();
        let items = db.list_downloads().unwrap();
        assert_eq!(items[0].downloaded, 500);
    }

    #[test]
    fn test_delete() {
        let db = test_db();
        db.insert_download(&sample_item(1)).unwrap();
        db.insert_download(&sample_item(2)).unwrap();
        db.delete_download(1).unwrap();
        let items = db.list_downloads().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, 2);
    }

    #[test]
    fn test_status_persistence() {
        let db = test_db();
        let mut item = sample_item(1);
        item.status = DownloadStatus::Failed("timeout".to_string());
        db.insert_download(&item).unwrap();
        let items = db.list_downloads().unwrap();
        assert_eq!(format!("{:?}", items[0].status), "Failed(\"timeout\")");
    }

    #[test]
    fn test_empty_list() {
        let db = test_db();
        let items = db.list_downloads().unwrap();
        assert_eq!(items.len(), 0);
    }

    #[test]
    fn test_delete_nonexistent() {
        let db = test_db();
        db.delete_download(999).unwrap();
    }

    #[test]
    fn test_status_roundtrip_all_variants() {
        let statuses = vec![
            DownloadStatus::Downloading,
            DownloadStatus::Paused,
            DownloadStatus::Completed,
            DownloadStatus::Queued,
            DownloadStatus::Failed("connection refused".to_string()),
            DownloadStatus::Failed("".to_string()),
        ];
        for status in &statuses {
            let db = test_db();
            let mut item = sample_item(1);
            item.status = status.clone();
            db.insert_download(&item).unwrap();
            let items = db.list_downloads().unwrap();
            assert!(
                format!("{:?}", items[0].status) == format!("{:?}", status),
                "Roundtrip failed for {:?}",
                status
            );
        }
    }

    #[test]
    fn test_parse_status_handles_edge_cases() {
        assert!(matches!(
            parse_status("downloading"),
            DownloadStatus::Downloading
        ));
        assert!(matches!(parse_status("paused"), DownloadStatus::Paused));
        assert!(matches!(
            parse_status("completed"),
            DownloadStatus::Completed
        ));
        assert!(matches!(parse_status("queued"), DownloadStatus::Queued));
        assert!(
            matches!(parse_status("failed:timeout"), DownloadStatus::Failed(msg) if msg == "timeout")
        );
        assert!(matches!(parse_status("failed:"), DownloadStatus::Failed(msg) if msg == ""));
        assert!(matches!(parse_status("failed"), DownloadStatus::Failed(msg) if msg == ""));
        assert!(matches!(parse_status("unknown"), DownloadStatus::Queued));
    }

    #[test]
    fn test_targeted_queries_and_batch_flush() {
        let db = test_db();
        let mut live = sample_item(1);
        live.status = DownloadStatus::Downloading;
        live.parts = vec![DownloadPart {
            index: 0,
            start: 0,
            end: 1000,
            downloaded: 0,
            temp_path: String::new(),
            status: PartStatus::Pending,
            retries: 0,
        }];
        let mut completed = sample_item(2);
        completed.status = DownloadStatus::Completed;
        let mut paused = sample_item(3);
        paused.status = DownloadStatus::Paused;

        db.insert_download(&live).unwrap();
        db.insert_download(&completed).unwrap();
        db.insert_download(&paused).unwrap();

        let live_rows = db.list_live_downloads().unwrap();
        assert_eq!(live_rows.len(), 1);
        assert_eq!(live_rows[0].id, 1);

        assert_eq!(
            db.find_active_duplicate_url("https://example.com/file1.zip")
                .unwrap(),
            Some(1)
        );
        assert_eq!(
            db.find_active_duplicate_url("https://example.com/file2.zip")
                .unwrap(),
            None
        );
        assert_eq!(
            db.find_active_duplicate_url("https://example.com/file3.zip")
                .unwrap(),
            Some(3)
        );

        let reserved = db.list_reserved_save_paths().unwrap();
        assert!(reserved.contains("/tmp/file1.zip"));
        assert!(!reserved.contains("/tmp/file2.zip"));
        assert!(reserved.contains("/tmp/file3.zip"));

        let flushed = db
            .flush_progress_batch(&[(1, 450, Some(vec![450]))])
            .unwrap();
        assert_eq!(flushed, 1);
        let got = db.get_by_id(1).unwrap().unwrap();
        assert_eq!(got.downloaded, 450);
        assert_eq!(got.parts[0].downloaded, 450);

        // Cached-range batch flush writes exact parts without SELECT/parse.
        let flushed2 = db
            .flush_progress_batch_with_ranges(&[(1, 900, Some(vec![900]), Some(vec![(0, 1000)]))])
            .unwrap();
        assert_eq!(flushed2, 1);
        let got2 = db.get_by_id(1).unwrap().unwrap();
        assert_eq!(got2.downloaded, 900);
        assert_eq!(got2.parts[0].downloaded, 900);
        assert_eq!(got2.parts[0].end, 1000);
    }

    #[test]
    fn test_targeted_column_updates_do_not_clobber_status_or_progress() {
        let db = test_db();
        let mut item = sample_item(10);
        item.status = DownloadStatus::Completed;
        item.downloaded = 1000;
        db.insert_download(&item).unwrap();

        db.update_connections(10, 16).unwrap();
        db.update_rate_limit(10, 512_000).unwrap();
        db.update_proxy_name(10, "clash").unwrap();

        let got = db.get_by_id(10).unwrap().unwrap();
        assert_eq!(got.connections, 16);
        assert_eq!(got.rate_limit_bps, 512_000);
        assert_eq!(got.proxy_name, "clash");
        assert!(matches!(got.status, DownloadStatus::Completed));
        assert_eq!(got.downloaded, 1000);

        assert!(matches!(
            db.update_connections(999, 4),
            Err(PdmError::NotFound(999))
        ));
        assert!(matches!(
            db.update_rate_limit(999, 1),
            Err(PdmError::NotFound(999))
        ));
        assert!(matches!(
            db.update_proxy_name(999, "p"),
            Err(PdmError::NotFound(999))
        ));
    }
}
