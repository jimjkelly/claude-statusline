use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use claude_statusline::cli::{Cli, Command};
use claude_statusline::color;
use claude_statusline::git;
use claude_statusline::host::{self, Report};
use claude_statusline::input::Input;
use claude_statusline::render::{render, Local, RenderOptions};
use claude_statusline::session::{self, SessionId, SessionReport};
use claude_statusline::theme::Theme;
use claude_statusline::usage::{self, UsageReport};

/// Shown whenever stdin is empty or unparseable. Claude Code renders our
/// stdout verbatim, so we always emit something rather than failing.
const NO_DATA: &str = "claude-statusline (no data)";

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Claude Code captures our stdout, so `tput cols` cannot see the terminal.
/// It exports `COLUMNS` instead (Claude Code 2.1.153+); older versions leave
/// it unset and we fall back to 80.
fn columns() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(80)
}

/// Dump raw stdin to stderr for troubleshooting. Never fails the run: this is
/// the one path that has to work when everything else is broken.
fn debug_dump(raw: &str) {
    let mut err = io::stderr().lock();
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(value) => {
            let pretty = serde_json::to_string_pretty(&value).unwrap_or_else(|_| raw.to_string());
            let _ = writeln!(err, "{pretty}");
        }
        Err(e) => {
            let _ = writeln!(err, "claude-statusline: stdin is not valid JSON: {e}");
            let _ = writeln!(err, "{raw}");
        }
    }
}

fn run(args: &Cli) -> anyhow::Result<String> {
    let mut buf = String::new();
    io::stdin().read_to_string(&mut buf)?;

    if args.debug {
        debug_dump(&buf);
    }

    if buf.trim().is_empty() {
        return Ok(NO_DATA.to_string());
    }

    let input: Input = match Input::from_reader(buf.as_bytes()) {
        Ok(v) => v,
        Err(e) => {
            if args.debug {
                let mut err = io::stderr().lock();
                let _ = writeln!(err, "claude-statusline: parse error: {e}");
            }
            return Ok(NO_DATA.to_string());
        }
    };

    let theme = if args.nerd { Theme::Nerd } else { Theme::Plain };
    let color_on = color::enabled(args.no_color, std::env::var("NO_COLOR").ok().as_deref());
    let cwd = PathBuf::from(&input.workspace.current_dir);
    let has_cwd = !cwd.as_os_str().is_empty();
    // One budget for every git call in this refresh, so a stalled repo costs
    // at most git::TIMEOUT in total.
    let git_deadline = Instant::now() + git::TIMEOUT;
    let branch = if has_cwd {
        git::current_branch(&cwd, git_deadline)
    } else {
        None
    };
    let unsigned_commits = if has_cwd {
        git::unsigned_local_commits(&cwd, git_deadline).unwrap_or(0)
    } else {
        0
    };
    let local = Local {
        branch: branch.as_deref(),
        unsigned_commits,
        host: host::read_power(),
    };
    let now = now_epoch();
    record(&input, now, args.debug);
    let width = input.render_width_chars.unwrap_or_else(columns);
    let opts = RenderOptions::new(theme, color_on, now, width);

    Ok(render(&input, local, opts))
}

/// Record the rate limits and session values this render saw for `state`. A
/// failure must not disturb the render, so it is reported only under `--debug`.
fn record(input: &Input, now: i64, debug: bool) {
    let warn = |what: &str, result: io::Result<()>| {
        if let (Err(e), true) = (result, debug) {
            let mut err = io::stderr().lock();
            let _ = writeln!(err, "claude-statusline: cannot record {what}: {e}");
        }
    };
    if let Some(path) = usage::snapshot_path() {
        warn("usage", usage::record(&path, &input.rate_limits, now));
    }
    if let Some(dir) = usage::state_dir() {
        warn("session", session::record(&dir, input, now));
    }
}

/// The `state` subcommand: host, usage and session state as one line of JSON.
fn state(session: Option<&str>) -> anyhow::Result<String> {
    let now = now_epoch();
    let usage = UsageReport::read(usage::snapshot_path().as_deref(), now);
    let session = match SessionId::resolve(session, |name| std::env::var(name).ok()) {
        Ok(id) => match usage::state_dir() {
            Some(dir) => SessionReport::read(&dir, id, now),
            None => SessionReport::unavailable(Some(id), usage::NO_STATE_DIR.to_string()),
        },
        Err(reason) => SessionReport::unavailable(None, reason),
    };
    Ok(serde_json::to_string(&Report::new(
        host::read(),
        usage,
        session,
    ))?)
}

fn main() -> anyhow::Result<()> {
    let args = Cli::parse_args();
    let output = match &args.command {
        Some(Command::State { session }) => state(session.as_deref())?,
        None => run(&args)?,
    };
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{output}")?;
    Ok(())
}
