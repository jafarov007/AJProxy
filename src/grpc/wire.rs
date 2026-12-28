//! The bytes of Protobuf messages, without knowing what they mean.

/// Deeper messages are an attack rather than data.
const DEEPEST: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    /// The fields between a start and an end, which only old messages have.
    Group(&'a [u8]),
    Fixed32(u32),
}

#[derive(Clone, Copy, Debug)]
pub struct Field<'a> {
    pub number: u32,
    pub value: Value<'a>,
    /// All of it, as it was sent.
    pub raw: &'a [u8],
}

/// All fields, or `None` if these bytes are no message.
pub fn read(bytes: &[u8]) -> Option<Vec<Field<'_>>> {
    let mut fields = vec![];
    let mut rest = bytes;
    while !rest.is_empty() {
        fields.push(field(&mut rest, 0)?);
    }
    Some(fields)
}

fn field<'a>(rest: &mut &'a [u8], depth: usize) -> Option<Field<'a>> {
    let start = *rest;
    let (number, kind) = key(rest)?;
    let value = match kind {
        0 => Value::Varint(varint(rest)?),
        1 => Value::Fixed64(u64::from_le_bytes(take(rest, 8)?.try_into().ok()?)),
        2 => {
            let length = usize::try_from(varint(rest)?).ok()?;
            Value::Bytes(take(rest, length)?)
        }
        3 if depth < DEEPEST => {
            let inside = *rest;
            loop {
                let before = *rest;
                if key(rest)? == (number, 4) {
                    break Value::Group(&inside[..inside.len() - before.len()]);
                }
                *rest = before;
                field(rest, depth + 1)?;
            }
        }
        5 => Value::Fixed32(u32::from_le_bytes(take(rest, 4)?.try_into().ok()?)),
        _ => return None,
    };
    let raw = &start[..start.len() - rest.len()];
    Some(Field { number, value, raw })
}

/// The number of a field and how its value is written.
fn key(rest: &mut &[u8]) -> Option<(u32, u8)> {
    let key = varint(rest)?;
    let number = u32::try_from(key >> 3).ok()?;
    ((1..1 << 29).contains(&number)).then_some((number, (key & 7) as u8))
}

pub fn varint(rest: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for (i, byte) in rest.iter().take(10).enumerate() {
        value |= u64::from(byte & 0x7f).checked_shl(7 * i as u32)?;
        if byte & 0x80 == 0 {
            *rest = &rest[i + 1..];
            return Some(value);
        }
    }
    None
}

pub fn take<'a>(rest: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
    let (own, more) = rest.split_at_checked(length)?;
    *rest = more;
    Some(own)
}

pub fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value > 0x7f {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

pub fn put_key(out: &mut Vec<u8>, number: u32, kind: u8) {
    put_varint(out, u64::from(number) << 3 | u64::from(kind));
}

pub fn put_bytes(out: &mut Vec<u8>, number: u32, bytes: &[u8]) {
    put_key(out, number, 2);
    put_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

pub fn from_zigzag(value: u64) -> i64 {
    (value >> 1) as i64 ^ -((value & 1) as i64)
}

pub fn to_zigzag(value: i64) -> u64 {
    (value << 1 ^ value >> 63) as u64
}
