#![forbid(unsafe_code)]
//! Bounded in-memory activity log ring buffer.
//!
//! Never writes to disk by default and never grows unboundedly; oldest entries are
//! evicted FIFO once capacity is reached.

use std::collections::VecDeque;
use std::fmt;

/// Default maximum number of retained log entries.
pub const DEFAULT_MAX_LOG_ENTRIES: usize = 200;

/// Severity level for an activity log entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub const fn tag(self) -> &'static str {
        match self {
            LogLevel::Info => "INFO",
            LogLevel::Warn => "WARN",
            LogLevel::Error => "ERROR",
        }
    }
}

impl fmt::Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.tag())
    }
}

/// A single in-memory activity log entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub level: LogLevel,
    pub message: String,
}

impl fmt::Display for LogEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.level, self.message)
    }
}

/// Fixed-capacity FIFO ring buffer of [`LogEntry`] values.
#[derive(Debug, Clone)]
pub struct ActivityLog {
    entries: VecDeque<LogEntry>,
    max_entries: usize,
}

impl Default for ActivityLog {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_LOG_ENTRIES)
    }
}

impl ActivityLog {
    /// Creates a bounded log retaining at most `max_entries` entries (minimum 1).
    pub fn new(max_entries: usize) -> Self {
        let cap = max_entries.max(1);
        Self {
            entries: VecDeque::with_capacity(cap),
            max_entries: cap,
        }
    }

    pub fn push(&mut self, level: LogLevel, message: impl Into<String>) {
        if self.entries.len() >= self.max_entries {
            self.entries.pop_front();
        }
        self.entries.push_back(LogEntry {
            level,
            message: message.into(),
        });
    }

    pub fn info(&mut self, message: impl Into<String>) {
        self.push(LogLevel::Info, message);
    }

    pub fn warn(&mut self, message: impl Into<String>) {
        self.push(LogLevel::Warn, message);
    }

    pub fn error(&mut self, message: impl Into<String>) {
        self.push(LogLevel::Error, message);
    }

    pub fn entries(&self) -> Vec<LogEntry> {
        self.entries.iter().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn max_entries(&self) -> usize {
        self.max_entries
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Formats all retained entries as CRLF-separated lines for Win32 `EDIT` display.
    pub fn format_lines(&self) -> String {
        let mut out = String::new();
        for (i, entry) in self.entries.iter().enumerate() {
            if i > 0 {
                out.push_str("\r\n");
            }
            out.push('[');
            out.push_str(entry.level.tag());
            out.push_str("] ");
            out.push_str(&entry.message);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_capacity_and_evicts_fifo() {
        let mut log = ActivityLog::new(3);
        log.info("one");
        log.warn("two");
        log.error("three");
        assert_eq!(log.len(), 3);

        log.info("four");
        assert_eq!(log.len(), 3);
        let msgs: Vec<String> = log.entries().into_iter().map(|e| e.message).collect();
        assert_eq!(msgs, vec!["two", "three", "four"]);
    }

    #[test]
    fn format_lines_and_clear() {
        let mut log = ActivityLog::new(5);
        log.info("ready");
        log.error("conflict");
        assert_eq!(log.format_lines(), "[INFO] ready\r\n[ERROR] conflict");

        log.clear();
        assert!(log.is_empty());
        assert_eq!(log.format_lines(), "");
    }

    #[test]
    fn zero_capacity_clamps_to_one() {
        let mut log = ActivityLog::new(0);
        assert_eq!(log.max_entries(), 1);
        log.info("a");
        log.info("b");
        assert_eq!(log.len(), 1);
        assert_eq!(log.entries()[0].message, "b");
    }
}
