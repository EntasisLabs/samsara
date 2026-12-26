//! Only the parent writes the compatibility log. Never reopen it for publication.
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};

pub(super) const LOG_PREFIX: usize = 1 << 20;
const LIMIT: usize = 16 << 20;
pub(super) struct Capture {
    reader: io::PipeReader,
    file: File,
    written: usize,
    pub(super) bytes: Vec<u8>,
}
impl Capture {
    pub(super) fn open(path: &Path) -> io::Result<(Self, io::PipeWriter)> {
        let (reader, writer) = io::pipe()?;
        fcntl_setfl(&reader, fcntl_getfl(&reader)? | OFlags::NONBLOCK)?;
        Ok((
            Self {
                reader,
                file: File::create_new(path)?,
                written: 0,
                bytes: Vec::with_capacity(LOG_PREFIX + 1),
            },
            writer,
        ))
    }

    // Drain after try_wait to include output written immediately before exit.
    // Never wait for EOF from a descendant. One extra byte proves overflow.
    pub(super) fn overflow(&mut self) -> io::Result<bool> {
        let mut buf = [0; 16384];
        loop {
            match self.reader.read(&mut buf) {
                Ok(0) => return Ok(false),
                Ok(n) => {
                    let keep = n.min(LIMIT - self.written);
                    self.file.write_all(&buf[..keep])?;
                    self.written += keep;
                    let retain = n.min(LOG_PREFIX + 1 - self.bytes.len());
                    self.bytes.extend_from_slice(&buf[..retain]);
                    if keep < n {
                        return Ok(true);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

#[test]
fn combined_capture_bounds_disk_and_retains_truncation_witness() -> io::Result<()> {
    let path = std::env::temp_dir().join(format!("graph-capture-{}", std::process::id()));
    let (mut capture, mut writer) = Capture::open(&path)?;
    std::fs::remove_file(path)?;
    assert!(!capture.overflow()?);
    for _ in 0..LIMIT / 4096 {
        writer.write_all(&[0xff; 4096])?;
        assert!(!capture.overflow()?);
    }
    writer.write_all(b"extra")?;
    assert!(capture.overflow()?);
    assert_eq!(capture.bytes, vec![0xff; LOG_PREFIX + 1]);
    assert_eq!(capture.file.metadata()?.len(), LIMIT as u64);
    Ok(())
}
