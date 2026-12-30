//! The latest rate-limit usage, shared between the statusline render and
//! `claude-statusline state`.
//!
//! Claude Code hands rate-limit usage to the statusline on stdin only, so
//! every render records what it saw in a small JSON file and `state` reads it
//! back. The numbers are account-wide, but an idle session keeps rendering the
//! ones it last received, so a render is merged into the file rather than
//! replacing it: see [`Snapshot::merge`].

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::input::{RateLimits, Window};
use crate::pace;

const DIR_NAME: &str = "claude-statusline";
const FILE_NAME: &str = "usage.json";
const TMP_NAME: &str = "usage.json.tmp";
const LOCK_NAME: &str = "usage.lock";

/// How long a render waits for another one to finish recording. Recording
/// takes about a millisecond, and a skipped one is retried by the next render.
const LOCK_TIMEOUT: Duration = Duration::from_millis(50);
const LOCK_POLL: Duration = Duration::from_millis(2);

/// Reset times this close belong to the same window. Successive windows are
/// hours apart, so this only absorbs jitter in the reported time.
const RESET_JITTER_SECS: i64 = 300;

/// One window's usage and when that value was first recorded.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Recorded {
    #[serde(flatten)]
    pub window: Window,
    pub captured_at: i64,
}

/// The newest usage known for each window; `None` when never reported.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub five_hour: Option<Recorded>,
    pub seven_day: Option<Recorded>,
}

impl Snapshot {
    /// This snapshot updated with what one render saw. Per window, a later
    /// reset time wins, since that window started later. Within one window
    /// usage only grows, so the higher percentage wins. Anything else,
    /// including a window the render lacks, leaves the stored value and its
    /// `captured_at` alone.
    #[must_use]
    pub fn merge(self, limits: &RateLimits, now: i64) -> Self {
        Self {
            five_hour: merge_window(self.five_hour, limits.five_hour, now),
            seven_day: merge_window(self.seven_day, limits.seven_day, now),
        }
    }
}

fn merge_window(stored: Option<Recorded>, seen: Option<Window>, now: i64) -> Option<Recorded> {
    let Some(window) = seen else {
        return stored;
    };
    if stored.is_some_and(|stored| !supersedes(window, stored.window)) {
        return stored;
    }
    Some(Recorded {
        window,
        captured_at: now,
    })
}

fn supersedes(seen: Window, stored: Window) -> bool {
    let later_by = seen.resets_at.saturating_sub(stored.resets_at);
    if later_by.saturating_abs() <= RESET_JITTER_SECS {
        seen.used_percentage > stored.used_percentage
    } else {
        later_by > 0
    }
}

/// Where renders leave data for `state`: `$XDG_STATE_HOME/claude-statusline`,
/// else `~/.local/state/claude-statusline`. `None` when neither variable names
/// an absolute directory.
#[must_use]
pub fn state_dir() -> Option<PathBuf> {
    let state_home = |var: &str| {
        let dir = PathBuf::from(std::env::var_os(var)?);
        dir.is_absolute().then_some(dir)
    };
    let base = state_home("XDG_STATE_HOME")
        .or_else(|| state_home("HOME").map(|home| home.join(".local").join("state")))?;
    Some(base.join(DIR_NAME))
}

/// The snapshot file in [`state_dir`].
#[must_use]
pub fn snapshot_path() -> Option<PathBuf> {
    Some(state_dir()?.join(FILE_NAME))
}

