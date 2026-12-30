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

#[test]
fn asset_pipeline_typed_params_artifacts_and_traits() {
    let root =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("asset-wf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(".samsara")).unwrap();

    // Copy rndr + asset_validate packages into a temp catalog.
    let catalog = root.join("packages");
    std::fs::create_dir(&catalog).unwrap();
    std::fs::copy("packages/rndr.json", catalog.join("rndr.json")).unwrap();
    std::fs::copy(
        "packages/asset_validate.json",
        catalog.join("asset_validate.json"),
    )
    .unwrap();
    let sha = |p: &Path| {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(std::fs::read(p).unwrap()))
    };
    std::fs::write(
        catalog.join("catalog.json"),
        serde_json::to_vec(&json!({
            "sdk": 1,
            "packages": [
                { "id": "rndr", "version": "1.0.0", "sha256": sha(&catalog.join("rndr.json")) },
                { "id": "asset_validate", "version": "1.0.0", "sha256": sha(&catalog.join("asset_validate.json")) }
            ]
        }))
        .unwrap(),
    )
    .unwrap();

    // Valid asset pipeline compiles with GPU trait, declared artifacts, and visual review gate.
    std::fs::copy("examples/asset-pipeline/pipeline.gr", root.join(".samsara/ci.gr")).unwrap();
    let compiled = plan(&root, &catalog).unwrap();
    assert_eq!(compiled.steps["render"][0].requires_traits, vec!["gpu"]);
    assert_eq!(compiled.produces["render"], vec!["renders/sheet.png"]);
    assert_eq!(compiled.reviews["visual_review"], "visual");
    assert!(compiled.steps["visual_review"].is_empty());

    // Traversal in relpath parameter is rejected.
    let bad_path = std::fs::read_to_string("examples/asset-pipeline/pipeline.gr")
        .unwrap()
        .replace("scenes/hero.gr", "../etc/passwd.gr");
    std::fs::write(root.join(".samsara/ci.gr"), bad_path).unwrap();
    assert!(plan(&root, &catalog).is_err());

    // Consuming an artifact not produced by any ancestor is rejected.
    let bad_consume = r#"pipeline Bad {
  job "a" { step rndr_check(file: "scenes/hero.gr") }
  job "b" { needs "a" consumes "dist/missing.glb" review visual }
}"#;
    std::fs::write(root.join(".samsara/ci.gr"), bad_consume).unwrap();
    assert!(
        plan(&root, &catalog)
            .err()
            .expect("missing ancestor artifact accepted")
            .to_string()
            .contains("dist/missing.glb")
    );

    std::fs::remove_dir_all(root).unwrap();
}
