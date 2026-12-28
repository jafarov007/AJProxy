//! AJProxy never opens links in the browser of the system. See README.md.

use std::io;

pub fn open(_url: &str) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