/// Merge the windows one render saw into the snapshot at `path`. A lock file
/// beside it serializes the read, merge and write across processes, and the
/// write is a rename, so `state` can read without the lock. A snapshot that
/// cannot be read is replaced.
///
/// # Errors
///
/// Returns an error if the directory or files cannot be written, or if another
/// process holds the lock for longer than [`LOCK_TIMEOUT`].
pub fn record(path: &Path, limits: &RateLimits, now: i64) -> io::Result<()> {
    if limits.five_hour.is_none() && limits.seven_day.is_none() {
        return Ok(());
    }
    let Some(dir) = path.parent() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} has no parent directory", path.display()),
        ));
    };
    fs::create_dir_all(dir)?;
    // Held until the end of the function; the OS releases it if we are killed.
    let _lock = lock(&dir.join(LOCK_NAME))?;
    let stored = match load(path) {
        Loaded::Found(snapshot) => snapshot,
        Loaded::Missing | Loaded::Unreadable(_) => Snapshot::default(),
    };
    let merged = stored.merge(limits, now);
    if merged == stored {
        return Ok(());
    }
    // One fixed name, safe under the lock, so a killed render leaves at most
    // one temp file and the next write reuses it.
    let tmp = dir.join(TMP_NAME);
    let bytes = serde_json::to_vec(&merged).map_err(io::Error::other)?;
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

fn lock(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    let deadline = Instant::now() + LOCK_TIMEOUT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => thread::sleep(LOCK_POLL),
            Err(e) => return Err(e.into()),
        }
    }
}

/// What reading the snapshot file found.
#[derive(Debug, Clone, PartialEq)]
pub enum Loaded {
    Found(Snapshot),
    Missing,
    Unreadable(String),
}

/// Read the snapshot at `path`.
#[must_use]
pub fn load(path: &Path) -> Loaded {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Loaded::Missing,
        Err(e) => return Loaded::Unreadable(format!("cannot read {}: {e}", path.display())),
    };
    match serde_json::from_slice(&bytes) {
        Ok(snapshot) => Loaded::Found(snapshot),
        Err(e) => Loaded::Unreadable(format!("cannot parse {}: {e}", path.display())),
    }
}

/// Whether the report carries usage numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Unavailable,
}

/// The `usage` object in the `state` JSON. Every key is always present;
/// `null` means "not known", so `jq` consumers never meet a missing key.
#[derive(Debug, Serialize)]
pub struct UsageReport {
    pub status: Status,
    /// Why `status` is `unavailable`.
    pub reason: Option<String>,
    /// The later of the windows' `captured_at`.
    pub captured_at: Option<i64>,
    /// Seconds since `captured_at`, never negative.
    pub age_seconds: Option<i64>,
    pub five_hour: Option<WindowReport>,
    pub seven_day: Option<WindowReport>,
    /// `null` when the weekly window is unknown or over.
    pub weekly_pace: Option<PaceReport>,
}

/// Weekly usage against an even spend over the seven days, as the statusline's
/// pendulum shows it.
#[derive(Debug, PartialEq, Serialize)]
pub struct PaceReport {
    /// What an even spend would have used by now, 0 to 100.
    pub expected_percent: f64,
    /// Used minus expected, in percentage points: positive is over pace.
    pub delta_percent: f64,
}

impl PaceReport {
    fn new(week: Window, now: i64) -> Option<Self> {
        if week.resets_at <= now {
            return None;
        }
        let pace = pace::compute(week.used_percentage, week.resets_at, now)?;
        let tenths = |v: f64| (v * 10.0).round() / 10.0;
        Some(Self {
            expected_percent: tenths(pace.elapsed * 100.0),
            delta_percent: tenths(pace.delta_pct),
        })
    }
}

/// One rate-limit window in [`UsageReport`].
#[derive(Debug, PartialEq, Serialize)]
pub struct WindowReport {
    pub used_percent: f64,
    pub resets_at: i64,
    /// Seconds until the reset, 0 once it has passed.
    pub resets_in_seconds: i64,
    /// The reset has passed since the snapshot, so `used_percent` describes a
    /// window that is over.
    pub expired: bool,
    /// Epoch seconds when this value was first recorded. A later render that
    /// repeats it does not count: it may come from an idle session.
    pub captured_at: i64,
    /// Seconds since `captured_at`, never negative.
    pub age_seconds: i64,
}

impl WindowReport {
    fn new(recorded: Recorded, now: i64) -> Self {
        let Recorded {
            window,
            captured_at,
        } = recorded;
        Self {
            used_percent: window.used_percentage,
            resets_at: window.resets_at,
            resets_in_seconds: window.resets_at.saturating_sub(now).max(0),
            expired: window.resets_at <= now,
            captured_at,
            age_seconds: age(captured_at, now),
        }
    }
}

