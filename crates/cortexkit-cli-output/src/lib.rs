//! Printing for command-line programs whose reader may stop early.
//!
//! `println!` panics when its reader is gone, as in `command | head -1`. For a report that is
//! wrong: the reader has all it wanted. For a result that must arrive, dropping it quietly would
//! be wrong instead. So there are two ways to print, and the caller says which one it means:
//!
//! - [`outln!`], [`out!`] and [`Report`] for reports, lists for a person, help and `--version`.
//!   When the reader is gone, the rest is dropped, and the command goes on to its own end with its
//!   own exit code. It isn't ended on the spot, because it may still have something to finish.
//! - [`write_all`] for a document that another program needs, and for anything the command acts on
//!   once it was read. Here a reader that is gone is an error.
//!
//! Don't print a question to the person or a secret with either of them.

use std::fmt::Arguments;
use std::io::{self, ErrorKind, Write};
use std::sync::atomic::{AtomicBool, Ordering};

static CLOSED: AtomicBool = AtomicBool::new(false);

/// Runs the example in the README.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

/// `println!` for a report: the rest is dropped when the reader is gone.
#[macro_export]
macro_rules! outln {
    () => { $crate::print_report(::core::format_args!("\n")) };
    ($($arg:tt)*) => {
        $crate::print_report(::core::format_args!("{}\n", ::core::format_args!($($arg)*)))
    };
}

/// `print!` for a report: the rest is dropped when the reader is gone.
#[macro_export]
macro_rules! out {
    ($($arg:tt)*) => { $crate::print_report(::core::format_args!($($arg)*)) };
}

/// `eprintln!` that never panics. What can't be written to stderr is dropped, because there is
/// no other place to say it.
#[macro_export]
macro_rules! errln {
    () => { $crate::print_note(::core::format_args!("\n")) };
    ($($arg:tt)*) => {
        $crate::print_note(::core::format_args!("{}\n", ::core::format_args!($($arg)*)))
    };
}

/// Whether a report found its reader gone. A command that follows something, or that still has
/// long work ahead for the report alone, can stop then.
pub fn is_closed() -> bool {
    CLOSED.load(Ordering::Relaxed)
}

/// Write all of `bytes` to stdout and flush it. Only `Ok` means that everything has left this
/// program; whether the reader used it is something else.
///
/// # Errors
/// Every error, a closed pipe included.
pub fn write_all(bytes: &[u8]) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(bytes)?;
    stdout.flush()
}

/// Gives a writer the behaviour of [`outln!`]: once its reader is gone, everything is taken and
/// dropped. All other errors reach the caller.
#[derive(Debug)]
pub struct Report<W> {
    writer: W,
    closed: bool,
}

impl<W: Write> Report<W> {
    /// Wrap the writer of a report.
    pub fn new(writer: W) -> Self {
        Self {
            writer,
            closed: false,
        }
    }

    /// Whether this writer's reader is gone.
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// The writer.
    pub fn into_inner(self) -> W {
        self.writer
    }

    fn or_closed<T>(&mut self, result: io::Result<T>, dropped: T) -> io::Result<T> {
        match result {
            Err(error) if error.kind() == ErrorKind::BrokenPipe => {
                self.closed = true;
                Ok(dropped)
            }
            other => other,
        }
    }
}

impl<W: Write> Write for Report<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.closed {
            return Ok(bytes.len());
        }
        let result = self.writer.write(bytes);
        self.or_closed(result, bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.closed {
            return Ok(());
        }
        let result = self.writer.flush();
        self.or_closed(result, ())
    }
}

#[doc(hidden)]
pub fn print_report(text: Arguments<'_>) {
    if is_closed() {
        return;
    }
    let mut report = Report::new(io::stdout().lock());
    let result = report.write_fmt(text);
    if report.is_closed() {
        CLOSED.store(true, Ordering::Relaxed);
    }
    if let Err(error) = result {
        // Give the lock back first: ending the process flushes stdout.
        drop(report);
        print_note(format_args!("The output could not be written: {error}\n"));
        std::process::exit(1);
    }
}

#[doc(hidden)]
pub fn print_note(text: Arguments<'_>) {
    let _ = io::stderr().lock().write_fmt(text);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Takes `room` bytes, then answers with an error of this kind.
    struct Limited {
        room: usize,
        then: ErrorKind,
        taken: Vec<u8>,
        calls: usize,
    }

    impl Limited {
        fn new(room: usize, then: ErrorKind) -> Self {
            Self {
                room,
                then,
                taken: Vec::new(),
                calls: 0,
            }
        }
    }

    impl Write for Limited {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.calls += 1;
            let taken = bytes.len().min(self.room);
            if taken == 0 {
                return Err(self.then.into());
            }
            self.room -= taken;
            self.taken.extend_from_slice(&bytes[..taken]);
            Ok(taken)
        }

        fn flush(&mut self) -> io::Result<()> {
            if self.room == 0 {
                return Err(self.then.into());
            }
            Ok(())
        }
    }

    #[test]
    fn a_report_goes_on_without_its_reader() {
        let mut report = Report::new(Limited::new(5, ErrorKind::BrokenPipe));
        writeln!(report, "one").unwrap();
        assert!(!report.is_closed());
        writeln!(report, "two").unwrap();
        assert!(report.is_closed());
        let calls = report.writer.calls;
        writeln!(report, "three").unwrap();
        report.flush().unwrap();
        let writer = report.into_inner();
        assert_eq!(writer.taken, b"one\nt");
        assert_eq!(writer.calls, calls, "nothing is tried after that");
    }

    #[test]
    fn a_reader_that_is_gone_can_show_first_at_the_flush() {
        let mut report = Report::new(Limited::new(4, ErrorKind::BrokenPipe));
        writeln!(report, "one").unwrap();
        report.flush().unwrap();
        assert!(report.is_closed());
    }

    #[test]
    fn a_full_disk_is_an_error_of_the_report() {
        let mut report = Report::new(Limited::new(0, ErrorKind::StorageFull));
        let error = writeln!(report, "one").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::StorageFull);
        assert!(!report.is_closed());
    }
}
