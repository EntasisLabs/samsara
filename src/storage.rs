//! Private local CI storage. See docs/STORAGE.md for trust and retention rules.
use crate::contract::{ArtifactReference, LogReference};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, open, openat, renameat, statat, unlinkat};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Error, ErrorKind, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path},
};

const DIR: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const STAGE: &str = ".ci-stage";
const MAX_ENTRIES: usize = 16384;

#[derive(Clone, Copy)]
pub struct Quota {
    pub max_entries: usize,
    pub max_payload: usize,
    /// Total encoded bytes, including headers.
    pub max_bytes: u64,
}

#[derive(Clone, Copy)]
pub struct Attempt<'a> {
    pub run_id: &'a str,
    pub job_id: &'a str,
    pub attempt: u32,
}

fn invalid(message: &str) -> Error {
    Error::new(ErrorKind::InvalidInput, message.to_owned())
}
fn corrupt() -> Error {
    Error::new(ErrorKind::InvalidData, "invalid CI record")
}
fn label(s: &str) -> bool {
    !matches!(s, "" | "." | "..")
        && s.len() <= 128
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}
impl Attempt<'_> {
    fn key(self, kind: &str, name: &str) -> io::Result<String> {
        if self.attempt == 0 || ![self.run_id, self.job_id, name].into_iter().all(label) {
            return Err(invalid("invalid artifact identity"));
        }
        Ok(format!(
            "v1/{}/{}/{}/{kind}/{name}",
            self.run_id, self.job_id, self.attempt
        ))
    }
}

/// Opaque, versioned identity. No command or repository strings on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheKey(String);
impl CacheKey {
    pub fn new(
        repository: &str,
        trust: &str,
        toolchain: &str,
        inputs_sha256: &str,
        argv: &[&str],
    ) -> io::Result<Self> {
        if argv.is_empty()
            || argv.len() > 256
            || argv[0].trim().is_empty()
            || inputs_sha256.len() != 64
            || !crate::validation::full_revision(inputs_sha256)
        {
            return Err(invalid("invalid command or input digest"));
        }
        let fields = [repository, trust, toolchain, inputs_sha256];
        let mut h = Sha256::new();
        h.update(b"ci-cache-v1");
        for (i, s) in fields.into_iter().chain(argv.iter().copied()).enumerate() {
            if s.len() > 4096 || s.contains('\0') || (i < 4 && s.trim().is_empty()) {
                return Err(invalid("invalid cache field"));
            }
            h.update((s.len() as u64).to_be_bytes());
            h.update(s.as_bytes());
        }
        Ok(Self(format!("cache-v1/{:x}", h.finalize())))
    }
}
fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

// The checksum covers identity and truncation too, not just the payload.
fn checksum(key: &str, truncated: bool, data: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(key.as_bytes())
        .chain_update([u8::from(truncated)])
        .chain_update(data)
        .finalize()
        .into()
}
struct Record {
    truncated: bool,
    data: Vec<u8>,
}

