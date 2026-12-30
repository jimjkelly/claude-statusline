//! Context and cost of one agent session, shared between the statusline render
//! and `claude-statusline state`.
//!
//! Unlike rate limits, these belong to a session, so each session gets its own
//! file and the latest render simply replaces it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::input::Input;
use crate::usage::{age, Status};

const DIR_NAME: &str = "sessions";
/// Files untouched for this long belong to sessions that are over.
const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const MAX_ID_LEN: usize = 128;

/// Variables that name the session in the commands an agent runs, and the
/// agent that sets each. Cursor's is undocumented.
const CLAUDE_VAR: &str = "CLAUDE_CODE_SESSION_ID";
const CURSOR_VAR: &str = "CURSOR_CONVERSATION_ID";

/// A session ID that is safe to use as a file name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionId(String);

impl SessionId {
    /// `None` unless `raw` is a short run of ASCII letters, digits, `-` and
    /// `_`, so an ID can never name a path outside the sessions directory.
    #[must_use]
    pub fn new(raw: &str) -> Option<Self> {
        let safe = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
        let ok = !raw.is_empty() && raw.len() <= MAX_ID_LEN && raw.bytes().all(safe);
        ok.then(|| Self(raw.to_string()))
    }

    /// The session to report: `explicit` if given, else the one named by the
    /// environment that `var` reads.
    ///
    /// # Errors
    ///
    /// Returns the reason no session can be chosen. When both agents'
    /// variables are set, one agent was started by the other and nothing says
    /// which is the caller, so guessing could report the wrong session.
    pub fn resolve(
        explicit: Option<&str>,
        var: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let from_env = |name: &str| var(name).filter(|v| !v.is_empty());
        let raw = match (explicit, from_env(CLAUDE_VAR), from_env(CURSOR_VAR)) {
            (Some(id), _, _) => id.to_string(),
            (None, Some(id), None) | (None, None, Some(id)) => id,
            (None, Some(_), Some(_)) => {
                return Err(format!(
                    "both {CLAUDE_VAR} and {CURSOR_VAR} are set; pass --session"
                ))
            }
            (None, None, None) => {
                return Err(format!(
                    "neither {CLAUDE_VAR} nor {CURSOR_VAR} is set; pass --session"
                ))
            }
        };
        Self::new(&raw).ok_or_else(|| "the session ID is not a valid file name".to_string())
    }

    fn path(&self, state_dir: &Path) -> PathBuf {
        state_dir.join(DIR_NAME).join(format!("{}.json", self.0))
    }
}

/// The main conversation's context window. A `None` is not known, as before
/// the first response and just after a compaction.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Context {
    pub used_percent: Option<f64>,
    pub used_tokens: Option<u64>,
    pub window_tokens: Option<u64>,
}

/// What a render knows about its session.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Values {
    pub context: Context,
    pub cost_usd: Option<f64>,
}

