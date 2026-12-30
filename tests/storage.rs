#![cfg(unix)]
use rust_ci_engine::storage::{Attempt, CacheKey, Quota, Store};
use std::{
    fs,
    io::ErrorKind,
    os::unix::fs::{DirBuilderExt, symlink},
    path::PathBuf,
    sync::{Arc, Barrier},
    thread,
};
const Q: Quota = Quota {
    max_entries: 8,
    max_payload: 64,
    max_bytes: 2048,
};
const ID: Attempt = Attempt {
    run_id: "run",
    job_id: "lint",
    attempt: 1,
};
struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "ci-storage-{}-{:?}-{:?}",
            std::process::id(),
            thread::current().id(),
            std::time::SystemTime::now()
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    fn open(&self) -> Store {
        Store::open(&self.0, Q, Q).unwrap()
    }
    fn entry(&self, prefix: &str) -> PathBuf {
        fs::read_dir(&self.0)
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_str().unwrap().starts_with(prefix))
            .unwrap()
            .path()
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn key(repo: &str) -> CacheKey {
    CacheKey::new(repo, "main", "rust", &"a".repeat(64), &["cargo", "test"]).unwrap()
}
#[test]
fn durable_replay_and_attempts() {
    let root = Root::new();
    let store = root.open();
    let log = store.put_log(ID, "stdout", b"abcde", 3).unwrap();
    assert!(log.truncated);
    assert!(store.put_log(ID, "stdout", b"abc", 3).is_err());
    assert!(
        store
            .read_log(&rust_ci_engine::contract::LogReference {
                truncated: false,
                ..log.clone()
            })
            .is_err()
    );
    assert_eq!(log.bytes, 3);
    assert_eq!(
        log.sha256,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(root.open().read_log(&log).unwrap(), b"abc");
    let mut r = store.put_result(ID, "stdout", b"ok").unwrap();
    assert_eq!(r.path, "v1/run/lint/1/result/stdout");
    assert_eq!(root.open().put_result(ID, "stdout", b"ok").unwrap(), r);
    assert_eq!(
        store.put_result(ID, "stdout", b"fail").unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    for id in [
        Attempt {
            run_id: "new",
            ..ID
        },
        Attempt {
            job_id: "test",
            ..ID
        },
        Attempt { attempt: 2, ..ID },
    ] {
        store.put_result(id, "stdout", b"fail").unwrap();
    }
    assert_eq!(store.read_result(&r).unwrap(), b"ok");
    r.sha256.clear();
    assert!(store.read_result(&r).is_err());
}
#[test]
fn confined_even_after_path_replacement() {
    let root = Root::new();
    let outside = Root::new();
    let sub = root.0.join("sub");
    fs::DirBuilder::new().mode(0o700).create(&sub).unwrap();
    let store = Store::open(&sub, Q, Q).unwrap();
    fs::rename(&sub, root.0.join("moved")).unwrap();
    symlink(&outside.0, &sub).unwrap();
    assert!(Store::open(&sub, Q, Q).is_err());
    assert!(Store::open(&root.0.join(".."), Q, Q).is_err());
    for s in [
        "",
        ".",
        "..",
        "/tmp",
        "a/b",
        "a\\b",
        "x\0",
        "😅",
        &"a".repeat(129),
    ] {
        assert!(store.put_result(ID, s, b"").is_err());
        assert!(
            store
                .put_log(Attempt { run_id: s, ..ID }, "ok", b"", 1)
                .is_err()
        );
    }
    assert!(
        store
            .put_result(Attempt { attempt: 0, ..ID }, "x", b"")
            .is_err()
    );
    store.put_result(ID, "ok", b"ok").unwrap();
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 0);
}
#[test]
fn links_and_stale_stage() {
    let root = Root::new();
    let outside = Root::new();
    let file = outside.0.join("data");
    fs::write(&file, b"outside").unwrap();
    symlink(&file, root.0.join(".ci-stage")).unwrap();
    let store = root.open();
    let r = store.put_result(ID, "ok", b"ok").unwrap();
    let path = root.entry("a-");
    for link in [true, false] {
        fs::remove_file(&path).unwrap();
        if link {
            symlink(&file, &path).unwrap()
        } else {
            fs::hard_link(&file, &path).unwrap()
        }
        assert!(store.read_result(&r).is_err());
        assert!(store.put_result(ID, "ok", b"new").is_err());
    }
    assert_eq!(fs::read(file).unwrap(), b"outside");
}
#[test]
fn corruption_and_swaps() {
    let root = Root::new();
    let store = root.open();
    let r = store.put_result(ID, "ok", b"ok").unwrap();
    let path = root.entry("a-");
    let mut bytes = fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&path, &bytes).unwrap();
    assert!(store.read_result(&r).is_err());
    assert!(store.put_result(ID, "ok", b"ok").is_err());
    let k = key("a");
    store.cache_put(&k, b"data").unwrap();
    let c = root.entry("c-");
    let mut bad = fs::read(&c).unwrap();
    *bad.last_mut().unwrap() ^= 1;
    for data in [bad, bytes, vec![], vec![0; 4096]] {
        fs::write(&c, data).unwrap();
        assert_eq!(store.cache_get(&k).unwrap(), None);
        assert!(!c.exists());
        store.cache_put(&k, b"good").unwrap();
    }
    assert_eq!(store.cache_get(&k).unwrap().unwrap(), b"good");
}
#[test]
fn every_cache_dimension_matters() {
    let root = Root::new();
    let store = root.open();
    let k = key("repo");
    store.cache_put(&k, b"hint").unwrap();
    let a = "a".repeat(64);
    let argv = &["cargo", "test"][..];
    for (r, t, tc, d, cmd) in [
        ("other", "main", "rust", &a, argv),
        ("repo", "pr", "rust", &a, argv),
        ("repo", "main", "rust2", &a, argv),
        ("repo", "main", "rust", &"b".repeat(64), argv),
        ("repo", "main", "rust", &a, &["cargot", "est"]),
    ] {
        assert_eq!(
            store
                .cache_get(&CacheKey::new(r, t, tc, d, cmd).unwrap())
                .unwrap(),
            None
        );
    }
    assert_eq!(root.open().cache_get(&k).unwrap().unwrap(), b"hint");
    assert!(store.cache_put(&k, b"other").is_err());
}
#[test]
fn independent_count_and_byte_limits() {
    let root = Root::new();
    let store = Store::open(
        &root.0,
        Quota { max_bytes: 90, ..Q },
        Quota {
            max_entries: 1,
            ..Q
        },
    )
    .unwrap();
    let r = store.put_result(ID, "one", b"1").unwrap();
    assert!(store.put_result(ID, "two", &[0; 60]).is_err());
    assert!(store.cache_put(&key("a"), &[0; 65]).is_err());
    for repo in ["a", "b"] {
        store.cache_put(&key(repo), b"cache").unwrap();
    }
    assert_eq!(store.cache_get(&key("a")).unwrap(), None);
    assert_eq!(store.read_result(&r).unwrap(), b"1");
    store.put_result(ID, "two", b"2").unwrap();
    assert_eq!(
        store.read_result(&r).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(store.cache_get(&key("b")).unwrap().is_some());
}
#[test]
fn competing_publishers() {
    let root = Root::new();
    let barrier = Arc::new(Barrier::new(12));
    let handles: Vec<_> = (0..12)
        .map(|i| {
            let store = root.open();
            let b = barrier.clone();
            thread::spawn(move || {
                b.wait();
                store.put_result(ID, "race", &[i % 2; 64])
            })
        })
        .collect();
    let mut winners = vec![];
    for h in handles {
        match h.join().unwrap() {
            Ok(r) => winners.push(r),
            Err(e) => assert_eq!(e.kind(), ErrorKind::AlreadyExists),
        }
    }
    assert_eq!(winners.len(), 6);
    assert!(winners.iter().all(|r| r == &winners[0]));
    assert_eq!(root.open().read_result(&winners[0]).unwrap().len(), 64);
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 1);
}

#[test]
fn binary_artifacts_roundtrip_and_verify() {
    let root = Root::new();
    let store = root.open();
    let payload = b"\x89PNG\r\n\x1a\nfake-binary-payload";
    let r1 = store.put_artifact(ID, "sheet-png", payload).unwrap();
    assert_eq!(r1.bytes, payload.len() as u64);
    assert_eq!(store.read_artifact(&r1).unwrap(), payload);
    // Idempotent write with same bytes succeeds; different bytes fails.
    assert_eq!(store.put_artifact(ID, "sheet-png", payload).unwrap(), r1);
    assert_eq!(
        store.put_artifact(ID, "sheet-png", b"different").unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
}
