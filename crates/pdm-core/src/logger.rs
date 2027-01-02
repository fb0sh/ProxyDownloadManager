use log::{set_logger, set_max_level, Level, LevelFilter, Log, Metadata, Record};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Rotate `proxydm.log` on startup if it exceeds 10 MiB.
const MAX_LOG_BYTES: u64 = 10 * 1024 * 1024;
/// Initial tail-read window for `read_logs` (64 KiB), avoiding reading huge log files.
const TAIL_WINDOW_BYTES: u64 = 64 * 1024;
/// Upper bound for tail-read expansion when callers ask for many lines.
const MAX_TAIL_BYTES: u64 = 2 * 1024 * 1024;

struct LogSink {
    writer: BufWriter<File>,
    path: PathBuf,
    written: u64,
}

static LOGGER: Logger = Logger {
    file: Mutex::new(None),
    is_open: AtomicBool::new(false),
};

pub struct Logger {
    file: Mutex<Option<LogSink>>,
    is_open: AtomicBool,
}

fn open_log_sink(path: &Path) -> Result<LogSink, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    rotate_if_oversized(path);
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    let written = file.metadata().map(|m| m.len()).unwrap_or(0);
    Ok(LogSink {
        writer: BufWriter::new(file),
        path: path.to_path_buf(),
        written,
    })
}

fn rotate_if_oversized(path: &Path) {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size <= MAX_LOG_BYTES {
        return;
    }
    let backup = path.with_extension("log.1");
    let _ = std::fs::remove_file(&backup);
    if std::fs::rename(path, &backup).is_err() {
        let _ = OpenOptions::new().write(true).truncate(true).open(path);
    }
}

impl Logger {
    pub fn new() -> Result<Self, String> {
        let path = Self::log_path();
        let sink = open_log_sink(&path)?;
        Ok(Self {
            file: Mutex::new(Some(sink)),
            is_open: AtomicBool::new(true),
        })
    }

    fn log_path() -> PathBuf {
        PathBuf::from(
            crate::state::gob::state_dir()
                .parent()
                .unwrap_or(&PathBuf::from("."))
                .to_path_buf(),
        )
        .join("logs/proxydm.log")
    }

    pub fn log(&self, level: &str, msg: &str) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let secs = now.as_secs();
        let msg = crate::headers::redact_log_cow(msg);
        let line = format!("[{}] [{}] {}\n", Self::fmt_time(secs), level, msg);
        self.write_line(level, &line);
    }

    fn write_line(&self, _level: &str, line: &str) {
        let mut guard = self.file.lock().unwrap_or_else(|e| e.into_inner());
        let Some(ref mut sink) = *guard else {
            return;
        };
        let bytes = line.as_bytes();
        if sink.writer.write_all(bytes).is_ok() {
            let _ = sink.writer.flush();
            sink.written = sink.written.saturating_add(bytes.len() as u64);
            if sink.written > MAX_LOG_BYTES {
                let path = sink.path.clone();
                // Drop old handle before renaming (required on Windows).
                *guard = None;
                if let Ok(reopened) = open_log_sink(&path) {
                    *guard = Some(reopened);
                } else {
                    self.is_open.store(false, Ordering::Release);
                }
            }
        }
    }

    pub fn info(&self, msg: &str) {
        self.log("INFO", msg);
    }
    pub fn warn(&self, msg: &str) {
        self.log("WARN", msg);
    }
    pub fn error(&self, msg: &str) {
        self.log("ERROR", msg);
    }

    fn fmt_time(secs: u64) -> String {
        let remaining = secs % 86400;
        let hours = remaining / 3600;
        let minutes = (remaining % 3600) / 60;
        let seconds = remaining % 60;
        let days_since_epoch = (secs / 86400).min(3_650_000_000) as i64;
        let (y, m, d) = civil_from_days(days_since_epoch);
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            y, m, d, hours, minutes, seconds
        )
    }
}

/// Howard Hinnant's O(1) civil-date conversion from days since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

impl Log for Logger {
    fn enabled(&self, _metadata: &Metadata) -> bool {
        self.is_open.load(Ordering::Acquire)
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let level = match record.level() {
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Info => "INFO",
            Level::Debug => "DEBUG",
            Level::Trace => "TRACE",
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let secs = now.as_secs();
        let raw = record.args().to_string();
        let msg = crate::headers::redact_log_cow(&raw);
        let line = format!(
            "[{}] [{}] [{}] {}\n",
            Logger::fmt_time(secs),
            level,
            record.module_path().unwrap_or("?"),
            msg
        );
        self.write_line(level, &line);
    }

    fn flush(&self) {
        let mut guard = self.file.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut sink) = *guard {
            let _ = sink.writer.flush();
        }
    }
}

