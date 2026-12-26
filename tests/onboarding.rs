use grapheme_compiler::{CompileOptions, SyntaxCatalog, compile_program, parse};
use rust_ci_engine::onboarding::{MAX_WORKFLOW_BYTES, Registry};
use serde_json::{Value, json};
use std::{fs, path::PathBuf, process::Command, time::SystemTime};

const WORKFLOW: &str = ".ci/build.gr";
const SOURCE: &str =
    "pipeline Rust {\n job \"native\" {\n check fmt\n check clippy\n check test\n }\n}\n";

struct Fixture {
    dir: PathBuf,
    root: PathBuf,
    registry: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
impl Fixture {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "ci-onboard-{}-{stamp}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&dir).unwrap();
        let f = Self {
            root: dir.join("third project"),
            registry: dir.join("operator.json"),
            dir,
        };
        fs::create_dir_all(f.root.join(".ci")).unwrap();
        f.git(&["init", "-q"]);
        fs::write(f.root.join(WORKFLOW), SOURCE).unwrap();
        f.commit();
        f
    }
    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .current_dir(&self.root)
            .env_clear()
            .args([
                "-c",
                "user.name=CI",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }
    fn commit(&self) {
        self.git(&["add", "."]);
        self.git(&["commit", "-qm", "fixture"]);
    }
    fn approval(&self) -> Value {
        json!({"id":"third", "root": self.root, "commit": self.git(&["rev-parse", "HEAD"]), "workflow":WORKFLOW,"checks":["fmt","clippy","test"]})
    }
    fn load(&self, entries: Value) -> anyhow::Result<Registry> {
        fs::write(&self.registry, entries.to_string())?;
        Registry::load(&self.registry)
    }
}

#[test]
fn third_repo_compiles_approved_blob_despite_new_head_replacement_and_dirty_checkout()
-> anyhow::Result<()> {
    let f = Fixture::new();
    let entry = f.approval();
    let oid = entry["commit"].as_str().unwrap();
    let blob = f.git(&["rev-parse", "HEAD:.ci/build.gr"]);
    fs::write(f.root.join(WORKFLOW), "new head")?;
    f.commit();
    f.git(&["replace", oid, "HEAD"]);
    fs::write(f.root.join(WORKFLOW), "dirty")?;
    fs::write(f.root.join("operator.json"), r#"{"checks":["shell"]}"#)?;
    let registry = f.load(json!([entry]))?;
    let pinned = registry.pin("third", oid)?;
    assert_eq!(pinned.root(), f.root);
    assert_eq!(
        (pinned.id(), pinned.commit(), pinned.workflow()),
        ("third", oid, WORKFLOW)
    );
    assert_eq!(pinned.blob(), blob);
    assert_eq!(pinned.source(), SOURCE);
    let source = format!(
        "{}\n{}",
        include_str!("../capabilities/ci/entry.gr"),
        pinned.source()
    );
    let syntax_catalog =
        SyntaxCatalog::compile_source(include_str!("../capabilities/ci/syntax.gr"))?.catalog;
    let artifact = compile_program(
        parse(&source)?,
        CompileOptions {
            syntax_catalog,
            ..Default::default()
        },
    )?;
    let ir = grapheme_artifact::ext_ir_document(&artifact.mir.extensions);
    let ids: Vec<_> = ir["extensions"][0]["items"][0]["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["slots"]["task"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["fmt", "clippy", "test"]);
    let commands = pinned.commands(&ids)?;
    assert_eq!(
        commands,
        [
            &["cargo", "fmt", "--all", "--", "--check"][..],
            &[
                "cargo",
                "clippy",
                "--workspace",
                "--all-targets",
                "--locked",
                "--",
                "-D",
                "warnings"
            ],
            &["cargo", "test", "--workspace", "--locked"],
        ]
    );
    assert!(
        registry
            .pin("third", &f.git(&["rev-parse", "HEAD"]))
            .is_err()
    );
    assert!(registry.pin("third", "HEAD").is_err());
    assert!(registry.pin("other", oid).is_err());
    Ok(())
}

#[test]
fn only_operator_allowed_checks() {
    let f = Fixture::new();
    let mut entry = f.approval();
    entry["checks"] = json!(["test"]);
    let registry = f.load(json!([entry])).unwrap();
    let pin = registry
        .pin("third", entry["commit"].as_str().unwrap())
        .unwrap();
    for ids in [
        &[][..],
        &["test", "test"],
        &["fmt"],
        &["test; echo"],
        &["shell"],
    ] {
        assert!(pin.commands(ids).is_err());
    }
    assert!(pin.commands(&["test"]).is_ok());
}

#[test]
fn fail_closed_on_bad_registry_and_unsafe_paths() {
    let f = Fixture::new();
    let entry = f.approval();
    assert!(f.load(json!([entry, entry])).is_err());
    for (field, value) in [
        ("commit", json!("HEAD")),
        ("commit", json!("deadbee")),
        ("root", json!(".")),
        ("root", json!(f.root.join(".ci"))),
        ("shell", json!(true)),
        ("checks", json!(["run"])),
        ("checks", json!(["lint_core"])),
        ("checks", json!(["test", "suite/test"])),
        ("checks", json!(["suite/test", "suite/test"])),
        ("checks", json!(["suite/../test"])),
        ("checks", json!(["suite/bad-id"])),
        ("checks", json!(["catalog/test"])),
        ("checks", json!([])),
        ("checks", json!(["fmt", "fmt"])),
    ] {
        let mut bad = entry.clone();
        bad[field] = value;
        assert!(f.load(json!([bad])).is_err(), "{field}");
    }
    for path in [
        "../x.gr",
        "dir/../x.gr",
        "./x.gr",
        "/x.gr",
        "dir//x.gr",
        "dir\\x.gr",
        ".git/x.gr",
        ":(glob)*.gr",
        "--help.gr",
        "x.sh",
    ] {
        let mut bad = entry.clone();
        bad["workflow"] = json!(path);
        assert!(f.load(json!([bad])).is_err(), "{path}");
    }
    let local = f.root.join("operator.json");
    fs::write(&local, json!([entry]).to_string()).unwrap();
    assert!(Registry::load(&local).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let alias = f.dir.join("alias");
        symlink(&local, &alias).unwrap();
        assert!(Registry::load(&alias).is_err());
        fs::set_permissions(&f.registry, fs::Permissions::from_mode(0o666)).unwrap();
        assert!(f.load(json!([entry])).is_err());
    }
}

#[test]
fn rejects_non_commit_missing_or_non_regular_and_invalid_blobs() {
    let f = Fixture::new();
    let mut entry = f.approval();
    for oid in [f.git(&["rev-parse", "HEAD:.ci/build.gr"]), "a".repeat(40)] {
        entry["commit"] = json!(oid);
        assert!(f.load(json!([entry])).unwrap().pin("third", &oid).is_err());
    }
    let path = f.root.join(WORKFLOW);
    let rejected = || {
        f.commit();
        let entry = f.approval();
        assert!(
            f.load(json!([entry]))
                .unwrap()
                .pin("third", entry["commit"].as_str().unwrap())
                .is_err()
        );
    };
    for data in [
        vec![],
        vec![0xff],
        b"a\0b".to_vec(),
        vec![b'a'; MAX_WORKFLOW_BYTES + 1],
    ] {
        fs::write(&path, data).unwrap();
        rejected();
    }
    fs::remove_file(&path).unwrap();
    rejected();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("../other.gr", &path).unwrap();
        rejected();
    }
}
