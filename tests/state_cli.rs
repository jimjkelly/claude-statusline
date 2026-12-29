#![expect(
    clippy::unwrap_used,
    reason = "tests drive the cargo-built binary; failure to run it is a test bug"
)]

use std::process::Command;

#[test]
fn state_prints_json_with_supported_flag() {
    let out = Command::new(env!("CARGO_BIN_EXE_claude-statusline"))
        .arg("state")
        .output()
        .unwrap();
    assert!(out.status.success());
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let supported = json["supported"].as_bool().unwrap();
    assert_eq!(supported, cfg!(target_os = "macos"));
    if supported {
        let tier = json["tier"].as_str().unwrap();
        assert!(["full", "conserve", "minimal"].contains(&tier));
    }
}

fn state_json(state_home: &std::path::Path) -> serde_json::Value {
    let out = Command::new(env!("CARGO_BIN_EXE_claude-statusline"))
        .arg("state")
        .env("XDG_STATE_HOME", state_home)
        .output()
        .unwrap();
    assert!(out.status.success());
    serde_json::from_slice(&out.stdout).unwrap()
}

fn render(fixture: &str, state_home: &std::path::Path) -> std::process::Output {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_claude-statusline"))
        .env("XDG_STATE_HOME", state_home)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let input = std::fs::read(fixture).unwrap();
    child.stdin.take().unwrap().write_all(&input).unwrap();
    child.wait_with_output().unwrap()
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "claude-statusline-cli-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn state_reports_usage_unavailable_before_any_render() {
    let json = state_json(&scratch("empty"));
    assert_eq!(json["usage"]["status"], "unavailable");
    assert!(json["usage"]["reason"].is_string());
    assert!(json["usage"]["five_hour"].is_null());
    assert!(json["usage"]["age_seconds"].is_null());
}

#[test]
fn render_saves_rate_limits_for_state() {
    let home = scratch("saved");
    assert!(render("tests/fixtures/full.json", &home).status.success());
    let usage = &state_json(&home)["usage"];
    assert_eq!(usage["status"], "ok");
    assert_eq!(usage["five_hour"]["used_percent"], 27.0);
    assert_eq!(usage["five_hour"]["resets_at"], 1_749_250_000);
    assert_eq!(usage["seven_day"]["used_percent"], 34.0);
    assert!(usage["age_seconds"].as_i64().unwrap() < 60);
    // The fixture's reset time is long past.
    assert_eq!(usage["five_hour"]["expired"], true);
}

#[test]
fn render_without_rate_limits_keeps_the_previous_snapshot() {
    let home = scratch("kept");
    render("tests/fixtures/full.json", &home);
    assert!(render("tests/fixtures/no_rate_limits.json", &home)
        .status
        .success());
    assert_eq!(state_json(&home)["usage"]["status"], "ok");
}

#[test]
fn unwritable_state_dir_does_not_break_the_render() {
    let home = scratch("unwritable");
    let blocker = home.join("blocker");
    std::fs::write(&blocker, "x").unwrap();
    let out = render("tests/fixtures/full.json", &blocker);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("27%"));
}

#[test]
fn corrupt_snapshot_is_reported_not_fatal() {
    let home = scratch("corrupt");
    let dir = home.join("claude-statusline");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("usage.json"), "{oops").unwrap();
    let usage = &state_json(&home)["usage"];
    assert_eq!(usage["status"], "unavailable");
    assert!(usage["reason"].as_str().unwrap().contains("cannot parse"));
}

/// Render once with the given `rate_limits` JSON, then report `usage`.
fn usage_after(limits: &str, state_home: &std::path::Path) -> serde_json::Value {
    let fixture = state_home.join("input.json");
    std::fs::write(
        &fixture,
        format!(r#"{{"model":{{"display_name":"x"}},"rate_limits":{limits}}}"#),
    )
    .unwrap();
    let out = render(fixture.to_str().unwrap(), state_home);
    assert!(out.status.success());
    state_json(state_home)["usage"].clone()
}

#[test]
fn stale_render_does_not_replace_newer_usage() {
    let home = scratch("stale");
    usage_after(
        r#"{"five_hour":{"used_percentage":80,"resets_at":4000018000},
            "seven_day":{"used_percentage":50,"resets_at":4000600000}}"#,
        &home,
    );
    let usage = usage_after(
        r#"{"five_hour":{"used_percentage":95,"resets_at":4000000000},
            "seven_day":{"used_percentage":30,"resets_at":4000600000}}"#,
        &home,
    );
    assert_eq!(usage["five_hour"]["used_percent"], 80.0);
    assert_eq!(usage["seven_day"]["used_percent"], 50.0);
}

#[test]
fn render_lacking_a_window_keeps_the_stored_one() {
    let home = scratch("one-window");
    usage_after(
        r#"{"seven_day":{"used_percentage":50,"resets_at":4000600000}}"#,
        &home,
    );
    let usage = usage_after(
        r#"{"five_hour":{"used_percentage":10,"resets_at":4000018000}}"#,
        &home,
    );
    assert_eq!(usage["five_hour"]["used_percent"], 10.0);
    assert_eq!(usage["seven_day"]["used_percent"], 50.0);
}
