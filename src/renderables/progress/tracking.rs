//! Iterator and byte-counting I/O adapters for shared progress tasks.
//!
//! Task-update failures never replace source items or I/O results. If a task is
//! removed or its count overflows, the adapter records the first tracking error
//! and stops updating that task, while iteration and I/O remain usable.

use super::{Progress, ProgressError, TaskId};
use crate::text::Text;
use std::io::{self, IoSlice, IoSliceMut, Read, Write};
use std::iter::FusedIterator;

struct Tracker {
    progress: Progress,
    task_id: TaskId,
    error: Option<ProgressError>,
}

impl Tracker {
    fn new(progress: Progress, task_id: TaskId) -> Result<Self, ProgressError> {
        progress
            .task(task_id)
            .ok_or(ProgressError::UnknownTask(task_id))?;
        Ok(Self {
            progress,
            task_id,
            error: None,
        })
    }

    fn advance(&mut self, amount: usize) {
        if amount == 0 || self.error.is_some() {
            return;
        }
        self.error = u64::try_from(amount).map_or_else(
            |_| Some(ProgressError::CounterOverflow(self.task_id)),
            |amount| self.progress.advance(self.task_id, amount).err(),
        );
    }

    fn finish_unknown(&mut self) {
        if self.error.is_some() {
            return;
        }
        // Check and update under the same task lock: a concurrently supplied
        // known total must never be filled in with work that did not happen.
        self.error = self
            .progress
            .with_task_mut(self.task_id, |task, now| {
                if task.total.is_none() {
                    task.total = Some(task.completed);
                    task.reconcile_clock(now);
                }
                Ok(())
            })
            .err();
    }
}

impl Progress {
    /// Track items consumed from an iterator in a new task.
    ///
    /// An exact size hint supplies the total; otherwise the total remains
    /// unknown until the iterator is exhausted. Each item is counted when it
    /// is pulled from the source, before the caller processes it. Items skipped
    /// by iterator methods such as `nth` are counted as consumed, too.
    ///
    /// The display is not started automatically. Dropping the iterator early
    /// retains its actual count and never fills in unfinished work.
    ///
    ///     use rich_rust::{Console, renderables::Progress};
    ///
    ///     let progress = Progress::new(Console::new().shared());
    ///     let mut items = progress.track(1..=3, "Processing");
    ///     let task = items.task_id();
    ///     assert_eq!(items.by_ref().sum::<u32>(), 6);
    ///     assert!(items.tracking_error().is_none());
    ///     assert_eq!(progress.task(task).unwrap().completed, 3);
    pub fn track<I>(
        &self,
        iterable: I,
        description: impl Into<Text>,
    ) -> ProgressIterator<I::IntoIter>
    where
        I: IntoIterator,
    {
        let inner = iterable.into_iter();
        let (lower, upper) = inner.size_hint();
        let total = upper
            .filter(|upper| *upper == lower)
            .and_then(|total| u64::try_from(total).ok());
        let task_id = self.add_task(description, total);
        ProgressIterator {
            inner,
            tracker: Tracker {
                progress: self.clone(),
                task_id,
                error: None,
            },
            exhausted: false,
            finalize_unknown_total: true,
        }
    }

    /// Track iteration against an existing task without resetting its state.
    ///
    /// Counts are added atomically, so multiple adapters can share a task.
    /// The existing total and timing configuration are retained. Exhausting
    /// one adapter never finishes a shared task; the caller decides when all
    /// producers have finished and may call [`Progress::finish_task`].
    pub fn track_task<I>(
        &self,
        iterable: I,
        task_id: TaskId,
    ) -> Result<ProgressIterator<I::IntoIter>, ProgressError>
    where
        I: IntoIterator,
    {
        let tracker = Tracker::new(self.clone(), task_id)?;
        Ok(ProgressIterator {
            inner: iterable.into_iter(),
            tracker,
            exhausted: false,
            finalize_unknown_total: false,
        })
    }

    /// Count bytes successfully read into an existing task.
    ///
    /// The task's total, elapsed-time clock, and display lifecycle are unchanged.
    /// Short reads and partial transfers before an error count only the bytes
    /// actually returned. EOF does not finish an unknown-total task: streams
    /// can resume after returning zero bytes. Call [`Progress::finish_task`] when
    /// the overall operation has completed.
    pub fn wrap_read<R: Read>(
        &self,
        reader: R,
        task_id: TaskId,
    ) -> Result<ProgressReader<R>, ProgressError> {
        Ok(ProgressReader {
            inner: reader,
            tracker: Tracker::new(self.clone(), task_id)?,
        })
    }

