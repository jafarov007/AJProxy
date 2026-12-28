use crate::models::WsOpcode;
use std::io::{self, Read};

#[derive(Clone, Debug, PartialEq)]
pub struct WsRawFrame {
    pub fin: bool,
    /// The three bits extensions use, kept as received.
    pub reserved: u8,
    pub opcode_u8: u8,
    /// Clients mask what they send, servers do not.
    pub mask_key: Option<[u8; 4]>,
    pub payload: Vec<u8>,
}

impl WsRawFrame {
    /// Close, ping and pong. They may arrive between the parts of a message.
    pub fn is_control(&self) -> bool {
        self.opcode_u8 & 0x8 != 0
    }

    pub fn to_opcode(&self) -> WsOpcode {
        match self.opcode_u8 {
            0x1 => WsOpcode::Text,
            0x2 => WsOpcode::Binary,
            0x8 => WsOpcode::Close,
            0x9 => WsOpcode::Ping,
            0xA => WsOpcode::Pong,
            0x0 => WsOpcode::Continuation,
            other => WsOpcode::Unknown(other),
        }
    }
}

/// Describes the payload of a close frame.
pub fn parse_close_code(payload: &[u8]) -> String {
    let [high, low, reason @ ..] = payload else {
        return "no reason given".to_string();
    };
    let code = u16::from_be_bytes([*high, *low]);
    let name = match code {
        1000 => "normal",
        1001 => "going away",
        1002 => "protocol error",
        1003 => "unsupported data",
        1007 => "invalid payload",
        1008 => "policy violation",
        1009 => "message too big",
        1011 => "internal error",
        _ => "status",
    };
    let reason = String::from_utf8_lossy(reason);
    if reason.is_empty() {
        format!("{name} ({code})")
    } else {
        format!("{name} ({code}), {reason}")
    }
}

/// Reads a single RFC 6455 frame.
pub fn read_ws_frame(reader: &mut impl Read) -> io::Result<WsRawFrame> {
    const MAX_FRAME: u64 = 256 * 1024 * 1024;

    let mut start = [0; 2];
    reader.read_exact(&mut start)?;
    let length = match start[1] & 0x7F {
        126 => {
            let mut extended = [0; 2];
            reader.read_exact(&mut extended)?;
            u16::from_be_bytes(extended).into()
        }
        127 => {
            let mut extended = [0; 8];
            reader.read_exact(&mut extended)?;
            u64::from_be_bytes(extended)
        }
        short => short.into(),
    };
    if length > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame is too large",
        ));
    }
    let mut mask_key = None;
    if start[1] & 0x80 != 0 {
        let mut key = [0; 4];
        reader.read_exact(&mut key)?;
        mask_key = Some(key);
    }
    // The announced length may be a lie, so memory grows with real data.
    let mut payload = Vec::new();
    reader.take(length).read_to_end(&mut payload)?;
    if (payload.len() as u64) < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if let Some(key) = mask_key {
        apply_mask(&mut payload, key);
    }
    Ok(WsRawFrame {
        fin: start[0] & 0x80 != 0,
        reserved: start[0] >> 4 & 0x7,
        opcode_u8: start[0] & 0x0F,
        mask_key,
        payload,
    })
}

fn apply_mask(payload: &mut [u8], key: [u8; 4]) {
    payload
        .iter_mut()
        .zip(key.iter().cycle())
        .for_each(|(byte, key)| *byte ^= key);
}

impl WsRawFrame {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.payload.len() + 14);
        out.push((self.fin as u8) << 7 | (self.reserved & 0x7) << 4 | self.opcode_u8 & 0x0F);
        let mask_bit = if self.mask_key.is_some() { 0x80 } else { 0 };
        match self.payload.len() {
            length @ 0..=125 => out.push(mask_bit | length as u8),
            length @ 126..=65535 => {
                out.push(mask_bit | 126);
                out.extend_from_slice(&(length as u16).to_be_bytes());
            }
            length => {
                out.push(mask_bit | 127);
                out.extend_from_slice(&(length as u64).to_be_bytes());
            }
        }
        out.extend_from_slice(self.mask_key.as_ref().map_or(&[], |key| &key[..]));
        let payload_start = out.len();
        out.extend_from_slice(&self.payload);
        if let Some(key) = self.mask_key {
            apply_mask(&mut out[payload_start..], key);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_survive_a_round_trip() {
        for length in [0, 1, 125, 126, 65535, 65536] {
            for mask_key in [None, Some([9, 8, 7, 6])] {
                let frame = WsRawFrame {
                    fin: length % 2 == 0,
                    reserved: 4,
                    opcode_u8: 2,
                    mask_key,
                    payload: (0..length).map(|i| i as u8).collect(),
                };
                assert_eq!(read_ws_frame(&mut &frame.to_bytes()[..]).unwrap(), frame);
            }
        }
    }

    #[test]
    fn lying_lengths_are_rejected() {
        let mut huge = vec![0x82, 127];
        huge.extend_from_slice(&u64::MAX.to_be_bytes());
        let error = read_ws_frame(&mut &huge[..]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        let error = read_ws_frame(&mut &[0x82, 126, 0xFF, 0xFF, 1][..]).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn close_reasons() {
        assert_eq!(
            parse_close_code(&[3, 233, b'b', b'y', b'e']),
            "going away (1001), bye"
        );
        assert_eq!(parse_close_code(&[]), "no reason given");
    }
}
