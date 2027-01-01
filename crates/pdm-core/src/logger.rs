use log::{set_logger, set_max_level, Level, LevelFilter, Log, Metadata, Record};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Rotate `proxydm.log` on startup if it exceeds 10 MiB.
const MAX_LOG_BYTES: u64 = 10 * 1024 * 1024;
/// Initial tail-read window for `read_logs` (64 KiB), avoiding reading huge log files.
const TAIL_WINDOW_BYTES: u64 = 64 * 1024;
/// Upper bound for tail-read expansion when callers ask for many lines.
const MAX_TAIL_BYTES: u64 = 2 * 1024 * 1024;

static LOGGER: Logger = Logger {
    file: Mutex::new(None),
};

pub struct Logger {
    file: Mutex<Option<BufWriter<File>>>,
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
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        rotate_if_oversized(&path);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            file: Mutex::new(Some(BufWriter::new(file))),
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
        if let Some(ref mut f) = *guard {
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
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
        let days_since_epoch = secs / 86400;

        let mut y = 1970i64;
        let mut remaining_days = days_since_epoch as i64;

        loop {
            let days_in_year = if is_leap(y) { 366 } else { 365 };
            if remaining_days < days_in_year {
                break;
            }
            remaining_days -= days_in_year;
            y += 1;
        }

        let month_days = if is_leap(y) {
            [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
        } else {
            [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
        };

        let mut m = 0;
        for &days_in_m in &month_days {
            if remaining_days < days_in_m {
                break;
            }
            remaining_days -= days_in_m;
            m += 1;
        }

        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            y,
            m + 1,
            remaining_days + 1,
            hours,
            minutes,
            seconds
        )
    }
}

impl Log for Logger {
    fn enabled(&self, _metadata: &Metadata) -> bool {
        true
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
        if let Some(ref mut f) = *guard {
            let _ = f.flush();
        }
    }
}

/// Initialize the global logger. Call once at startup.
pub fn init_log() {
    // Open the log file and store it in the static LOGGER
    let path = Logger::log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    rotate_if_oversized(&path);
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) {
        let mut guard = LOGGER.file.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(BufWriter::new(file));
    }
    let _ = set_logger(&LOGGER);
    #[cfg(debug_assertions)]
    set_max_level(LevelFilter::Debug);
    #[cfg(not(debug_assertions))]
    set_max_level(LevelFilter::Info);
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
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
}
