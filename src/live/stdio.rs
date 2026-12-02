//! Platform ownership for process-wide Live output redirection.
//!
//! A saved Unix descriptor must be closed after restoring its standard stream.
//! Keeping it in an ordinary `File` also closes it when installation fails.

#[cfg(not(unix))]
pub(super) use stdio_override::{StderrOverride, StdoutOverride};

#[cfg(unix)]
pub(super) use unix::{StderrOverride, StdoutOverride};

#[cfg(unix)]
mod unix {
    use std::fs::File;
    use std::io::{self, IoSlice, Write};
    use std::os::fd::{AsFd, BorrowedFd};

    use os_pipe::PipeWriter;
    use rustix::io::{Errno, FdFlags, fcntl_dupfd_cloexec, fcntl_getfd, fcntl_setfd};

    pub(crate) type StdoutOverride = OutputOverride<true>;
    pub(crate) type StderrOverride = OutputOverride<false>;

    /// Writes bypass the capture pipe and reach the saved original stream.
    /// Live's process-wide lease prevents overlapping installations.
    pub(crate) struct OutputOverride<const STDOUT: bool> {
        original: File,
        original_flags: FdFlags,
        restored: bool,
    }

    impl<const STDOUT: bool> OutputOverride<STDOUT> {
        pub(crate) fn from_io(writer: PipeWriter) -> io::Result<Self> {
            // Hold the standard writer lock while flushing and replacing its
            // descriptor so buffered Rust output cannot cross this transition.
            if STDOUT {
                let mut stdout = io::stdout().lock();
                stdout.flush()?;
                Self::install(writer, stdout.as_fd())
            } else {
                let mut stderr = io::stderr().lock();
                stderr.flush()?;
                Self::install(writer, stderr.as_fd())
            }
        }

        fn install(writer: PipeWriter, original: BorrowedFd<'_>) -> io::Result<Self> {
            let original_flags = fcntl_getfd(original)?;
            // Reserve only non-stdio descriptor numbers and do not let child
            // processes inherit the saved terminal handle.
            let original = File::from(fcntl_dupfd_cloexec(original, 3)?);
            Self::replace(&writer)?;
            // The standard descriptor now owns the pipe reference. `writer`
            // closes here, and `original` closes after restoration in Drop.
            drop(writer);
            Ok(Self {
                original,
                original_flags,
                restored: false,
            })
        }

        fn replace(fd: &impl AsFd) -> io::Result<()> {
            loop {
                let result = if STDOUT {
                    rustix::stdio::dup2_stdout(fd)
                } else {
                    rustix::stdio::dup2_stderr(fd)
                };
                match result {
                    Err(Errno::INTR) => {}
                    result => return result.map_err(io::Error::from),
                }
            }
        }

        pub(crate) fn restore(&mut self) -> io::Result<()> {
            if self.restored {
                return Ok(());
            }
            // Normal teardown leaves readers running until buffered Rust
            // output has been flushed and both descriptors are restored.
            if STDOUT {
                let mut stdout = io::stdout().lock();
                let flushed = stdout.flush();
                let restored = self.restore_descriptor(stdout.as_fd());
                flushed.and(restored)
            } else {
                let mut stderr = io::stderr().lock();
                let flushed = stderr.flush();
                let restored = self.restore_descriptor(stderr.as_fd());
                flushed.and(restored)
            }
        }

        fn restore_descriptor(&mut self, stream: impl AsFd) -> io::Result<()> {
            if self.restored {
                return Ok(());
            }
            Self::replace(&self.original)?;
            // dup2 clears close-on-exec on the destination. Retain the
            // standard descriptor's flags from before the capture.
            fcntl_setfd(stream, self.original_flags)?;
            self.restored = true;
            Ok(())
        }
    }

    impl<const STDOUT: bool> Write for OutputOverride<STDOUT> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.original.write(buf)
        }

        fn write_vectored(&mut self, bufs: &[IoSlice<'_>]) -> io::Result<usize> {
            self.original.write_vectored(bufs)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.original.flush()
        }
    }

    impl<const STDOUT: bool> Drop for OutputOverride<STDOUT> {
        fn drop(&mut self) {
            // A failed installation may have no reader to unblock a writer
            // holding the standard-stream lock. Restore atomically without
            // acquiring that lock; normal teardown already flushed explicitly.
            if STDOUT {
                let _ = self.restore_descriptor(rustix::stdio::stdout());
            } else {
                let _ = self.restore_descriptor(rustix::stdio::stderr());
            }
            // `original` is an owned File, so dropping this guard closes the
            // saved copy without closing the restored standard descriptor.
        }
    }
}
