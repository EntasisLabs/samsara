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

#[test]
fn rejects_non_flat_or_invalid_workflows() {
    let root =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("workflow-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let dir = root.join(".samsara");
    std::fs::create_dir(&dir).unwrap();
    let reject = |text: &str, expected: &str| {
        std::fs::write(dir.join("ci.gr"), text).unwrap();
        let error = plan(&root, Path::new("vendor/automation/packages"))
            .err()
            .expect("invalid workflow accepted");
        assert!(error.to_string().contains(expected), "{text}: {error}");
    };
    let valid = include_str!("../proof/source/.samsara/ci.gr");
    reject(
        &format!(
            "import {{ python_test }} from \"automation/python\"\nimport {{ node_test }} from \"automation/node\"\n{valid}"
        ),
        "expected one CI declaration without imports",
    );
    reject(
        &valid.replace("discover: true", "discover: \"yes\""),
        "python_test: 'discover' expects Bool",
    );
    reject(
        &format!("{valid}\npipeline Extra {{}}"),
        "expected one CI declaration without imports",
    );
    reject("pipeline CI {}", "expected nonempty pipeline");
    reject(
        &valid.replace("step node_test()", "max_attempts 2"),
        "empty job",
    );
    reject(
        &valid.replace("step node_test()", "check lint"),
        "unsupported clause check",
    );
    reject(&valid.replace("node_test", "unregistered"), "unregistered");
    std::fs::remove_dir_all(root).unwrap();
}