impl Values {
    #[must_use]
    pub fn new(input: &Input) -> Self {
        let window = &input.context_window;
        // A live conversation never holds zero tokens: zero means there is no
        // response to count yet, so the percentage is not a reading either.
        let counted = window.total_input_tokens != Some(0);
        Self {
            context: Context {
                used_percent: window.used_percentage.filter(|_| counted),
                used_tokens: window.total_input_tokens.filter(|_| counted),
                window_tokens: window.context_window_size,
            },
            cost_usd: input.cost.total_cost_usd,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Recorded {
    #[serde(flatten)]
    values: Values,
    captured_at: i64,
}

/// Save what one render saw of its session. Unchanged values keep their
/// `captured_at`, since a timer re-renders an idle session with old numbers.
/// Does nothing without a usable session ID.
///
/// # Errors
///
/// Returns an error if the directory or file cannot be written.
pub fn record(state_dir: &Path, input: &Input, now: i64) -> io::Result<()> {
    let Some(id) = SessionId::new(&input.session_id) else {
        return Ok(());
    };
    let path = id.path(state_dir);
    let values = Values::new(input);
    let stored = load(&path);
    if matches!(&stored, Ok(Some(stored)) if stored.values == values) {
        return Ok(());
    }
    let dir = state_dir.join(DIR_NAME);
    fs::create_dir_all(&dir)?;
    if matches!(stored, Ok(None)) {
        prune(&dir, SystemTime::now());
    }
    let recorded = Recorded {
        values,
        captured_at: now,
    };
    let bytes = serde_json::to_vec(&recorded).map_err(io::Error::other)?;
    // Renders of one session can overlap, so each writes its own temp file.
    // One left by a killed render is pruned like any other old file.
    let tmp = dir.join(format!("{}.{}.tmp", id.0, std::process::id()));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, &path)
}

/// Delete files older than [`KEEP`]. Best effort: a file that cannot be
/// inspected or removed is left for the next time.
fn prune(dir: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let modified = entry.metadata().and_then(|m| m.modified());
        let old = modified.is_ok_and(|at| now.duration_since(at).is_ok_and(|age| age > KEEP));
        if old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// `Ok(None)` when no render has recorded this session.
fn load(path: &Path) -> Result<Option<Recorded>, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| format!("cannot parse {}: {e}", path.display()))
}

const NOT_RECORDED: &str = "no statusline render has recorded this session: claude-statusline \
must be the statusLine command of Claude Code or the Cursor CLI (the Cursor editor has none)";

/// The `session` object in the `state` JSON. Every key is always present;
/// `null` means "not known".
#[derive(Debug, Serialize)]
pub struct SessionReport {
    pub status: Status,
    /// Why `status` is `unavailable`.
    pub reason: Option<String>,
    pub id: Option<String>,
    /// Epoch seconds when these values were first recorded.
    pub captured_at: Option<i64>,
    /// Seconds since `captured_at`, never negative.
    pub age_seconds: Option<i64>,
    pub context: Option<Context>,
    pub cost_usd: Option<f64>,
}

impl SessionReport {
    #[must_use]
    pub fn unavailable(id: Option<SessionId>, reason: String) -> Self {
        Self {
            status: Status::Unavailable,
            reason: Some(reason),
            id: id.map(|id| id.0),
            captured_at: None,
            age_seconds: None,
            context: None,
            cost_usd: None,
        }
    }

    #[must_use]
    pub fn read(state_dir: &Path, id: SessionId, now: i64) -> Self {
        match load(&id.path(state_dir)) {
            Ok(Some(recorded)) => Self {
                status: Status::Ok,
                reason: None,
                id: Some(id.0),
                captured_at: Some(recorded.captured_at),
                age_seconds: Some(age(recorded.captured_at, now)),
                context: Some(recorded.values.context),
                cost_usd: recorded.values.cost_usd,
            },
            Ok(None) => Self::unavailable(Some(id), NOT_RECORDED.to_string()),
            Err(reason) => Self::unavailable(Some(id), reason),
        }
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "fixtures and temp files in tests")]
mod tests {
    use super::*;

    fn input(json: &str) -> Input {
        Input::from_reader(json.as_bytes()).unwrap()
    }

