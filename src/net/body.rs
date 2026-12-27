use std::io::{self, BufRead, Read, Write};

use super::message::{header, header_has_token, headers, status_of};

/// How the end of a body is found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Framing {
    Length(u64),
    Chunked,
    UntilClose,
}

impl Framing {
    pub fn of_request(head: &str) -> io::Result<Self> {
        if header_has_token(head, "transfer-encoding", "chunked") {
            return Ok(Self::Chunked);
        }
        Ok(Self::Length(content_length(head)?.unwrap_or(0)))
    }

    pub fn of_response(method: &str, head: &str) -> io::Result<Self> {
        let status = status_of(head);
        if method.eq_ignore_ascii_case("HEAD")
            || matches!(status, 100..=199 | 204 | 304)
            || (method.eq_ignore_ascii_case("CONNECT") && status / 100 == 2)
        {
            return Ok(Self::Length(0));
        }
        if header_has_token(head, "transfer-encoding", "chunked") {
            return Ok(Self::Chunked);
        }
        Ok(content_length(head)?.map_or(Self::UntilClose, Self::Length))
    }
}

fn content_length(head: &str) -> io::Result<Option<u64>> {
    match header(head, "content-length") {
        None => Ok(None),
        // Repeated equal values are allowed, "5, 5".
        Some(value) => value
            .split(',')
            .next()
            .and_then(|v| v.trim().parse().ok())
            .map(Some)
            .ok_or_else(|| invalid("Content-Length is not a number")),
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Progress through a body. Chunked bodies are decoded while reading.
#[derive(Debug)]
pub struct BodyState {
    framing: Framing,
    /// Bytes left in the body or in the current chunk.
    left: u64,
    first_chunk: bool,
    done: bool,
}

impl BodyState {
    pub fn new(framing: Framing) -> Self {
        let left = if let Framing::Length(length) = framing {
            length
        } else {
            0
        };
        Self {
            framing,
            left,
            first_chunk: true,
            done: framing == Framing::Length(0),
        }
    }

    pub fn framing(&self) -> Framing {
        self.framing
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    pub fn read(&mut self, reader: &mut impl BufRead, buf: &mut [u8]) -> io::Result<usize> {
        if self.done || buf.is_empty() {
            return Ok(0);
        }
        if self.framing == Framing::UntilClose {
            let read = reader.read(buf)?;
            self.done = read == 0;
            return Ok(read);
        }
        if self.left == 0 && self.framing == Framing::Chunked {
            if !std::mem::take(&mut self.first_chunk) {
                read_line(reader)?;
            }
            let line = read_line(reader)?;
            let size = line.split(';').next().unwrap_or("").trim();
            self.left = u64::from_str_radix(size, 16).map_err(|_| invalid("bad chunk size"))?;
            if self.left == 0 {
                while !read_line(reader)?.is_empty() {} // trailers
                self.done = true;
                return Ok(0);
            }
        }
        let want = buf
            .len()
            .min(usize::try_from(self.left).unwrap_or(usize::MAX));
        let read = reader.read(&mut buf[..want])?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "connection closed inside the body",
            ));
        }
        self.left -= read as u64;
        self.done = self.left == 0 && self.framing != Framing::Chunked;
        Ok(read)
    }

    pub fn read_to_end(&mut self, reader: &mut impl BufRead) -> io::Result<Vec<u8>> {
        let mut body = Vec::new();
        let mut buf = [0; 16 * 1024];
        loop {
            match self.read(reader, &mut buf)? {
                0 => return Ok(body),
                read => body.extend_from_slice(&buf[..read]),
            }
        }
    }
}

fn read_line(reader: &mut impl BufRead) -> io::Result<String> {
    let mut line = Vec::new();
    reader.take(16 * 1024).read_until(b'\n', &mut line)?;
    if line.pop() != Some(b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "connection closed inside a chunk",
        ));
    }
    Ok(String::from_utf8_lossy(&line).trim_end().to_string())
}

pub fn write_chunk(writer: &mut impl Write, data: &[u8]) -> io::Result<()> {
    write!(writer, "{:x}\r\n", data.len())?;
    writer.write_all(data)?;
    writer.write_all(b"\r\n")
}

