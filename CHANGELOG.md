# Changelog

All notable changes to this project are documented here.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- The minimum supported Rust version is now 1.89, for file locks in `std`.

### Added

- `state` reports a `session` object with the context window and cost of the
  session whose agent runs it, or of `--session <id>`. Each statusline render
  records them in `sessions/<session id>.json` beside `usage.json`.
- `state` reports `usage.weekly_pace`: weekly usage against an even spend.
- Cursor CLI payloads: a fractional context percentage no longer drops the
  context segment, and the width Cursor sends is used for the layout.
- `state` reports a `usage` object with the session (5-hour) and weekly (7-day)
  rate-limit windows: used percentage, reset time, seconds until reset, an
  `expired` flag, and when the value was first recorded and its age. Each
  statusline render merges the windows Claude Code reports into
  `$XDG_STATE_HOME/claude-statusline/usage.json` (default
  `~/.local/state/...`), so an idle session's older numbers never replace
  newer ones. `usage` is also reported off macOS, where `supported` is `false`.
- `state` reports `charge_held`, true on AC while Optimized Battery Charging
  or a charge limit holds the charge back. A battery draining to such a hold
  on a charger of 60 W or more, above 50%, is now tier `full`.

- `claude-statusline state` prints screen-lock, idle time, battery and
  charger readings, and a work tier (`full`, `conserve`, `minimal`) as JSON.
  macOS only; elsewhere it reports `{"supported":false}`.
- A power icon at the end of line 3: a plug on AC, a battery on battery, and
  yellow or red battery icons at tiers `conserve` and `minimal`.
- An `N unsigned` segment on line 3 counting unsigned commits that are on no
  remote, in repositories that sign by default.

## [0.1.0] - 2026-08-18

Initial release.

### Added

- Three-line statusline for Claude Code: session (5-hour) and weekly (7-day)
  rate-limit bars with time-until-reset and model name on line 1; context
  window, weekly pace pendulum, cost, duration, lines changed, and pull-request
  state on line 2; working directory and git branch on line 3.
- Green/yellow/red thresholds at 60% and 85% for usage bars.
- Weekly pace pendulum comparing actual usage against a flat-budget
  expectation.
- Responsive collapse: line 2 sheds segments by priority and line 1 shrinks its
  bars when `COLUMNS` is tight. Requires Claude Code 2.1.153 or later, which
  exports `COLUMNS` to the statusline process.
- `--nerd` for Nerd Font glyphs, `--no-color` (also honors `NO_COLOR`), and
  `--debug` to dump parsed stdin to stderr.
- Nix flake exposing the package, a dev shell, and a formatter.
- Prebuilt release binaries for macOS (Apple Silicon and Intel), Linux (x86_64
  and ARM64), and Windows (x86_64), each with a SHA-256 checksum.

### Notes

- Input parsing degrades per field: an unrecognized shape in one part of the
  Claude Code payload drops that segment rather than blanking the statusline.
- The git branch lookup is bounded by a 500 ms timeout so a stalled repository
  cannot wedge the statusline.

[Unreleased]: https://github.com/jimjkelly/claude-statusline/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/jimjkelly/claude-statusline/releases/tag/v0.1.0