    /// Count bytes accepted by a writer into an existing task.
    ///
    /// Counts represent bytes accepted by the wrapped writer, which may be
    /// buffered; they do not imply durable storage. Flush errors are returned
    /// unchanged and never add progress. Dropping the adapter or extracting
    /// its writer never marks the task complete.
    pub fn wrap_write<W: Write>(
        &self,
        writer: W,
        task_id: TaskId,
    ) -> Result<ProgressWriter<W>, ProgressError> {
        Ok(ProgressWriter {
            inner: writer,
            tracker: Tracker::new(self.clone(), task_id)?,
        })
    }
}

/// An iterator that reports consumed items to a shared progress task.
///
/// This adapter is fused: after either end returns `None`, neither end is polled
/// again. Counting records consumption, not success of the caller's loop body.
/// Inspect [`Self::tracking_error`] before consuming the adapter if task-update
/// failures matter to the application.
#[must_use = "iterators are lazy and do nothing unless consumed"]
pub struct ProgressIterator<I> {
    inner: I,
    tracker: Tracker,
    exhausted: bool,
    finalize_unknown_total: bool,
}

impl<I> ProgressIterator<I> {
    /// The task receiving this iterator's progress.
    #[must_use]
    pub fn task_id(&self) -> TaskId {
        self.tracker.task_id
    }

    /// The first task-update error, if tracking has stopped.
    #[must_use]
    pub fn tracking_error(&self) -> Option<ProgressError> {
        self.tracker.error
    }

    /// Inspect the underlying iterator.
    #[must_use]
    pub fn get_ref(&self) -> &I {
        &self.inner
    }

    /// Extract the iterator without marking unconsumed work complete.
    #[must_use]
    pub fn into_inner(self) -> I {
        self.inner
    }

    fn record(&mut self, has_item: bool) {
        if has_item {
            self.tracker.advance(1);
        } else {
            self.exhausted = true;
            if self.finalize_unknown_total {
                self.tracker.finish_unknown();
            }
        }
    }
}

impl<I: Iterator> Iterator for ProgressIterator<I> {
    type Item = I::Item;

    fn next(&mut self) -> Option<Self::Item> {
        if self.exhausted {
            return None;
        }
        let item = self.inner.next();
        self.record(item.is_some());
        item
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.exhausted {
            (0, Some(0))
        } else {
            self.inner.size_hint()
        }
    }
}

impl<I: DoubleEndedIterator> DoubleEndedIterator for ProgressIterator<I> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.exhausted {
            return None;
        }
        let item = self.inner.next_back();
        self.record(item.is_some());
        item
    }
}

impl<I: ExactSizeIterator> ExactSizeIterator for ProgressIterator<I> {
    fn len(&self) -> usize {
        if self.exhausted {
            0
        } else {
            self.inner.len()
        }
    }
}

impl<I: Iterator> FusedIterator for ProgressIterator<I> {}

/// A reader that counts actual successful bytes without changing I/O results.
///
/// Convenience methods such as `read_exact` and `read_to_end` use this adapter's
/// `read` method, retaining progress from successful chunks before an error.
/// A tracking failure is available through [`Self::tracking_error`] and never replaces
/// a successful read with an error that could cause data loss on retry.
pub struct ProgressReader<R> {
    inner: R,
    tracker: Tracker,
}

impl<R> ProgressReader<R> {
    /// The task receiving this reader's progress.
    #[must_use]
    pub fn task_id(&self) -> TaskId {
        self.tracker.task_id
    }

    /// The first task-update error, if tracking has stopped.
    #[must_use]
    pub fn tracking_error(&self) -> Option<ProgressError> {
        self.tracker.error
    }

    /// Inspect the wrapped reader.
    #[must_use]
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// Access the reader directly. Reads through this reference are not counted.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// Extract the reader without changing the task's completion state.
    #[must_use]
    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: Read> Read for ProgressReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.tracker.advance(count);
        Ok(count)
    }

    fn read_vectored(&mut self, buffers: &mut [IoSliceMut<'_>]) -> io::Result<usize> {
        let count = self.inner.read_vectored(buffers)?;
        self.tracker.advance(count);
        Ok(count)
    }
}