/// Undoes Content-Encoding for display. Returns `None` when the body is not
/// encoded or cannot be decoded.
pub fn decode_content(head: &str, body: &[u8]) -> Option<Vec<u8>> {
    /// Stops decompression bombs from filling the memory.
    const LIMIT: u64 = 64 * 1024 * 1024;

    let encodings: Vec<String> = headers(head)
        .filter(|(name, _)| name.eq_ignore_ascii_case("content-encoding"))
        .flat_map(|(_, value)| value.split(','))
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty() && e != "identity")
        .collect();
    if encodings.is_empty() || body.is_empty() {
        return None;
    }
    let mut data = body.to_vec();
    for encoding in encodings.iter().rev() {
        let mut decoded = Vec::new();
        let source = data.as_slice();
        let result = match encoding.as_str() {
            "gzip" | "x-gzip" => flate2::read::MultiGzDecoder::new(source)
                .take(LIMIT)
                .read_to_end(&mut decoded),
            "deflate" => {
                let zlib = flate2::read::ZlibDecoder::new(source)
                    .take(LIMIT)
                    .read_to_end(&mut decoded);
                zlib.or_else(|_| {
                    decoded.clear();
                    flate2::read::DeflateDecoder::new(source)
                        .take(LIMIT)
                        .read_to_end(&mut decoded)
                })
            }
            "br" => brotli_decompressor::Decompressor::new(source, 4096)
                .take(LIMIT)
                .read_to_end(&mut decoded),
            "zstd" => zstd::stream::read::Decoder::new(source)
                .and_then(|decoder| decoder.take(LIMIT).read_to_end(&mut decoded)),
            _ => return None,
        };
        // A capture cut short still shows the part that could be decoded.
        if result.is_err() && decoded.is_empty() {
            return None;
        }
        data = decoded;
    }
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_all(framing: Framing, input: &[u8]) -> io::Result<(Vec<u8>, usize)> {
        let mut reader = io::Cursor::new(input.to_vec());
        let body = BodyState::new(framing).read_to_end(&mut reader)?;
        Ok((body, input.len() - reader.position() as usize))
    }

    #[test]
    fn chunked_body_is_decoded_and_stops_at_its_end() {
        let input = b"4\r\nWiki\r\n6;x=y\r\n0\r\n\r\nz\r\n0\r\nTrailer: a\r\n\r\nNEXT";
        assert_eq!(
            read_all(Framing::Chunked, input).unwrap(),
            (b"Wiki0\r\n\r\nz".to_vec(), 4)
        );
        assert!(read_all(Framing::Chunked, b"4\r\nWi").is_err());
        assert!(read_all(Framing::Chunked, b"zz\r\n").is_err());
    }

    #[test]
    fn short_body_is_an_error() {
        assert_eq!(
            read_all(Framing::Length(3), b"abcd").unwrap(),
            (b"abc".to_vec(), 1)
        );
        assert!(read_all(Framing::Length(5), b"abc").is_err());
        assert_eq!(read_all(Framing::UntilClose, b"abc").unwrap().0, b"abc");
    }

    #[test]
    fn framing_rules() {
        let of = |method, head| Framing::of_response(method, head).unwrap();
        let sized = "HTTP/1.1 200 OK\r\nContent-Length: 9";
        assert_eq!(of("GET", sized), Framing::Length(9));
        assert_eq!(of("HEAD", sized), Framing::Length(0));
        assert_eq!(of("GET", "HTTP/1.1 204 No Content"), Framing::Length(0));
        assert_eq!(of("GET", "HTTP/1.1 200 OK"), Framing::UntilClose);
        let both = "HTTP/1.1 200 OK\r\nContent-Length: 9\r\nTransfer-Encoding: chunked";
        assert_eq!(of("GET", both), Framing::Chunked);
    }

    #[test]
    fn content_encodings_are_undone() {
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        gzip.write_all(b"hello").unwrap();
        let body = gzip.finish().unwrap();
        let head = |encoding: &str| format!("HTTP/1.1 200 OK\r\nContent-Encoding: {encoding}");
        assert_eq!(decode_content(&head("gzip"), &body).unwrap(), b"hello");
        let zstd = zstd::encode_all(&b"hello"[..], 0).unwrap();
        assert_eq!(decode_content(&head("zstd"), &zstd).unwrap(), b"hello");
        assert_eq!(decode_content(&head("gzip"), b"not gzip"), None);
        // What arrived before the connection broke is shown.
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none());
        gzip.write_all(&[b'x'; 50_000]).unwrap();
        let body = gzip.finish().unwrap();
        let part = decode_content(&head("gzip"), &body[..40_000]).unwrap();
        assert!(
            part.len() > 10_000 && part.iter().all(|byte| *byte == b'x'),
            "{}",
            part.len()
        );
        assert_eq!(decode_content("HTTP/1.1 200 OK", b"x"), None);
    }
}