    fn at(percent: f64) -> Input {
        input(&format!(
            r#"{{"session_id":"s1","cost":{{"total_cost_usd":1.5}},"context_window":
            {{"used_percentage":{percent},"total_input_tokens":1000,"context_window_size":200000}}}}"#
        ))
    }

    fn read(dir: &Path, id: &str, now: i64) -> SessionReport {
        SessionReport::read(dir, SessionId::new(id).unwrap(), now)
    }

    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "claude-statusline-session-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn resolve(explicit: Option<&str>, vars: &[(&str, &str)]) -> Result<String, String> {
        SessionId::resolve(explicit, |name| {
            let found = vars.iter().find(|(key, _)| *key == name)?;
            Some(found.1.to_string())
        })
        .map(|id| id.0)
    }

    #[test]
    fn ids_that_could_leave_the_directory_are_rejected() {
        for bad in ["", "..", "a/b", "a\\b", "a.b", "C:x", "é", &"x".repeat(129)] {
            assert_eq!(SessionId::new(bad), None, "{bad}");
        }
        assert!(SessionId::new("3672f593-4910-5b22_x").is_some());
    }

    #[test]
    fn explicit_id_wins_then_whichever_agent_is_set() {
        let claude = (CLAUDE_VAR, "c");
        let cursor = (CURSOR_VAR, "k");
        assert_eq!(resolve(Some("x"), &[claude, cursor]).unwrap(), "x");
        assert_eq!(resolve(None, &[claude]).unwrap(), "c");
        assert_eq!(resolve(None, &[cursor]).unwrap(), "k");
        assert_eq!(resolve(None, &[(CLAUDE_VAR, ""), cursor]).unwrap(), "k");
    }

    #[test]
    fn nested_agents_or_none_are_not_guessed() {
        let both = resolve(None, &[(CLAUDE_VAR, "c"), (CURSOR_VAR, "k")]);
        assert!(both.unwrap_err().contains("--session"));
        assert!(resolve(None, &[]).unwrap_err().contains("--session"));
        assert!(resolve(Some("../x"), &[]).is_err());
    }

    #[test]
    fn latest_render_wins_even_when_usage_drops() {
        let dir = tempdir("latest");
        record(&dir, &at(80.0), 1_000).unwrap();
        record(&dir, &at(12.5), 2_000).unwrap();
        let report = read(&dir, "s1", 2_010);
        assert_eq!(report.context.unwrap().used_percent, Some(12.5));
        assert_eq!(report.age_seconds, Some(10));
    }

    #[test]
    fn repeating_a_value_does_not_make_it_look_fresh() {
        let dir = tempdir("repeat");
        record(&dir, &at(80.0), 1_000).unwrap();
        record(&dir, &at(80.0), 2_000).unwrap();
        assert_eq!(read(&dir, "s1", 2_000).age_seconds, Some(1_000));
    }

    #[test]
    fn sessions_do_not_mix() {
        let dir = tempdir("separate");
        record(&dir, &at(80.0), 1_000).unwrap();
        let other = read(&dir, "s2", 1_000);
        assert_eq!(other.status, Status::Unavailable);
        assert!(other.context.is_none());
    }

    #[test]
    fn a_compaction_clears_the_old_reading() {
        let dir = tempdir("compact");
        record(&dir, &at(80.0), 1_000).unwrap();
        let after = input(
            r#"{"session_id":"s1","context_window":
            {"used_percentage":0,"total_input_tokens":0,"context_window_size":200000}}"#,
        );
        record(&dir, &after, 2_000).unwrap();
        let context = read(&dir, "s1", 2_000).context.unwrap();
        assert_eq!(context.used_percent, None);
        assert_eq!(context.used_tokens, None);
        assert_eq!(context.window_tokens, Some(200_000));
    }

    #[test]
    fn without_a_usable_id_nothing_is_written() {
        let dir = tempdir("no-id");
        record(&dir, &input("{}"), 1_000).unwrap();
        record(&dir, &input(r#"{"session_id":"../x"}"#), 1_000).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    }

    #[test]
    fn a_corrupt_file_is_reported_then_replaced() {
        let dir = tempdir("corrupt");
        fs::create_dir_all(dir.join(DIR_NAME)).unwrap();
        fs::write(dir.join(DIR_NAME).join("s1.json"), "{oops").unwrap();
        let reason = read(&dir, "s1", 1_000).reason.unwrap();
        assert!(reason.contains("cannot parse"));
        record(&dir, &at(80.0), 1_000).unwrap();
        assert_eq!(read(&dir, "s1", 1_000).status, Status::Ok);
    }

    #[test]
    fn prune_removes_only_old_files() {
        let dir = tempdir("prune");
        record(&dir, &at(80.0), 1_000).unwrap();
        let sessions = dir.join(DIR_NAME);
        prune(&sessions, SystemTime::now() + KEEP / 2);
        assert_eq!(fs::read_dir(&sessions).unwrap().count(), 1);
        prune(&sessions, SystemTime::now() + KEEP * 2);
        assert_eq!(fs::read_dir(&sessions).unwrap().count(), 0);
    }

    #[test]
    fn report_json_contract_ok() {
        let dir = tempdir("contract");
        record(&dir, &at(39.0), 1_000).unwrap();
        insta::assert_json_snapshot!(read(&dir, "s1", 1_100));
    }

    #[test]
    fn report_json_contract_unavailable() {
        insta::assert_json_snapshot!(read(&tempdir("contract-none"), "s1", 1_100));
    }
}
