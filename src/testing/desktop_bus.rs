//! The connection to the desktop, which screen readers use. The library for
//! it is a copy with a correction, see vendor/zbus/README.md.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// A signal that says its name, with the flags and one more field.
fn signal(name: &str, flags: u8, unknown: Option<u8>) -> Vec<u8> {
    let mut fields = vec![];
    let mut add = |code: u8, kind: u8, text: &str| {
        fields.resize(fields.len().next_multiple_of(8), 0);
        fields.extend([code, 1, kind, 0]);
        fields.extend((text.len() as u32).to_le_bytes());
        fields.extend(text.as_bytes());
        fields.push(0);
    };
    add(1, b'o', "/a");
    add(2, b's', "test.a");
    if let Some(code) = unknown {
        add(code, b's', "from the future");
    }
    add(3, b's', name);
    let mut message = vec![b'l', 4, flags, 1];
    message.extend(0_u32.to_le_bytes());
    message.extend(1_u32.to_le_bytes());
    message.extend((fields.len() as u32).to_le_bytes());
    message.extend(fields);
    message.resize(message.len().next_multiple_of(8), 0);
    message
}

/// The other side, which says yes to everything and then sends messages.
fn greet(stream: UnixStream, messages: Vec<u8>) -> std::io::Result<()> {
    let mut lines = BufReader::new(stream.try_clone()?);
    let mut out = stream;
    loop {
        let mut line = String::new();
        if lines.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let line = line.trim_start_matches('\0');
        if line.starts_with("AUTH") {
            out.write_all(b"OK 0123456789abcdef0123456789abcdef\r\n")?;
        } else if line.starts_with("NEGOTIATE") {
            out.write_all(b"AGREE_UNIX_FD\r\n")?;
        } else if line.starts_with("BEGIN") {
            break;
        }
    }
    out.write_all(&messages)?;
    // Until the reader has seen enough.
    let _ = lines.read_line(&mut String::new());
    Ok(())
}

/// The names of the signals that arrive.
fn arrived(messages: Vec<Vec<u8>>) -> Vec<String> {
    let count = messages.len();
    let (near, far) = UnixStream::pair().unwrap();
    std::thread::spawn(move || greet(far, messages.concat()));
    let (sender, names) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let builder = zbus::blocking::ConnectionBuilder::unix_stream(near).p2p();
        let connection = builder.build().unwrap();
        for message in zbus::blocking::MessageIterator::from(connection) {
            let Ok(message) = message else { return };
            // Everything can be read, also by those who look at all fields.
            assert!(message.fields().is_ok());
            let name = message.member().unwrap().to_string();
            if sender.send(name).is_err() {
                return;
            }
        }
    });
    let next = || names.recv_timeout(Duration::from_secs(5)).ok();
    std::iter::from_fn(next).take(count).collect()
}

#[test]
fn unknown_fields_and_flags_do_not_end_the_connection() {
    let messages = vec![
        signal("One", 0, None),
        signal("Two", 0, Some(200)),
        signal("Three", 0x80, None),
        signal("Four", 0, Some(0)),
        signal("Five", 1, None),
    ];
    assert_eq!(arrived(messages), ["One", "Two", "Three", "Four", "Five"]);
}