/// A writer that counts successful bytes without changing I/O results.
///
/// `write_all` routes through this adapter, so a later write error preserves
/// the count of earlier successful partial writes. A tracking failure never
/// turns an accepted write into an error that could duplicate data on retry.
pub struct ProgressWriter<W> {
    inner: W,
    tracker: Tracker,
}

impl<W> ProgressWriter<W> {
    /// The task receiving this writer's progress.
    #[must_use]
    pub fn task_id(&self) -> TaskId {
        self.tracker.task_id
    }

    /// The first task-update error, if tracking has stopped.
    #[must_use]
    pub fn tracking_error(&self) -> Option<ProgressError> {
        self.tracker.error
    }

    /// Inspect the wrapped writer.
    #[must_use]
    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    /// Access the writer directly. Writes through this reference are not counted.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.inner
    }

    /// Extract the writer without flushing or marking the task complete.
    #[must_use]
    pub fn into_inner(self) -> W {
        self.inner
    }
}

impl<W: Write> Write for ProgressWriter<W> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let count = self.inner.write(buffer)?;
        self.tracker.advance(count);
        Ok(count)
    }

    fn write_vectored(&mut self, buffers: &[IoSlice<'_>]) -> io::Result<usize> {
        let count = self.inner.write_vectored(buffers)?;
        self.tracker.advance(count);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Console;
    use crate::renderables::progress::TaskOptions;
    use std::io::Cursor;

    fn progress() -> Progress {
        Progress::new(Console::builder().force_terminal(false).build().shared())
    }

    #[test]
    fn exact_iterator_tracks_both_ends_and_skipped_items() {
        let progress = progress();
        let mut items = progress.track(0..6, "Items");
        let task = items.task_id();
        assert_eq!(progress.task(task).unwrap().total, Some(6));
        assert_eq!(items.len(), 6);
        assert_eq!(items.next(), Some(0));
        assert_eq!(items.next_back(), Some(5));
        assert_eq!(items.nth(1), Some(2));
        assert_eq!(progress.task(task).unwrap().completed, 4);
        assert_eq!(items.len(), 2);
        assert_eq!(items.by_ref().collect::<Vec<_>>(), [3, 4]);
        assert_eq!(items.size_hint(), (0, Some(0)));
        assert!(items.tracking_error().is_none());
        let snapshot = progress.task(task).unwrap();
        assert_eq!(snapshot.completed, 6);
        assert!(snapshot.finished);
    }

    #[test]
    fn unknown_iterator_totals_finish_only_at_exhaustion() {
        let progress = progress();
        let mut items = progress.track((0..6).filter(|value| value % 2 == 0), "Filtered");
        let task = items.task_id();
        assert_eq!(progress.task(task).unwrap().total, None);
        assert_eq!(items.next(), Some(0));
        assert_eq!(items.next(), Some(2));
        assert_eq!(progress.task(task).unwrap().total, None);
        assert_eq!(items.by_ref().collect::<Vec<_>>(), [4]);
        let snapshot = progress.task(task).unwrap();
        assert_eq!(snapshot.completed, 3);
        assert_eq!(snapshot.total, Some(3));
        assert!(snapshot.finished);
    }

    #[test]
    fn extracting_or_dropping_an_iterator_keeps_partial_progress() {
        let progress = progress();
        let mut items = progress.track(10..15, "Partial");
        let task = items.task_id();
        assert_eq!(items.next(), Some(10));
        assert_eq!(items.into_inner().collect::<Vec<_>>(), [11, 12, 13, 14]);
        let snapshot = progress.task(task).unwrap();
        assert_eq!(snapshot.completed, 1);
        assert!(!snapshot.finished);

        let unknown_task;
        {
            let mut unknown = progress.track((0..4).filter(|_| true), "Unknown");
            unknown_task = unknown.task_id();
            assert_eq!(unknown.next(), Some(0));
        }
        let snapshot = progress.task(unknown_task).unwrap();
        assert_eq!(snapshot.completed, 1);
        assert_eq!(snapshot.total, None);
        assert!(!snapshot.finished);
    }

    #[test]
    fn attached_iterator_preserves_known_total_and_existing_count() {
        let progress = progress();
        let task = progress.add_task_with_options(
            "Shared",
            TaskOptions {
                completed: 2,
                total: Some(10),
                start: false,
                ..TaskOptions::default()
            },
        );
        let mut items = progress.track_task([7, 8], task).unwrap();
        assert_eq!(items.by_ref().collect::<Vec<_>>(), [7, 8]);
        let snapshot = progress.task(task).unwrap();
        assert_eq!(snapshot.completed, 4);
        assert_eq!(snapshot.total, Some(10));
        assert!(!snapshot.finished);
        assert!(!snapshot.started);
    }

    #[test]
    fn unknown_iterator_becomes_fused_after_first_exhaustion() {
        let progress = progress();
        let mut calls = 0;
        let source = std::iter::from_fn(move || {
            calls += 1;
            match calls {
                1 => Some(10),
                2 => None,
                _ => Some(20),
            }
        });
        let mut items = progress.track(source, "Non-fused source");
        let task = items.task_id();
        assert_eq!(items.next(), Some(10));
        assert_eq!(items.next(), None);
        assert_eq!(items.next(), None);
        assert_eq!(items.size_hint(), (0, Some(0)));
        let snapshot = progress.task(task).unwrap();
        assert_eq!(snapshot.total, Some(1));
        assert_eq!(snapshot.completed, 1);
    }

    #[test]
    fn panic_in_loop_body_does_not_fabricate_completion() {
        let progress = progress();
        let mut items = progress.track(0..5, "Fallible work");
        let task = items.task_id();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _item = items.next().unwrap();
            panic!("processing failed");
        }));
        assert!(result.is_err());
        let snapshot = progress.task(task).unwrap();
        assert_eq!(snapshot.completed, 1);
        assert!(!snapshot.finished);
    }

    #[test]
    fn iterator_tracking_errors_do_not_swallow_source_items() {
        let progress = progress();
        let mut items = progress.track([3, 4], "Removed");
        let task = items.task_id();
        progress.remove_task(task).unwrap();
        assert_eq!(items.by_ref().collect::<Vec<_>>(), [3, 4]);
        assert_eq!(
            items.tracking_error(),
            Some(ProgressError::UnknownTask(task))
        );

        let overflow = progress.add_task_with_options(
            "Overflow",
            TaskOptions {
                total: None,
                completed: u64::MAX,
                ..TaskOptions::default()
            },
        );
        let mut items = progress.track_task([9], overflow).unwrap();
        assert_eq!(items.next(), Some(9));
        assert_eq!(items.next(), None);
        assert_eq!(
            items.tracking_error(),
            Some(ProgressError::CounterOverflow(overflow))
        );
        let snapshot = progress.task(overflow).unwrap();
        assert_eq!(snapshot.completed, u64::MAX);
        assert_eq!(snapshot.total, None);
    }

    #[test]
    fn read_exact_preserves_bytes_before_unexpected_eof() {
        let progress = progress();
        let task = progress.add_task("Reading", Some(8));
        let mut reader = progress
            .wrap_read(Cursor::new(b"abc".to_vec()), task)
            .unwrap();
        let mut buffer = [0; 8];
        let error = reader.read_exact(&mut buffer).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(&buffer[..3], b"abc");
        assert_eq!(reader.task_id(), task);
        assert_eq!(reader.get_ref().position(), 3);
        assert!(reader.tracking_error().is_none());
        let snapshot = progress.task(task).unwrap();
        assert_eq!(snapshot.completed, 3);
        assert!(!snapshot.finished);
        assert_eq!(reader.into_inner().into_inner(), b"abc");
        assert_eq!(progress.task(task).unwrap().completed, 3);
    }

    struct InterruptedReader {
        calls: usize,
    }

    impl Read for InterruptedReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if buffer.is_empty() {
                return Ok(0);
            }
            self.calls += 1;
            match self.calls {
                1 => {
                    buffer[0] = b'a';
                    Ok(1)
                }
                2 => Err(io::ErrorKind::Interrupted.into()),
                3 => {
                    buffer[0] = b'b';
                    Ok(1)
                }
                _ => Err(io::Error::other("input failed")),
            }
        }
    }

    #[test]
    fn read_to_end_retries_interruptions_and_retains_partial_progress() {
        let progress = progress();
        let task = progress.add_task("Input", None);
        let mut reader = progress
            .wrap_read(InterruptedReader { calls: 0 }, task)
            .unwrap();
        let mut bytes = Vec::new();
        let error = reader.read_to_end(&mut bytes).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(bytes, b"ab");
        let snapshot = progress.task(task).unwrap();
        assert_eq!(snapshot.completed, 2);
        assert_eq!(snapshot.total, None);
        assert!(!snapshot.finished);
    }

    struct LimitedWriter {
        bytes: Vec<u8>,
        limit: usize,
    }

    impl Write for LimitedWriter {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            if buffer.is_empty() {
                return Ok(0);
            }
            let count = buffer.len().min(2).min(self.limit - self.bytes.len());
            if count == 0 {
                return Err(io::Error::other("output failed"));
            }
            self.bytes.extend_from_slice(&buffer[..count]);
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("flush failed"))
        }
    }

    #[test]
    fn write_all_counts_short_writes_before_errors_without_filling_total() {
        let progress = progress();
        let task = progress.add_task("Output", Some(8));
        let mut writer = progress
            .wrap_write(
                LimitedWriter {
                    bytes: Vec::new(),
                    limit: 3,
                },
                task,
            )
            .unwrap();
        let error = writer.write_all(b"abcdefgh").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(writer.get_ref().bytes, b"abc");
        assert_eq!(writer.task_id(), task);
        assert_eq!(progress.task(task).unwrap().completed, 3);
        assert_eq!(writer.flush().unwrap_err().kind(), io::ErrorKind::Other);
        assert_eq!(progress.task(task).unwrap().completed, 3);
        assert!(!progress.task(task).unwrap().finished);
        assert!(writer.tracking_error().is_none());
        assert_eq!(writer.into_inner().bytes, b"abc");
        assert_eq!(progress.task(task).unwrap().completed, 3);
    }

    #[test]
    fn vectored_io_counts_actual_bytes_once() {
        let progress = progress();
        let read_task = progress.add_task("Read", Some(5));
        let mut reader = progress
            .wrap_read(Cursor::new(b"abcde".to_vec()), read_task)
            .unwrap();
        let mut first = [0; 2];
        let mut second = [0; 3];
        let mut buffers = [IoSliceMut::new(&mut first), IoSliceMut::new(&mut second)];
        let count = reader.read_vectored(&mut buffers).unwrap();
        assert_eq!(count, 5);
        assert_eq!(first, *b"ab");
        assert_eq!(second, *b"cde");
        assert_eq!(progress.task(read_task).unwrap().completed, 5);
        assert_eq!(reader.read(&mut []).unwrap(), 0);
        assert_eq!(reader.read(&mut [0]).unwrap(), 0);
        assert_eq!(progress.task(read_task).unwrap().completed, 5);

        let write_task = progress.add_task("Write", Some(5));
        let mut writer = progress.wrap_write(Vec::new(), write_task).unwrap();
        let buffers = [IoSlice::new(b"ab"), IoSlice::new(b"cde")];
        assert_eq!(writer.write_vectored(&buffers).unwrap(), 5);
        assert_eq!(writer.get_ref(), b"abcde");
        writer.flush().unwrap();
        assert_eq!(writer.write(&[]).unwrap(), 0);
        assert_eq!(progress.task(write_task).unwrap().completed, 5);
    }

    #[test]
    fn unknown_reader_stays_open_after_eof_and_empty_buffers() {
        let progress = progress();
        let task = progress.add_task("Stream", None);
        let mut reader = progress
            .wrap_read(Cursor::new(b"a".to_vec()), task)
            .unwrap();
        assert_eq!(reader.read(&mut []).unwrap(), 0);
        let mut bytes = Vec::new();
        assert_eq!(reader.read_to_end(&mut bytes).unwrap(), 1);
        assert_eq!(progress.task(task).unwrap().total, None);
        reader.get_mut().get_mut().push(b'b');
        assert_eq!(reader.read_to_end(&mut bytes).unwrap(), 1);
        assert_eq!(bytes, b"ab");
        assert_eq!(progress.task(task).unwrap().completed, 2);
        assert!(!progress.task(task).unwrap().finished);
    }

    #[test]
    fn runtime_task_removal_never_changes_successful_io_results() {
        let progress = progress();
        let task = progress.add_task("Removed read", Some(3));
        let mut reader = progress.wrap_read(Cursor::new(b"abc"), task).unwrap();
        progress.remove_task(task).unwrap();
        let mut bytes = Vec::new();
        assert_eq!(reader.read_to_end(&mut bytes).unwrap(), 3);
        assert_eq!(bytes, b"abc");
        assert_eq!(
            reader.tracking_error(),
            Some(ProgressError::UnknownTask(task))
        );

        let task = progress.add_task("Removed write", Some(3));
        let mut writer = progress.wrap_write(Vec::new(), task).unwrap();
        progress.remove_task(task).unwrap();
        writer.write_all(b"abc").unwrap();
        assert_eq!(writer.get_ref(), b"abc");
        assert_eq!(
            writer.tracking_error(),
            Some(ProgressError::UnknownTask(task))
        );
        writer.write_all(b"def").unwrap();
        assert_eq!(writer.into_inner(), b"abcdef");
    }

    #[test]
    fn constructors_reject_missing_tasks_before_work_starts() {
        let progress = progress();
        let task = progress.add_task("Removed", None);
        progress.remove_task(task).unwrap();
        assert_eq!(
            progress.track_task(0..3, task).err(),
            Some(ProgressError::UnknownTask(task))
        );
        assert_eq!(
            progress.wrap_read(Cursor::new(b"abc"), task).err(),
            Some(ProgressError::UnknownTask(task))
        );
        assert_eq!(
            progress.wrap_write(Vec::new(), task).err(),
            Some(ProgressError::UnknownTask(task))
        );
    }


    #[test]
    fn exhausting_one_attached_iterator_does_not_finish_other_producers() {
        let progress = progress();
        let task = progress.add_task("Shared unknown", None);
        let mut first = progress.track_task([1], task).unwrap();
        let mut second = progress.track_task([2, 3], task).unwrap();
        assert_eq!(first.by_ref().collect::<Vec<_>>(), [1]);
        assert_eq!(progress.task(task).unwrap().total, None);
        assert!(!progress.task(task).unwrap().finished);
        assert_eq!(second.by_ref().collect::<Vec<_>>(), [2, 3]);
        let snapshot = progress.task(task).unwrap();
        assert_eq!(snapshot.completed, 3);
        assert_eq!(snapshot.total, None);
        progress.finish_task(task).unwrap();
        assert_eq!(progress.task(task).unwrap().total, Some(3));
    }

    #[test]
    fn write_zero_is_preserved_without_advancing_progress() {
        let progress = progress();
        let task = progress.add_task("Full buffer", Some(3));
        let mut storage = [0; 1];
        let mut writer = progress.wrap_write(&mut storage[..], task).unwrap();
        assert_eq!(
            writer.write_all(b"abc").unwrap_err().kind(),
            io::ErrorKind::WriteZero
        );
        assert_eq!(progress.task(task).unwrap().completed, 1);
        assert!(!progress.task(task).unwrap().finished);
        assert!(writer.tracking_error().is_none());
        assert_eq!(writer.into_inner().len(), 0);
        assert_eq!(storage, *b"a");
    }

    #[test]
    fn counter_overflow_does_not_turn_successful_io_into_an_error() {
        let progress = progress();
        let task = progress.add_task_with_options(
            "Full counter",
            TaskOptions {
                total: None,
                completed: u64::MAX,
                ..TaskOptions::default()
            },
        );
        let mut writer = progress.wrap_write(Vec::new(), task).unwrap();
        writer.write_all(b"abc").unwrap();
        assert_eq!(writer.get_ref(), b"abc");
        assert_eq!(
            writer.tracking_error(),
            Some(ProgressError::CounterOverflow(task))
        );
        let mut reader = progress.wrap_read(Cursor::new(b"def"), task).unwrap();
        let mut buffer = [0; 3];
        reader.read_exact(&mut buffer).unwrap();
        assert_eq!(buffer, *b"def");
        assert_eq!(
            reader.tracking_error(),
            Some(ProgressError::CounterOverflow(task))
        );
        assert_eq!(progress.task(task).unwrap().completed, u64::MAX);
    }

    #[test]
    fn independent_writers_share_atomic_task_updates() {
        let progress = progress();
        let task = progress.add_task("Workers", Some(4096));
        std::thread::scope(|scope| {
            for _ in 0..4 {
                let progress = &progress;
                scope.spawn(move || {
                    let mut writer = progress.wrap_write(Vec::new(), task).unwrap();
                    for _ in 0..64 {
                        writer.write_all(&[b'x'; 16]).unwrap();
                    }
                    assert!(writer.tracking_error().is_none());
                    assert_eq!(writer.into_inner().len(), 1024);
                });
            }
        });
        let snapshot = progress.task(task).unwrap();
        assert_eq!(snapshot.completed, 4096);
        assert!(snapshot.finished);
    }

    #[test]
    fn adapters_follow_the_inner_types_thread_safety() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ProgressIterator<std::ops::Range<u64>>>();
        assert_send_sync::<ProgressReader<Cursor<Vec<u8>>>>();
        assert_send_sync::<ProgressWriter<Vec<u8>>>();
    }
}