pub struct Store {
    root: File,
    artifacts: Quota,
    cache: Quota,
}
impl Store {
    /// Existing private, owner-only absolute directory. No symlink components.
    pub fn open(root: &Path, artifacts: Quota, cache: Quota) -> io::Result<Self> {
        for q in [artifacts, cache] {
            if !(1..=MAX_ENTRIES).contains(&q.max_entries)
                || !(1..=64 * 1024 * 1024).contains(&q.max_payload)
                || q.max_bytes == 0
            {
                return Err(invalid("invalid storage quota"));
            }
        }
        if !root.is_absolute() {
            return Err(invalid("absolute storage root required"));
        }
        let mut dir = File::from(open("/", DIR, Mode::empty())?);
        for part in root.components() {
            match part {
                Component::RootDir => (),
                Component::Normal(s) => dir = File::from(openat(&dir, s, DIR, Mode::empty())?),
                _ => return Err(invalid("invalid root component")),
            }
        }
        let meta = dir.metadata()?;
        if meta.mode() & 0o077 != 0 || meta.uid() != rustix::process::geteuid().as_raw() {
            return Err(invalid("storage requires private owner-only directory"));
        }
        Ok(Self {
            root: dir,
            artifacts,
            cache,
        })
    }
    // Independent open file description for each transaction, including across threads.
    fn lock(&self) -> io::Result<File> {
        let dir = File::from(openat(&self.root, ".", DIR, Mode::empty())?);
        dir.lock()?;
        match unlinkat(&dir, STAGE, AtFlags::empty()) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => (),
            Err(e) => return Err(e.into()),
        }
        Ok(dir)
    }
    pub fn put_result(
        &self,
        id: Attempt<'_>,
        name: &str,
        data: &[u8],
    ) -> io::Result<ArtifactReference> {
        let path = id.key("result", name)?;
        self.publish(&path, data, false, false)?;
        Ok(ArtifactReference {
            path,
            sha256: digest(data),
            bytes: data.len() as u64,
        })
    }
    pub fn read_result(&self, r: &ArtifactReference) -> io::Result<Vec<u8>> {
        self.verify(&r.path, &r.sha256, r.bytes, "result", false)
    }
    pub fn put_artifact(
        &self,
        id: Attempt<'_>,
        name: &str,
        data: &[u8],
    ) -> io::Result<ArtifactReference> {
        let path = id.key("artifact", name)?;
        self.publish(&path, data, false, false)?;
        Ok(ArtifactReference {
            path,
            sha256: digest(data),
            bytes: data.len() as u64,
        })
    }
    pub fn read_artifact(&self, r: &ArtifactReference) -> io::Result<Vec<u8>> {
        self.verify(&r.path, &r.sha256, r.bytes, "artifact", false)
    }
    /// Pass the remaining combined step budget. Only the retained prefix is stored.
    pub fn put_log(
        &self,
        id: Attempt<'_>,
        name: &str,
        data: &[u8],
        remaining: usize,
    ) -> io::Result<LogReference> {
        let uri = id.key("log", name)?;
        let kept = &data[..data.len().min(remaining).min(self.artifacts.max_payload)];
        self.publish(&uri, kept, false, kept.len() != data.len())?;
        Ok(LogReference {
            uri,
            sha256: digest(kept),
            bytes: kept.len() as u64,
            truncated: kept.len() != data.len(),
        })
    }
    pub fn read_log(&self, r: &LogReference) -> io::Result<Vec<u8>> {
        self.verify(&r.uri, &r.sha256, r.bytes, "log", r.truncated)
    }
    fn verify(
        &self,
        key: &str,
        sha: &str,
        bytes: u64,
        kind: &str,
        truncated: bool,
    ) -> io::Result<Vec<u8>> {
        if key.len() > 512 || key.split('/').nth(4) != Some(kind) || !key.split('/').all(label) {
            return Err(invalid("invalid reference"));
        }
        let record = load(&self.lock()?, &filename(key, false), key, self.artifacts)?;
        let data = record.data;
        if record.truncated != truncated || data.len() as u64 != bytes || digest(&data) != sha {
            return Err(corrupt());
        }
        Ok(data)
    }
    pub fn cache_put(&self, key: &CacheKey, data: &[u8]) -> io::Result<()> {
        self.publish(&key.0, data, true, false)
    }
    /// Verified data only, never a check outcome. Corrupt entries are discarded.
    pub fn cache_get(&self, key: &CacheKey) -> io::Result<Option<Vec<u8>>> {
        let dir = self.lock()?;
        Ok(lookup(&dir, &filename(&key.0, true), &key.0, self.cache, true)?.map(|r| r.data))
    }
    fn publish(&self, key: &str, data: &[u8], cache: bool, truncated: bool) -> io::Result<()> {
        let q = if cache { self.cache } else { self.artifacts };
        let size = (key.len() + 1 + 32) as u64 + data.len() as u64;
        if data.len() > q.max_payload || size > q.max_bytes {
            return Err(invalid("record exceeds quota"));
        }
        let dir = self.lock()?;
        let name = filename(key, cache);
        if let Some(old) = lookup(&dir, &name, key, q, cache)? {
            if old.data != data || old.truncated != truncated {
                return Err(Error::new(ErrorKind::AlreadyExists, "conflicting replay"));
            }
            return dir.sync_all();
        }
        let mut stage = File::from(openat(
            &dir,
            STAGE,
            OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?);
        let result = (|| -> io::Result<()> {
            stage.write_all(key.as_bytes())?;
            stage.write_all(&[u8::from(truncated)])?;
            stage.write_all(&checksum(key, truncated, data))?;
            stage.write_all(data)?;
            stage.sync_all()?;
            make_room(&dir, &name[..2], q, size)?;
            renameat(&dir, STAGE, &dir, name.as_str())?;
            dir.sync_all()
        })();
        if result.is_err() {
            let _ = unlinkat(&dir, STAGE, AtFlags::empty());
        }
        result
    }
}
fn filename(key: &str, cache: bool) -> String {
    format!(
        "{}-{}",
        if cache { 'c' } else { 'a' },
        digest(key.as_bytes())
    )
}
fn lookup(dir: &File, name: &str, key: &str, q: Quota, cache: bool) -> io::Result<Option<Record>> {
    match load(dir, name, key, q) {
        Ok(data) => Ok(Some(data)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) if cache && e.kind() == ErrorKind::InvalidData => {
            unlinkat(dir, name, AtFlags::empty())?;
            dir.sync_all()?;
            Ok(None)
        }
        Err(e) => Err(e),
    }
}
fn regular(dir: &File, name: &str) -> io::Result<rustix::fs::Stat> {
    let s = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if FileType::from_raw_mode(s.st_mode) != FileType::RegularFile || s.st_nlink != 1 {
        return Err(corrupt());
    }
    Ok(s)
}
fn load(dir: &File, name: &str, key: &str, q: Quota) -> io::Result<Record> {
    regular(dir, name)?;
    let mut file = File::from(openat(
        dir,
        name,
        OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let meta = file.metadata()?;
    let header = key.len() + 1 + 32;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.len() > q.max_bytes
        || meta.len() > (header + q.max_payload) as u64
        || meta.len() < header as u64
    {
        return Err(corrupt());
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    (&mut file).take(meta.len() + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 != meta.len()
        || !buf.starts_with(key.as_bytes())
        || buf[key.len()] > 1
        || buf[key.len() + 1..header] != checksum(key, buf[key.len()] == 1, &buf[header..])
    {
        return Err(corrupt());
    }
    let truncated = buf[key.len()] == 1;
    buf.drain(..header);
    Ok(Record {
        truncated,
        data: buf,
    })
}
// Oldest publication first. Bound scan memory even if the directory was polluted.
fn make_room(dir: &File, prefix: &str, q: Quota, incoming: u64) -> io::Result<()> {
    let mut entries = Vec::new();
    let mut bytes = u128::from(incoming);
    for (i, entry) in Dir::read_from(dir)?.enumerate() {
        if i >= 2 * MAX_ENTRIES + 3 {
            return Err(corrupt());
        }
        let entry = entry?;
        let name = entry.file_name().to_str().map_err(|_| corrupt())?;
        if !name.starts_with(prefix) {
            continue;
        }
        if name.len() != 66 || !crate::validation::full_revision(&name[2..]) {
            return Err(corrupt());
        }
        let s = regular(dir, name)?;
        let size = u128::try_from(s.st_size).map_err(|_| corrupt())?;
        bytes += size;
        entries.push((s.st_mtime, s.st_mtime_nsec, name.to_owned(), size));
    }
    entries.sort_unstable();
    let mut count = entries.len();
    for (_, _, name, size) in entries {
        if count < q.max_entries && bytes <= q.max_bytes.into() {
            break;
        }
        unlinkat(dir, name.as_str(), AtFlags::empty())?;
        bytes -= size;
        count -= 1;
    }
    Ok(())
}
