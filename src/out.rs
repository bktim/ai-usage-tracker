//! Writing to stdout and stderr without panicking when the reader is gone
//! (`aiu --all | head -1`) or the disk is full.
//!
//! `println!` and `eprintln!` panic on any write error, a closed pipe included because Rust
//! ignores `SIGPIPE`. It stays ignored: restoring it would also let sockets and helper
//! processes kill aiu, menu-bar app included.

use std::fmt::Arguments;
use std::io::{ErrorKind, Write};
use std::sync::atomic::{AtomicBool, Ordering};

/// Whether writing to stdout failed for another reason than a closed pipe.
static FAILED: AtomicBool = AtomicBool::new(false);

/// `println!`, except that it never panics; see [`print`].
macro_rules! outln {
    ($($arg:tt)*) => {
        $crate::out::print(format_args!("{}\n", format_args!($($arg)*)))
    };
}
pub(crate) use outln;

/// `eprintln!`, except that errors are ignored: there is nowhere left to report them.
macro_rules! errln {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}
pub(crate) use errln;

/// Prints to stdout and returns whether the text was written. A closed pipe is a normal end
/// of output. The first other error is reported on stderr and makes [`failed`] true; the
/// caller carries on, so `--uninstall` finishes even if its report can't be written.
pub fn print(text: Arguments) -> bool {
    match write(&mut std::io::stdout().lock(), text) {
        Ok(()) => true,
        Err(e) => {
            if e.kind() != ErrorKind::BrokenPipe && !FAILED.swap(true, Ordering::Relaxed) {
                errln!("aiu: can't write the output: {e}");
            }
            false
        }
    }
}

/// Whether some output was lost, other than by its reader closing the pipe.
pub fn failed() -> bool {
    FAILED.load(Ordering::Relaxed)
}

fn write(to: &mut impl Write, text: Arguments) -> std::io::Result<()> {
    to.write_fmt(text)?;
    to.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_pipe_is_told_apart() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        drop(reader);
        let err = write(&mut writer, format_args!("text")).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::BrokenPipe);
    }

    #[test]
    fn text_arrives_and_other_errors_are_reported() {
        let mut buf = Vec::new();
        write(&mut buf, format_args!("{}\n", 1)).unwrap();
        assert_eq!(buf, b"1\n");

        let mut full: &mut [u8] = &mut [];
        assert!(write(&mut full, format_args!("text")).is_err());
    }
}
