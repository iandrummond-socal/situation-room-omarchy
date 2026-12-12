//! The pane's feed (CONTRACT.md section 1.6): the vendor's raw VT bytes in `<dir>/feed.<n>.vt`, with `feed.json`
//! naming the current segment and the pane's size. `room/feed.py` reads both, unchanged; the names and constants are
//! upstream `shim.Feed`'s.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

/// A segment rolls at this size (upstream `FEED_MAX`).
pub const FEED_MAX: u64 = 4 * 1024 * 1024;
/// Segments kept on disk: the current one and the one before it (upstream `FEED_KEEP`).
pub const FEED_KEEP: u64 = 2;
/// The index file (upstream `FEED_INDEX`).
pub const FEED_INDEX: &str = "feed.json";

/// The one place a segment's name is made (upstream `shim.feed_path`).
pub fn feed_path(dir: &Path, segment: u64) -> PathBuf {
    dir.join(format!("feed.{segment}.vt"))
}

/// Write `value` as JSON to `path` atomically: `<path>.tmp` (mode 0600), then rename (upstream `_write_json`).
pub fn write_json_atomic(path: &Path, value: &Value) -> io::Result<()> {
    let mut tmp_name = path.as_os_str().to_owned();
    tmp_name.push(".tmp");
    let tmp = PathBuf::from(tmp_name);
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(serde_json::to_string_pretty(value)?.as_bytes())?;
        f.sync_data()?;
    }
    fs::rename(&tmp, path)
}

pub struct Feed {
    dir: PathBuf,
    segment: u64,
    size: u64,
    max: u64,
    fh: File,
    cols: u16,
    rows: u16,
}

impl Feed {
    /// Open segment 0 (appending, as upstream's `"ab"`) and write the index.
    pub fn open(dir: &Path, cols: u16, rows: u16, max: u64) -> io::Result<Feed> {
        let fh = open_segment(dir, 0)?;
        let mut feed = Feed {
            dir: dir.to_path_buf(),
            segment: 0,
            size: 0,
            max,
            fh,
            cols,
            rows,
        };
        feed.index(cols, rows)?;
        feed.prune();
        Ok(feed)
    }

    #[cfg(test)]
    pub fn segment(&self) -> u64 {
        self.segment
    }

    #[cfg(test)]
    pub fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    /// Record the pane's size and rewrite `feed.json`.
    pub fn index(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        self.cols = cols;
        self.rows = rows;
        write_json_atomic(
            &self.dir.join(FEED_INDEX),
            &json!({ "segment": self.segment, "cols": cols, "rows": rows }),
        )
    }

    /// Append `data`. -> true when this write rolled to a new segment: the caller then makes the vendor repaint.
    pub fn write(&mut self, data: &[u8]) -> io::Result<bool> {
        self.fh.write_all(data)?;
        self.size += data.len() as u64;
        if self.size >= self.max {
            self.roll()?;
            return Ok(true);
        }
        Ok(false)
    }

    fn roll(&mut self) -> io::Result<()> {
        self.segment += 1;
        self.size = 0;
        self.fh = open_segment(&self.dir, self.segment)?;
        self.index(self.cols, self.rows)?;
        self.prune();
        Ok(())
    }

    /// Delete every segment numbered `<= segment - FEED_KEEP` (upstream: all of them, not only the one just aged out).
    fn prune(&self) {
        let Some(limit) = self.segment.checked_sub(FEED_KEEP) else {
            return;
        };
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(n) = name
                .to_str()
                .and_then(|n| n.strip_prefix("feed."))
                .and_then(|n| n.strip_suffix(".vt"))
                .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|n| n.parse::<u64>().ok())
            else {
                continue;
            };
            if n <= limit {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn open_segment(dir: &Path, segment: u64) -> io::Result<File> {
    OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(feed_path(dir, segment))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn index(dir: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(dir.join(FEED_INDEX)).unwrap()).unwrap()
    }

    #[test]
    fn pane_feed_writes_segment_and_index() {
        let t = tempfile::tempdir().unwrap();
        let mut f = Feed::open(t.path(), 120, 40, FEED_MAX).unwrap();
        assert_eq!(
            index(t.path()),
            json!({"segment": 0, "cols": 120, "rows": 40})
        );
        assert!(!f.write(b"\x1b[2Jhello").unwrap());
        assert_eq!(fs::read(feed_path(t.path(), 0)).unwrap(), b"\x1b[2Jhello");
        let mode = fs::metadata(feed_path(t.path(), 0))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        f.index(100, 30).unwrap();
        assert_eq!(
            index(t.path()),
            json!({"segment": 0, "cols": 100, "rows": 30})
        );
        assert!(!t.path().join("feed.json.tmp").exists());
    }

    #[test]
    fn pane_feed_rolls_and_keeps_two_segments() {
        let t = tempfile::tempdir().unwrap();
        let mut f = Feed::open(t.path(), 80, 24, 10).unwrap();
        assert!(!f.write(b"12345").unwrap());
        assert!(f.write(b"67890").unwrap()); // reaches max: rolls to 1
        assert_eq!(f.segment(), 1);
        assert_eq!(index(t.path())["segment"], json!(1));
        assert!(f.write(b"abcdefghij").unwrap()); // rolls to 2; 0 is pruned
        assert_eq!(f.segment(), 2);
        assert!(!feed_path(t.path(), 0).exists());
        assert_eq!(fs::read(feed_path(t.path(), 1)).unwrap(), b"abcdefghij");
        assert!(feed_path(t.path(), 2).exists());
        assert_eq!(f.size(), (80, 24));
    }

    #[test]
    fn pane_feed_prunes_every_old_segment_and_ignores_strangers() {
        let t = tempfile::tempdir().unwrap();
        for name in [
            "feed.0.vt",
            "feed.1.vt",
            "feed.x.vt",
            "feed..vt",
            "other.0.vt",
        ] {
            fs::write(t.path().join(name), b"old").unwrap();
        }
        let mut f = Feed::open(t.path(), 80, 24, 3).unwrap();
        // segment 0 is appended to, as upstream's "ab"
        f.write(b"abc").unwrap(); // rolls to 1: nothing <= -1
        f.write(b"abc").unwrap(); // rolls to 2: 0 goes
        f.write(b"abc").unwrap(); // rolls to 3: 1 goes
        assert!(!t.path().join("feed.0.vt").exists());
        assert!(!t.path().join("feed.1.vt").exists());
        for kept in [
            "feed.2.vt",
            "feed.3.vt",
            "feed.x.vt",
            "feed..vt",
            "other.0.vt",
        ] {
            assert!(t.path().join(kept).exists(), "{kept} kept");
        }
    }
}
