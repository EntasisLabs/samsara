//! No archive attributes, checkout filters or local edits in the build inputs.
//! Support ordinary UTF-8 file trees only. Trust Git metadata and operator paths.
use anyhow::{Context, Result, ensure};
use rust_ci_engine::onboarding::PinnedWorkflow;
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Component, Path},
    process::{Command, Stdio},
};

fn git(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(root)
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .args([
            "--git-dir=.git",
            "--work-tree=.",
            "--no-replace-objects",
            "-c",
            "core.fsmonitor=false",
        ]);
    cmd
}

pub(super) fn verify(pin: &PinnedWorkflow<'_>, dest: Option<&Path>) -> Result<()> {
    let root = pin.root();
    let query = |args: &[&str]| -> Result<String> {
        let out = git(root).args(args).stdin(Stdio::null()).output()?;
        ensure!(out.status.success(), "git {} failed", args[0]);
        Ok(String::from_utf8(out.stdout)?)
    };
    ensure!(
        query(&["for-each-ref", "refs/replace/"])?.is_empty(),
        "replacement refs"
    );
    ensure!(
        query(&["rev-parse", "HEAD"])?.trim() == pin.commit(),
        "revision drift"
    );
    ensure!(
        query(&[
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
            "--ignored",
            "--ignore-submodules=none"
        ])?
        .is_empty(),
        "dirty checkout"
    );
    let tree = query(&["ls-tree", "-rz", pin.commit()])?;
    let mut batch = git(root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let result = (|| -> Result<()> {
        let mut input = batch.stdin.take().unwrap();
        let mut output = BufReader::new(batch.stdout.take().unwrap());
        for entry in tree.split_terminator('\0') {
            let (header, name) = entry.split_once('\t').context("tree entry")?;
            let mut fields = header.split_whitespace();
            let mode = match fields.next() {
                Some("100644") => 0o644,
                Some("100755") => 0o755,
                _ => anyhow::bail!("unsupported tree mode: {name}"),
            };
            ensure!(
                fields.next() == Some("blob")
                    && Path::new(name)
                        .components()
                        .all(|c| matches!(c, Component::Normal(_))),
                "unsafe tree entry"
            );
            let oid = fields.next().context("missing blob")?;
            writeln!(input, "{oid}")?;
            let mut line = String::new();
            output.read_line(&mut line)?;
            let size: u64 = line
                .trim()
                .strip_prefix(&format!("{oid} blob "))
                .context("bad blob")?
                .parse()?;
            let path = root.join(name);
            let meta = path.symlink_metadata()?;
            ensure!(
                meta.is_file()
                    && meta.len() == size
                    && meta.permissions().mode() & 0o100 == mode & 0o100,
                "dirty file: {name}"
            );
            let local = File::open(path)?;
            let target = dest
                .map(|d| -> Result<File> {
                    let path = d.join(name);
                    fs::create_dir_all(path.parent().unwrap())?;
                    let file = File::create_new(path)?;
                    file.set_permissions(fs::Permissions::from_mode(mode))?;
                    Ok(file)
                })
                .transpose()?;
            compare(&mut output, local, target, size)
                .with_context(|| format!("dirty file: {name}"))?;
            let mut end = [0];
            output.read_exact(&mut end)?;
            ensure!(end[0] == b'\n', "bad batch framing");
        }
        Ok(())
    })();
    let status = batch.wait()?;
    result?;
    ensure!(status.success(), "git cat-file failed");
    Ok(())
}

fn compare(
    blob: &mut impl Read,
    mut local: File,
    mut target: Option<File>,
    mut left: u64,
) -> Result<()> {
    let mut expected = [0; 16384];
    let mut actual = [0; 16384];
    while left > 0 {
        let n = left.min(expected.len() as u64) as usize;
        blob.read_exact(&mut expected[..n])?;
        local.read_exact(&mut actual[..n])?;
        ensure!(actual[..n] == expected[..n], "blob mismatch");
        if let Some(file) = &mut target {
            file.write_all(&expected[..n])?;
        }
        left -= n as u64;
    }
    Ok(())
}
