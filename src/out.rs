//! Writing to stdout without panicking when the reader is gone (`aiu --all | head -1`).
//!
//! `println!` panics on a closed pipe because Rust ignores `SIGPIPE`. It stays ignored:
//! restoring it would also let sockets and helper processes kill aiu, menu-bar app included.

use std::fmt::Arguments;
use std::io::{ErrorKind, Write};

/// `println!`, except that a closed pipe is a normal end of output.
macro_rules! outln {
    ($($arg:tt)*) => {
        $crate::out::print(format_args!("{}\n", format_args!($($arg)*)))
    };
}
pub(crate) use outln;

/// Prints to stdout. Like `print!`, panics on any error but a closed pipe.
pub fn print(text: Arguments) {
    if let Err(e) = write(&mut std::io::stdout().lock(), text) {
        panic!("failed printing to stdout: {e}");
    }
}

/// Writes and flushes `text`; nobody reading it any more is not an error.
fn write(to: &mut impl Write, text: Arguments) -> std::io::Result<()> {
    match to.write_fmt(text).and_then(|()| to.flush()) {
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_pipe_is_a_normal_end() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        drop(reader);
        assert!(write(&mut writer, format_args!("text")).is_ok());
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
