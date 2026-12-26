#![cfg(unix)]
use rust_ci_engine::universal::plan;
use serde_json::json;
use std::path::Path;

#[test]
fn shared_fixture_has_deterministic_exact_calls() {
    let compile = || {
        serde_json::to_vec(
            &plan(
                Path::new("proof/source"),
                Path::new("vendor/automation/packages"),
            )
            .unwrap(),
        )
        .unwrap()
    };
    let bytes = compile();
    assert_eq!(bytes, compile());
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        value["steps"]["python"][0]["argv"],
        json!(["python3", "-m", "unittest", "discover"])
    );
    assert_eq!(value["steps"]["node"][0]["argv"], json!(["node", "--test"]));
}