pub(crate) fn age(captured_at: i64, now: i64) -> i64 {
    now.saturating_sub(captured_at).max(0)
}

const NOT_REPORTED: &str = "Claude Code has not reported rate limits yet: it needs a claude.ai \
subscription login, v2.1.80 or later, and one API response, and claude-statusline must be the \
statusLine command";

/// Why nothing can be read when [`state_dir`] is `None`.
pub const NO_STATE_DIR: &str = "neither XDG_STATE_HOME nor HOME names an absolute directory";

impl UsageReport {
    fn unavailable(reason: String) -> Self {
        Self {
            status: Status::Unavailable,
            reason: Some(reason),
            captured_at: None,
            age_seconds: None,
            five_hour: None,
            seven_day: None,
            weekly_pace: None,
        }
    }

    #[must_use]
    pub fn new(loaded: &Loaded, now: i64) -> Self {
        match loaded {
            Loaded::Missing => Self::unavailable(NOT_REPORTED.to_string()),
            Loaded::Unreadable(reason) => Self::unavailable(reason.clone()),
            Loaded::Found(snapshot) => {
                let captured_at = [snapshot.five_hour, snapshot.seven_day]
                    .into_iter()
                    .flatten()
                    .map(|recorded| recorded.captured_at)
                    .max();
                Self {
                    status: Status::Ok,
                    reason: None,
                    captured_at,
                    age_seconds: captured_at.map(|at| age(at, now)),
                    five_hour: snapshot.five_hour.map(|w| WindowReport::new(w, now)),
                    seven_day: snapshot.seven_day.map(|w| WindowReport::new(w, now)),
                    weekly_pace: snapshot
                        .seven_day
                        .and_then(|w| PaceReport::new(w.window, now)),
                }
            }
        }
    }

