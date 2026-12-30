# claude-statusline

A small Rust statusline for Claude Code and the Cursor CLI. Three lines, color-coded, with
session (5-hour) and weekly (7-day) rate-limit usage front and center.

```
Sess [███░░░░░░░░░] 27% 3h17m · Week [████░░░░░░░░] 34% 4d2h · Opus 4.7
Ctx [█████░░░░░░░] 39% · Pace [░░░░░█░░|░░░░░░] -24% · $1.23 · 12m · +24/-7 · #42 approved
claude-statusline · main
```

Bar colors shift green → yellow → red as usage climbs (thresholds at 60%
and 85%). The pace pendulum on line 2 compares actual weekly usage to a
flat-budget expectation: green when under pace, yellow up to 10% over,
red beyond. Line 2 collapses from a fixed priority list when the
terminal narrows.

## Install

### Prebuilt binaries

Each [release](https://github.com/jimjkelly/claude-statusline/releases) ships
archives with a `.sha256` alongside:

| Platform | Target |
| --- | --- |
| macOS (Apple Silicon) | `aarch64-apple-darwin` |
| macOS (Intel) | `x86_64-apple-darwin` |
| Linux (x86_64) | `x86_64-unknown-linux-gnu` |
| Linux (ARM64) | `aarch64-unknown-linux-gnu` |
| Windows (x86_64) | `x86_64-pc-windows-msvc` |

Windows on ARM runs the x86_64 build under emulation. Linux builds link
against glibc; use the Nix or Cargo install on musl systems such as Alpine.

### Nix

```bash
nix run github:jimjkelly/claude-statusline
```

Or add the flake as an input and pull `packages.<system>.default` into
your profile or home-manager config:

```nix
{
  inputs.claude-statusline.url = "github:jimjkelly/claude-statusline";
}
```

The flake also exposes a `devShells.default` with the Rust toolchain,
and a `formatter` (nixfmt).

### Cargo

```bash
cargo build --release
```

The binary lands at `./target/release/claude-statusline`. Move it onto your
PATH or reference it by absolute path.

`git` must be on `PATH` at runtime — the branch segment shells out to it.

## Wire it up

Add to `~/.claude/settings.json`:

```json
{
  "statusLine": {
    "type": "command",
    "command": "/absolute/path/to/claude-statusline",
    "padding": 0,
    "refreshInterval": 30
  }
}
```

Add `--nerd` to the command if your terminal has a Nerd Font installed.

Responsive collapse needs **Claude Code 2.1.153 or later**, which exports
`COLUMNS` to the statusline process. Claude Code captures stdout, so terminal
width cannot be detected any other way; on older versions the layout falls
back to a fixed 80 columns.

### Cursor CLI

The Cursor CLI (`agent`) pipes a similar payload to its own statusline
command. Add to `~/.cursor/cli-config.json` while no `agent` session is
running, since a session can overwrite the file on exit:

```json
{
  "statusLine": {
    "type": "command",
    "command": "/absolute/path/to/claude-statusline",
    "padding": 0,
    "updateIntervalMs": 2000,
    "timeoutMs": 2000
  }
}
```

It shows the model, context window, directory, branch and power. Cursor sends
no rate limits or cost, so those segments are absent. This is built from
community descriptions of Cursor's payload and has not been run against a live
session. The Cursor editor has no statusline command, so there
`claude-statusline state` reports the machine's state but no `session`.

## Flags

- `--nerd` — use Nerd Font glyphs in place of text labels.
- `--no-color` — disable color (also respects the `NO_COLOR` env var).
- `--debug` — pretty-print parsed stdin JSON to stderr.

## What it shows

**Line 1** (always present, never collapses): session and weekly usage
bars with time-until-reset, plus the model name.

**Line 2** (collapses from right to left at narrow widths): context-window
percentage, pace pendulum, session cost, duration, lines added/removed, and
pull-request status when Claude Code surfaces it.

**Line 3**: working directory, git branch, `N unsigned` when the
repository signs commits by default (`commit.gpgsign`), has a remote, and
holds commits that are on no remote and carry no signature, and a power
icon (macOS only).

The power icon shows one of four states:

| State | When | Nerd | Plain |
| --- | --- | --- | --- |
| Plugged in | on AC, tier `full` | plug | `AC` |
| On battery | on battery, tier `full` | full battery | `Bat` |
| Conserve | tier `conserve`, on battery or on a charger that cannot keep up | half battery, yellow | `Bat`, yellow |
| Minimal | tier `minimal` | empty battery, red | `Bat`, red |

See [`state`](#state) for the tier rules.

When the parsed stdin lacks a field (older Claude Code, API-plan
accounts, sessions without a PR, etc.), the corresponding segment is
silently dropped.

## `state`

`claude-statusline state` prints one line of JSON for agents, hooks and
scripts. It covers three scopes: the machine (`presence`, `power`, `tier`), the
Claude account (`usage`) and one agent session (`session`):

```json
{
  "supported": true,
  "presence": { "locked": false, "idle_seconds": 4.7 },
  "power": {
    "source": "ac",
    "battery_percent": 78,
    "charging": false,
    "charge_held": false,
    "battery_current_ma": -480,
    "battery_voltage_mv": 12700,
    "battery_watts": -6.1,
    "adapter_watts": 30
  },
  "tier": "conserve",
  "reason": "on AC (30 W) but battery draining 6.1 W",
  "usage": {
    "status": "ok",
    "reason": null,
    "captured_at": 1749246400,
    "age_seconds": 12,
    "five_hour": {
      "used_percent": 27.0,
      "resets_at": 1749250000,
      "resets_in_seconds": 3588,
      "expired": false,
      "captured_at": 1749246400,
      "age_seconds": 12
    },
    "seven_day": {
      "used_percent": 34.0,
      "resets_at": 1749500000,
      "resets_in_seconds": 253588,
      "expired": false,
      "captured_at": 1749245812,
      "age_seconds": 600
    },
    "weekly_pace": { "expected_percent": 58.1, "delta_percent": -24.1 }
  },
  "session": {
    "status": "ok",
    "reason": null,
    "id": "3672f593-4910-5b22-b675-2fb7b281e8ab",
    "captured_at": 1749246400,
    "age_seconds": 12,
    "context": {
      "used_percent": 39.0,
      "used_tokens": 78000,
      "window_tokens": 200000
    },
    "cost_usd": 1.234
  }
}
```

`presence` is absent without a GUI session, and `power` when there is no
readable battery. `adapter_watts` is `null` on battery. `charge_held` is
true on AC while the battery controller holds the charge back on purpose
(`ChargerData.NotChargingReason` is non-zero), as Optimized Battery Charging
and charge limits do; macOS may run the machine from the battery meanwhile.
Off macOS `supported` is `false` and only `usage` and `session` are reported.

The tier suggests how hard to work given the power situation. It does not
consider `usage` or `session`:

| Source | Battery | Tier |
| --- | --- | --- |
| AC, battery holding (current ≥ −100 mA) | any | `full` |
| AC ≥ 60 W, battery draining with `charge_held` | > 50% | `full` |
| AC, battery draining | ≥ 20% | `conserve` |
| AC, battery draining | < 20% | `minimal` |
| battery | > 50% | `full` |
| battery | 20–50% | `conserve` |
| battery | < 20% | `minimal` |

Readings come from CoreGraphics and the `AppleSmartBattery` IOKit registry
entry, without spawning processes. The battery gauge refreshes its averaged
current roughly every 90 seconds.

### `usage`

Claude Code passes rate-limit usage only to the statusline command, so each
render records the windows it received in
`$XDG_STATE_HOME/claude-statusline/usage.json` (default
`~/.local/state/claude-statusline/usage.json`) and `state` reads that file
back. A failure never affects the statusline; `--debug` prints it to stderr.

The numbers are account-wide, but an idle session keeps rendering the ones it
last received. So each render is merged into the file, window by window:

- A window with a later reset time replaces the stored one, whatever its
  percentage. Reset times within 5 minutes of each other count as the same
  window.
- Within the same window the higher percentage wins, since usage only grows.
- A window the render lacks keeps its stored value.

A lock file beside the snapshot keeps concurrent renders from losing each
other's updates. A render that cannot get the lock within 50 ms skips
recording.

If usage drops within a window, as after switching accounts or changing plan,
the old higher value stays until that window resets. Delete `usage.json` to
start afresh.

- `status` is `ok` or `unavailable`. `unavailable` means no snapshot exists
  yet or it cannot be read, and `reason` says why; every other key is then
  `null`. Claude Code only sends `rate_limits` for claude.ai Pro, Max and
  Ultra logins (not API-key billing), from v2.1.80, after the first API
  response of a session. `claude-statusline` must be the `statusLine` command.
- `five_hour` and `seven_day` are each `null` when Claude Code has never
  reported that window. Otherwise it has `used_percent` (0 to 100), `resets_at`
  (epoch seconds), `resets_in_seconds` (0 once passed) and `expired`, true
  when the reset has passed since the snapshot, so `used_percent` describes
  a window that is over and the real usage is unknown.
- Each window's `captured_at` and `age_seconds` say when that value was first
  recorded. A render repeating the same value does not reset the age, because
  it may come from an idle session. A large age therefore means either that
  usage has not grown or that no session has reported newer numbers; treat
  `used_percent` as a lower bound. A small age means the value is new to the
  file, not that Claude Code fetched it just then.
- The top-level `captured_at` and `age_seconds` are those of the window
  recorded most recently.
- `weekly_pace` compares `seven_day` with an even spend over the week, as the
  pendulum does: `delta_percent` is used minus expected, so positive means over
  pace. It is a lower bound like `used_percent`, and `null` once the window has
  expired.

For example, to pause when the session window is nearly spent:

```bash
claude-statusline state | jq -r '.usage.five_hour // empty | select(.expired | not) | .used_percent'
```

### `session`

Each render also records its session's context window and cost in
`sessions/<session id>.json`, beside `usage.json`. The latest render wins, and
files untouched for 30 days are deleted.

`state` reports the session whose agent runs it, from `CLAUDE_CODE_SESSION_ID`
(Claude Code) or `CURSOR_CONVERSATION_ID` (Cursor, undocumented there). If both
are set, one agent started the other and `state` cannot tell which is calling,
so it reports `unavailable`. `--session <id>` overrides both.

- `status` is `ok` or `unavailable`, with the `reason`, as for `usage`.
- `context` describes the main conversation. A subagent that shares its
  parent's session ID sees the parent's numbers, not its own.
- `context.used_percent` is the agent's own figure. Claude Code 2.1.336 and
  later measures it against the auto-compact window, so it can be higher than
  `used_tokens / window_tokens`. It and `used_tokens` are `null` before the
  first response and after a compaction, until the next response.
- `cost_usd` is the agent's client-side estimate, `null` when not sent.
- `age_seconds` counts from when these values were first recorded. The
  statusline runs between responses, so numbers can lag within a long turn.

For example, this Claude Code hook tells Claude when context is nearly full.
Add it to `~/.claude/settings.json`:

```json
{
  "hooks": {
    "UserPromptSubmit": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "claude-statusline state | jq -r '.session.context.used_percent // 0 | select(. >= 80) | \"Context is \\(round)% full. Save progress notes before starting large work.\"'"
          }
        ]
      }
    ]
  }
}
```

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or
  <http://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally
submitted for inclusion in this work by you, as defined in the
Apache-2.0 license, shall be dual licensed as above, without any
additional terms or conditions.
