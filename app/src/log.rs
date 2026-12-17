//! A small log for problem reports, in the settings folder. Lines go through a short queue to a
//! writer thread so the audio thread never waits on the disk, and when the queue is full the line
//! is dropped. Past MAX_BYTES the file becomes the old one, so at most two files are kept.
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_BYTES: u64 = 1024 * 1024;
const QUEUE: usize = 256;
const SECONDS_PER_DAY: u64 = 86_400;

static SENDER: OnceLock<SyncSender<String>> = OnceLock::new();

fn dir() -> PathBuf {
    crate::state::dir().join("logs")
}

fn current_path() -> PathBuf {
    dir().join("audiofx.log")
}

fn old_path() -> PathBuf {
    dir().join("audiofx.old.log")
}

pub fn start() {
    let (sender, receiver) = sync_channel(QUEUE);
    if SENDER.set(sender).is_ok() {
        std::thread::spawn(move || write_lines(receiver));
    }
}

/// Adds a line. Never waits, so it is fine on the audio thread, but don't call it per block.
pub fn line(text: impl Into<String>) {
    if let Some(sender) = SENDER.get() {
        // a full queue drops the line rather than holding up the caller
        let _ = sender.try_send(format!("{} {}", timestamp(), text.into()));
    }
}

fn open() -> Option<File> {
    std::fs::create_dir_all(dir()).ok()?;
    OpenOptions::new().create(true).append(true).open(current_path()).ok()
}

fn write_lines(receiver: Receiver<String>) {
    let mut file = open();
    for text in receiver {
        let full = file.as_ref().and_then(|f| f.metadata().ok()).is_some_and(|m| m.len() > MAX_BYTES);
        if full {
            file = None;
            let _ = std::fs::rename(current_path(), old_path());
        }
        if file.is_none() {
            file = open();
        }
        if let Some(f) = file.as_mut() {
            let _ = writeln!(f, "{text}");
        }
    }
}

/// The last `count` lines, the old file included when the current one is short.
pub fn tail(count: usize) -> String {
    let mut lines: Vec<String> = Vec::new();
    for path in [old_path(), current_path()] {
        if let Ok(text) = std::fs::read_to_string(path) {
            lines.extend(text.lines().map(str::to_string));
        }
    }
    let start = lines.len().saturating_sub(count);
    lines[start..].join("\n")
}

/// "2026-12-17 00:48:38" in UTC.
fn timestamp() -> String {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (year, month, day) = civil_date(seconds / SECONDS_PER_DAY);
    let time = seconds % SECONDS_PER_DAY;
    format!("{year}-{month:02}-{day:02} {:02}:{:02}:{:02}", time / 3600, time / 60 % 60, time % 60)
}

/// Year, month and day for a count of days since 1970-01-01 (Howard Hinnant's days_from_civil, backwards).
fn civil_date(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates_come_out_right() {
        assert_eq!(super::civil_date(0), (1970, 1, 1));
        assert_eq!(super::civil_date(20_804), (2026, 12, 17));
        assert_eq!(super::civil_date(11_016), (2000, 2, 29));
    }
}