    /// The report for the snapshot file at `path`, or `unavailable` when no
    /// location can be determined.
    #[must_use]
    pub fn read(path: Option<&Path>, now: i64) -> Self {
        match path {
            Some(path) => Self::new(&load(path), now),
            None => Self::unavailable(NO_STATE_DIR.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(pct: f64, resets_at: i64) -> Window {
        Window {
            used_percentage: pct,
            resets_at,
        }
    }

    fn recorded(pct: f64, resets_at: i64, captured_at: i64) -> Recorded {
        Recorded {
            window: window(pct, resets_at),
            captured_at,
        }
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            five_hour: Some(recorded(27.0, 1_900, 1_000)),
            seven_day: None,
        }
    }

    fn five_hour(pct: f64, resets_at: i64) -> RateLimits {
        RateLimits {
            five_hour: Some(window(pct, resets_at)),
            seven_day: None,
        }
    }

    fn limits(json: &str) -> RateLimits {
        serde_json::from_str(json).unwrap_or_default()
    }

    /// The five-hour window after merging a render at 2000 into 50% used,
    /// resetting at 18000, recorded at 1000.
    fn merged(pct: f64, resets_at: i64) -> Option<Recorded> {
        let stored = Snapshot {
            five_hour: Some(recorded(50.0, 18_000, 1_000)),
            seven_day: None,
        };
        stored.merge(&five_hour(pct, resets_at), 2_000).five_hour
    }

    #[test]
    fn higher_usage_in_the_same_window_wins() {
        assert_eq!(merged(51.0, 18_000), Some(recorded(51.0, 18_000, 2_000)));
    }

    #[test]
    fn lower_or_repeated_usage_keeps_the_value_and_its_capture_time() {
        let kept = Some(recorded(50.0, 18_000, 1_000));
        assert_eq!(merged(49.0, 18_000), kept);
        assert_eq!(merged(50.0, 18_000), kept);
    }

    #[test]
    fn a_new_window_wins_even_with_lower_usage() {
        assert_eq!(merged(0.0, 36_000), Some(recorded(0.0, 36_000, 2_000)));
    }

    #[test]
    fn an_earlier_window_never_wins() {
        assert_eq!(merged(99.0, 0), Some(recorded(50.0, 18_000, 1_000)));
    }

    #[test]
    fn reset_time_jitter_does_not_look_like_a_new_window() {
        let kept = Some(recorded(50.0, 18_000, 1_000));
        assert_eq!(merged(20.0, 18_000 + RESET_JITTER_SECS), kept);
        assert_eq!(
            merged(60.0, 18_000 - RESET_JITTER_SECS),
            Some(recorded(60.0, 18_000 - RESET_JITTER_SECS, 2_000))
        );
        let past_jitter = 18_001 + RESET_JITTER_SECS;
        assert_eq!(
            merged(20.0, past_jitter),
            Some(recorded(20.0, past_jitter, 2_000))
        );
    }

    #[test]
    fn a_missing_or_malformed_window_keeps_the_stored_one() {
        let l = limits(
            r#"{"five_hour":{"used_percentage":"x"},"seven_day":{"used_percentage":4,"resets_at":9}}"#,
        );
        let got = snapshot().merge(&l, 2_000);
        assert_eq!(got.five_hour, snapshot().five_hour);
        assert_eq!(got.seven_day, Some(recorded(4.0, 9, 2_000)));
        assert_eq!(snapshot().merge(&limits("{}"), 2_000), snapshot());
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "temp dir and file I/O in a test")]
    fn record_then_load_round_trips() {
        let path = tempdir("round-trip").join("nested").join(FILE_NAME);
        record(&path, &five_hour(27.0, 1_900), 1_000).unwrap();
        assert_eq!(load(&path), Loaded::Found(snapshot()));
        assert!(!path.with_file_name(TMP_NAME).exists());
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "temp dir and file I/O in a test")]
    fn record_without_windows_writes_nothing() {
        let path = tempdir("no-windows").join(FILE_NAME);
        record(&path, &limits("{}"), 1_000).unwrap();
        assert_eq!(load(&path), Loaded::Missing);
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "temp dir and file I/O in a test")]
    fn record_replaces_a_corrupt_snapshot() {
        let path = tempdir("corrupt").join(FILE_NAME);
        fs::write(&path, "{oops").unwrap();
        record(&path, &five_hour(27.0, 1_900), 1_000).unwrap();
        assert_eq!(load(&path), Loaded::Found(snapshot()));
    }

    /// Each writer opens the lock file itself, so threads contend for it just
    /// as separate processes do.
    #[test]
    fn concurrent_records_lose_no_window() {
        let path = tempdir("concurrent").join(FILE_NAME);
        thread::scope(|scope| {
            for writer in 0..8_u32 {
                let path = &path;
                scope.spawn(move || {
                    for step in 0..25 {
                        let seen = Some(window(f64::from(step * 8 + writer) / 2.0, 1_900));
                        let limits = if writer % 2 == 0 {
                            RateLimits {
                                five_hour: seen,
                                seven_day: None,
                            }
                        } else {
                            RateLimits {
                                five_hour: None,
                                seven_day: seen,
                            }
                        };
                        while let Err(e) = record(path, &limits, 1_000) {
                            assert_eq!(e.kind(), io::ErrorKind::WouldBlock, "{e}");
                        }
                    }
                });
            }
        });
        let expected = Snapshot {
            five_hour: Some(recorded(99.0, 1_900, 1_000)),
            seven_day: Some(recorded(99.5, 1_900, 1_000)),
        };
        assert_eq!(load(&path), Loaded::Found(expected));
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "temp dir and file I/O in a test")]
    fn a_held_lock_times_out_and_leaves_the_snapshot() {
        let path = tempdir("held-lock").join(FILE_NAME);
        record(&path, &five_hour(27.0, 1_900), 1_000).unwrap();
        let held = lock(&path.with_file_name(LOCK_NAME)).unwrap();
        let blocked = record(&path, &five_hour(90.0, 1_900), 2_000);
        assert_eq!(blocked.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        drop(held);
        assert_eq!(load(&path), Loaded::Found(snapshot()));
    }

    #[test]
    fn load_reports_missing_and_corrupt_files() {
        let dir = tempdir("load-errors");
        assert_eq!(load(&dir.join(FILE_NAME)), Loaded::Missing);
        let bad = dir.join("bad.json");
        assert!(fs::write(&bad, "{not json").is_ok());
        assert!(matches!(load(&bad), Loaded::Unreadable(_)));
    }

    #[test]
    fn record_failure_is_an_error_not_a_panic() {
        let dir = tempdir("record-fails");
        let blocker = dir.join("blocker");
        assert!(fs::write(&blocker, "x").is_ok());
        assert!(record(&blocker.join(FILE_NAME), &five_hour(27.0, 1_900), 1_000).is_err());
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "the fixture has a five-hour window")]
    fn fresh_snapshot_reports_age_and_countdown() {
        let report = UsageReport::new(&Loaded::Found(snapshot()), 1_100);
        assert_eq!(report.status, Status::Ok);
        assert_eq!(report.age_seconds, Some(100));
        assert_eq!(report.captured_at, Some(1_000));
        let five = report.five_hour.unwrap();
        assert_eq!(five.resets_in_seconds, 800);
        assert_eq!(five.age_seconds, 100);
        assert!(!five.expired);
        assert!(report.seven_day.is_none());
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "the fixture has a five-hour window")]
    fn passed_reset_marks_the_window_expired() {
        let report = UsageReport::new(&Loaded::Found(snapshot()), 5_000);
        let five = report.five_hour.unwrap();
        assert!(five.expired);
        assert_eq!(five.resets_in_seconds, 0);
        assert_eq!(report.age_seconds, Some(4_000));
    }

    #[test]
    #[expect(clippy::unwrap_used, reason = "the snapshot has both windows")]
    fn each_window_has_its_own_age_and_the_top_level_is_the_newest() {
        let both = Snapshot {
            seven_day: Some(recorded(4.0, 9_000, 1_060)),
            ..snapshot()
        };
        let report = UsageReport::new(&Loaded::Found(both), 1_100);
        assert_eq!(report.five_hour.unwrap().age_seconds, 100);
        assert_eq!(report.seven_day.unwrap().age_seconds, 40);
        assert_eq!(report.captured_at, Some(1_060));
        assert_eq!(report.age_seconds, Some(40));
    }

    #[test]
    fn weekly_pace_compares_usage_with_an_even_spend() {
        const DAY: i64 = 86_400;
        let week = window(34.0, 7 * DAY);
        let pace = |now| PaceReport::new(week, now);
        assert_eq!(
            pace(7 * DAY / 2),
            Some(PaceReport {
                expected_percent: 50.0,
                delta_percent: -16.0,
            })
        );
        assert_eq!(pace(7 * DAY), None);
        assert_eq!(pace(8 * DAY), None);
    }

    #[test]
    fn clock_skew_never_gives_negative_age() {
        let report = UsageReport::new(&Loaded::Found(snapshot()), 500);
        assert_eq!(report.age_seconds, Some(0));
    }

    #[test]
    fn missing_and_unreadable_are_unavailable_with_a_reason() {
        let missing = UsageReport::new(&Loaded::Missing, 1);
        assert_eq!(missing.status, Status::Unavailable);
        assert!(missing.reason.is_some_and(|r| r.contains("v2.1.80")));
        let bad = UsageReport::new(&Loaded::Unreadable("boom".into()), 1);
        assert_eq!(bad.reason.as_deref(), Some("boom"));
        assert!(UsageReport::read(None, 1).reason.is_some());
    }

    #[test]
    fn report_json_contract_ok() {
        insta::assert_json_snapshot!(UsageReport::new(&Loaded::Found(snapshot()), 1_100));
    }

    #[test]
    fn report_json_contract_unavailable() {
        insta::assert_json_snapshot!(UsageReport::new(&Loaded::Missing, 1_100));
    }

    #[expect(clippy::unwrap_used, reason = "temp dir creation in a test")]
    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "claude-statusline-test-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}
