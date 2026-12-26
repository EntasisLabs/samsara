use std::process::Command;
fn cli(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rust-ci-engine"))
        .args(args)
        .output()
        .unwrap()
}
#[test]
fn validate_explicitly_structural_only() {
    let out = cli(&["validate", "examples/request.json"]);
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("execution NOT validated")
    );
}
#[test]
fn submit_rejects_without_green_or_run_id() {
    let out = cli(&["submit", "examples/request.json"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(
        String::from_utf8(out.stderr)
            .unwrap()
            .contains("nothing submitted")
    );
}
#[test]
fn usage_and_missing_file_fail() {
    assert_eq!(cli(&[]).status.code(), Some(2));
    assert_eq!(
        cli(&["validate", "nonexistent.json"]).status.code(),
        Some(2)
    );
}

#[test]
fn inspect_prints_offline_terminal_record_not_fake_green() {
    let out = cli(&[
        "inspect",
        "examples/request.json",
        "examples/skipped-result.json",
    ]);
    assert!(out.status.success());
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["state"], "skipped");
}
