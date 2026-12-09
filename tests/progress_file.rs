//! File progress counts logical position across buffering, resumption and seeks.

use rich_rust::{Console, renderables::Progress};
use std::fs::File;
use std::io::{self, BufRead, IoSliceMut, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const CONTENTS: &[u8] = include_bytes!("../Cargo.toml");

fn path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")
}

fn progress() -> Progress {
    Progress::new(Console::new().shared())
}

#[test]
fn file_progress_follows_logical_position_through_reads_and_seeks() -> io::Result<()> {
    let progress = progress();
    let mut file = progress.open(path(), "manifest")?;
    let id = file.task_id();
    let state = || progress.task(id).unwrap();
    let size = CONTENTS.len() as u64;
    assert_eq!((state().total, state().completed), (Some(size), 0));
    assert_eq!(file.fill_buf()?[..3], CONTENTS[..3]);
    assert_eq!(state().completed, 0);
    file.consume(3);
    assert_eq!(state().completed, 3);
    let mut line = String::new();
    let bytes = file.read_line(&mut line)?;
    assert_eq!(line.as_bytes(), &CONTENTS[3..3 + bytes]);
    assert_eq!(state().completed, (3 + bytes) as u64);
    assert_eq!(file.seek(SeekFrom::End(-2))?, size - 2);
    let (mut a, mut b) = ([0; 1], [0; 1]);
    let n = file.read_vectored(&mut [IoSliceMut::new(&mut a), IoSliceMut::new(&mut b)])?;
    assert!(n > 0);
    assert_eq!(state().completed, size - 2 + n as u64);
    io::copy(&mut file, &mut io::sink())?;
    assert!(state().finished);
    file.rewind()?;
    assert_eq!(state().completed, 0);
    assert!(!state().finished);
    assert!(file.seek(SeekFrom::Current(-1)).is_err());
    assert_eq!(state().completed, 0);
    let mut bytes = Vec::new();
    file.take(7).read_to_end(&mut bytes)?;
    assert_eq!(bytes, &CONTENTS[..7]);
    assert_eq!(state().completed, 7);
    Ok(())
}

#[test]
fn resumed_file_starts_at_current_offset_and_io_survives_task_removal() -> io::Result<()> {
    let progress = progress();
    let mut file = File::open(path())?;
    file.seek(SeekFrom::Start(5))?;
    let mut reader = progress.track_file(file, "resumed")?;
    let id = reader.task_id();
    assert_eq!(progress.task(id).unwrap().completed, 5);
    reader.get_mut().seek(SeekFrom::Start(8))?;
    assert_eq!(reader.stream_position()?, 8);
    assert_eq!(progress.task(id).unwrap().completed, 8);
    progress.remove_task(id).unwrap();
    let mut tail = Vec::new();
    reader.seek(SeekFrom::End(-6))?;
    reader.read_to_end(&mut tail)?;
    assert_eq!(tail, CONTENTS[CONTENTS.len() - 6..]);
    assert!(reader.tracking_error().is_some());
    Ok(())
}

#[test]
fn file_open_and_directory_errors_leave_no_orphan_tasks() {
    let progress = progress();
    assert!(
        progress
            .open(path().join("missing-file"), "missing")
            .is_err()
    );
    assert!(
        progress
            .open(path().parent().unwrap(), "directory")
            .is_err()
    );
    assert!(progress.tasks().is_empty());
}

#[cfg(unix)]
#[test]
fn nonseekable_pipe_uses_unknown_total_and_counts_only_consumed_bytes() -> io::Result<()> {
    use std::io::Write;
    use std::os::fd::OwnedFd;

    let progress = progress();
    let (rx, mut tx) = io::pipe()?;
    tx.write_all(b"piped\nbytes")?;
    drop(tx);
    let mut reader = progress.track_file(File::from(OwnedFd::from(rx)), "pipe")?;
    let id = reader.task_id();
    let mut line = String::new();
    reader.read_line(&mut line)?;
    assert_eq!(line, "piped\n");
    assert_eq!(progress.task(id).unwrap().total, None);
    assert_eq!(progress.task(id).unwrap().completed, 6);
    assert!(reader.rewind().is_err());
    reader.read_to_string(&mut line)?;
    assert_eq!(line, "piped\nbytes");
    assert_eq!(progress.task(id).unwrap().completed, 11);
    Ok(())
}