/// Initialize the global logger. Call once at startup.
pub fn init_log() {
    let path = Logger::log_path();
    if let Ok(sink) = open_log_sink(&path) {
        let mut guard = LOGGER.file.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(sink);
        LOGGER.is_open.store(true, Ordering::Release);
    }
    let _ = set_logger(&LOGGER);
    #[cfg(debug_assertions)]
    set_max_level(LevelFilter::Debug);
    #[cfg(not(debug_assertions))]
    set_max_level(LevelFilter::Info);
}

pub fn log_path_str() -> String {
    Logger::log_path().to_string_lossy().to_string()
}

fn read_tail_lines(path: &Path, max_lines: usize) -> Result<Vec<String>, String> {
    if max_lines == 0 || !path.exists() {
        return Ok(Vec::new());
    }
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let file_len = file.metadata().map_err(|e| e.to_string())?.len();
    if file_len == 0 {
        return Ok(Vec::new());
    }

    let mut window = TAIL_WINDOW_BYTES;
    loop {
        let read_len = file_len.min(window);
        let start = file_len - read_len;
        file.seek(SeekFrom::Start(start))
            .map_err(|e| e.to_string())?;
        let mut buf = Vec::with_capacity(read_len as usize);
        file.read_to_end(&mut buf).map_err(|e| e.to_string())?;

        let text = String::from_utf8_lossy(&buf);
        // When we started mid-file, drop the first potentially truncated line.
        let slice = if start > 0 {
            match text.find('\n') {
                Some(nl) => &text[nl + 1..],
                None => "",
            }
        } else {
            &text
        };

        let lines: Vec<String> = slice
            .lines()
            .rev()
            .take(max_lines)
            .map(|l| l.to_string())
            .collect();

        if lines.len() >= max_lines || start == 0 || window >= MAX_TAIL_BYTES {
            return Ok(lines);
        }
        window = (window * 2).min(MAX_TAIL_BYTES);
    }
}

pub fn read_logs(max_lines: usize) -> Result<Vec<String>, String> {
    log::logger().flush();
    LOGGER.flush();
    let path = Logger::log_path();
    read_tail_lines(&path, max_lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_logger_can_construct() {
        let logger = Logger::new();
        assert!(logger.is_ok());
    }

    #[test]
    fn test_read_logs_no_error() {
        let result = read_logs(100);
        assert!(result.is_ok());
    }

    #[test]
    fn test_log_path_ends_correctly() {
        let path = log_path_str();
        // Tests pin the home directory to a temp dir, so the path is
        // `{test-home}/logs/proxydm.log` rather than ~/.ProxyDM.
        assert!(
            path.ends_with("logs/proxydm.log") || path.ends_with("logs\\proxydm.log"),
            "{path}"
        );
        assert!(path.contains("pdm_test_home_"), "{path}");
    }

    #[test]
    fn test_logger_flushes_info_for_read_logs() {
        let logger = Logger::new().unwrap();
        let marker = format!("flush-marker-{}", std::process::id());
        logger.info(&marker);
        let lines = read_logs(20).unwrap();
        assert!(
            lines.iter().any(|l| l.contains(&marker)),
            "recent INFO log must be flushed and visible in read_logs: {lines:?}"
        );
    }

    #[test]
    fn test_read_tail_lines_reads_end_of_large_file() {
        let dir = std::env::temp_dir().join(format!("pdm_tail_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("big.log");
        {
            let mut f = File::create(&path).unwrap();
            for i in 0..4000 {
                writeln!(f, "line-{i:04} {}", "x".repeat(40)).unwrap();
            }
        }
        let lines = read_tail_lines(&path, 5).unwrap();
        assert_eq!(lines.len(), 5);
        assert!(lines[0].starts_with("line-3999"));
        assert!(lines[4].starts_with("line-3995"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_rotate_if_oversized_rotates_over_10_mib() {
        let dir = std::env::temp_dir().join(format!("pdm_rotate_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("proxydm.log");
        {
            let f = File::create(&path).unwrap();
            f.set_len(MAX_LOG_BYTES + 1024).unwrap();
        }
        rotate_if_oversized(&path);
        assert!(!path.exists(), "oversized log should be rotated away");
        let backup = dir.join("proxydm.log.1");
        assert!(backup.exists(), "backup log.1 should exist");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_fmt_time_known_dates_and_leap_day() {
        assert_eq!(Logger::fmt_time(0), "1970-01-01 00:00:00");
        // 2024-02-29 12:34:56 UTC
        assert_eq!(Logger::fmt_time(1_709_210_096), "2024-02-29 12:34:56");
        // 2026-12-31 23:59:59 UTC
        assert_eq!(Logger::fmt_time(1_798_761_599), "2026-12-31 23:59:59");
    }
}
