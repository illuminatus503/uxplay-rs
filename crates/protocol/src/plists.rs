//! Property lists.
//!
//! Reading is done here instead of with the `plist` crate because the data come from the
//! network: in the binary format a list can contain the same object many times, so that a few
//! hundred bytes expand to gigabytes, or nest deeply enough to exhaust the stack.

use crate::bytes::slice;
use plist::{Dictionary, Value};

const MAGIC: &[u8] = b"bplist00";
const TRAILER_LEN: usize = 32;
const MAX_DEPTH: usize = 16;
const MAX_OBJECTS: usize = 10_000;

struct Reader<'a> {
    data: &'a [u8],
    offsets: &'a [u8],
    offset_size: usize,
    ref_size: usize,
    objects_left: usize,
    bytes_left: usize,
}

/// Reads a big-endian number of 1 to 8 bytes.
fn number(bytes: &[u8]) -> Option<u64> {
    (1..=8)
        .contains(&bytes.len())
        .then(|| bytes.iter().fold(0, |n, b| (n << 8) | u64::from(*b)))
}

fn index(bytes: &[u8]) -> Option<usize> {
    usize::try_from(number(bytes)?).ok()
}

/// Reads a binary property list. `None` if it is malformed or unreasonable.
pub fn parse(data: &[u8]) -> Option<Value> {
    let trailer = data.get(data.len().checked_sub(TRAILER_LEN)?..)?;
    if !data.starts_with(MAGIC) {
        return None;
    }
    let offset_size = usize::from(*trailer.get(6)?);
    let count = index(slice(trailer, 8, 8)?)?;
    let top = index(slice(trailer, 16, 8)?)?;
    let table = index(slice(trailer, 24, 8)?)?;
    let mut reader = Reader {
        data,
        offsets: slice(data, table, count.checked_mul(offset_size)?)?,
        offset_size,
        ref_size: usize::from(*trailer.get(7)?),
        objects_left: MAX_OBJECTS,
        bytes_left: data.len(),
    };
    reader.object(top, 0)
}

/// Like [`parse`], for the usual case in which the root is a dictionary.
pub fn parse_dictionary(data: &[u8]) -> Option<Dictionary> {
    parse(data)?.into_dictionary()
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, at: usize, len: usize) -> Option<&'a [u8]> {
        self.bytes_left = self.bytes_left.checked_sub(len)?;
        slice(self.data, at, len)
    }

    /// Length of an object, and where its contents start.
    fn length(&self, at: usize, low: u8) -> Option<(usize, usize)> {
        if low != 0x0f {
            return Some((usize::from(low), at + 1));
        }
        let marker = *self.data.get(at + 1)?;
        if marker >> 4 != 1 {
            return None;
        }
        let size = 1usize.checked_shl(u32::from(marker & 0x0f))?;
        Some((index(slice(self.data, at + 2, size)?)?, at + 2 + size))
    }

    fn reference(&self, start: usize, n: usize) -> Option<usize> {
        let at = start.checked_add(n.checked_mul(self.ref_size)?)?;
        index(slice(self.data, at, self.ref_size)?)
    }

    fn object(&mut self, id: usize, depth: usize) -> Option<Value> {
        self.objects_left = self.objects_left.checked_sub(1)?;
        if depth > MAX_DEPTH {
            return None;
        }
        let entry = id.checked_mul(self.offset_size)?;
        let at = index(slice(self.offsets, entry, self.offset_size)?)?;
        let marker = *self.data.get(at)?;
        let low = marker & 0x0f;
        Some(match marker >> 4 {
            0x0 if low == 8 => Value::Boolean(false),
            0x0 if low == 9 => Value::Boolean(true),
            0x1 if low <= 3 => {
                let value = number(slice(self.data, at + 1, 1 << low)?)?;
                // Only 8-byte integers are signed.
                if low == 3 {
                    Value::Integer(value.cast_signed().into())
                } else {
                    Value::Integer(value.into())
                }
            }
            // 16-byte integers hold unsigned 64-bit values.
            0x1 if low == 4 => {
                let (high, value) = slice(self.data, at + 1, 16)?.split_at_checked(8)?;
                if number(high)? != 0 {
                    return None;
                }
                Value::Integer(number(value)?.into())
            }
            0x2 if low == 2 => {
                let bytes = slice(self.data, at + 1, 4)?.try_into().ok()?;
                Value::Real(f32::from_be_bytes(bytes).into())
            }
            0x2 if low == 3 => {
                let bytes = slice(self.data, at + 1, 8)?.try_into().ok()?;
                Value::Real(f64::from_be_bytes(bytes))
            }
            0x4 => {
                let (len, start) = self.length(at, low)?;
                Value::Data(self.bytes(start, len)?.to_vec())
            }
            0x5 => {
                let (len, start) = self.length(at, low)?;
                Value::String(String::from_utf8_lossy(self.bytes(start, len)?).into_owned())
            }
            0x6 => {
                let (len, start) = self.length(at, low)?;
                let (units, _) = self.bytes(start, len.checked_mul(2)?)?.as_chunks::<2>();
                let units: Vec<u16> = units.iter().map(|u| u16::from_be_bytes(*u)).collect();
                Value::String(String::from_utf16_lossy(&units))
            }
            0xa => {
                let (len, start) = self.length(at, low)?;
                let mut items = Vec::new();
                for n in 0..len {
                    let id = self.reference(start, n)?;
                    items.push(self.object(id, depth + 1)?);
                }
                Value::Array(items)
            }
            0xd => {
                let (len, start) = self.length(at, low)?;
                let mut items = Dictionary::new();
                for n in 0..len {
                    let key = self.reference(start, n)?;
                    let value = self.reference(start, n.checked_add(len)?)?;
                    let key = self.object(key, depth + 1)?.into_string()?;
                    items.insert(key, self.object(value, depth + 1)?);
                }
                Value::Dictionary(items)
            }
            // Dates, sets and UIDs are not used by AirPlay.
            _ => return None,
        })
    }
}

/// Number stored as an integer or as a real.
pub fn as_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Real(value) => Some(*value),
        Value::Integer(_) => {
            let unsigned = value.as_unsigned_integer().map(|n| n as f64);
            unsigned.or_else(|| value.as_signed_integer().map(|n| n as f64))
        }
        _ => None,
    }
}

/// An unsigned integer that fits in the wanted type.
pub fn uint<T: TryFrom<u64>>(dict: &Dictionary, key: &str) -> Option<T> {
    dict.get(key)?.as_unsigned_integer()?.try_into().ok()
}

pub fn string<'a>(dict: &'a Dictionary, key: &str) -> Option<&'a str> {
    dict.get(key)?.as_string()
}

pub fn dictionary<'a>(items: impl IntoIterator<Item = (&'a str, Value)>) -> Dictionary {
    items
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

pub fn to_binary(dict: Dictionary) -> Vec<u8> {
    let mut out = Vec::new();
    if let Err(error) = Value::Dictionary(dict).to_writer_binary(&mut out) {
        tracing::error!("cannot write a property list: {error}");
        out.clear();
    }
    out
}

pub fn to_xml(dict: Dictionary) -> Vec<u8> {
    let mut out = Vec::new();
    if let Err(error) = Value::Dictionary(dict).to_writer_xml(&mut out) {
        tracing::error!("cannot write a property list: {error}");
        out.clear();
    }
    out.push(b'\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn round_trip() {
        let dict = dictionary([
            ("int", 70_000u64.into()),
            ("max", u64::MAX.into()),
            ("negative", (-5i64).into()),
            ("real", Value::Real(1.5)),
            ("text", "Salón ñ".into()),
            ("ascii", "a long enough text to need a length".into()),
            ("data", Value::Data(vec![7; 300])),
            ("yes", true.into()),
            (
                "list",
                Value::Array(vec![1u64.into(), Value::Dictionary(Dictionary::new())]),
            ),
        ]);
        assert_eq!(parse_dictionary(&to_binary(dict.clone())), Some(dict));
    }

    /// `count` arrays; each contains the next one `width` times.
    fn nested(count: u8, width: u8) -> Vec<u8> {
        let mut data = MAGIC.to_vec();
        let mut offsets = Vec::new();
        for id in 0..count {
            offsets.push(u16::try_from(data.len()).unwrap());
            if id + 1 == count {
                data.push(0x09);
            } else {
                data.push(0xa0 | width);
                data.extend(std::iter::repeat_n(id + 1, width.into()));
            }
        }
        let table = data.len() as u64;
        data.extend(offsets.iter().flat_map(|o| o.to_be_bytes()));
        data.extend([0, 0, 0, 0, 0, 0, 2, 1]);
        data.extend(u64::from(count).to_be_bytes());
        data.extend(0u64.to_be_bytes());
        data.extend(table.to_be_bytes());
        data
    }

    #[test]
    fn bombs() {
        assert!(parse(&nested(10, 1)).is_some());
        assert_eq!(parse(&nested(200, 1)), None);
        assert_eq!(parse(&nested(12, 8)), None);
        // A list that contains itself.
        let mut data = nested(2, 1);
        data[9] = 0;
        assert_eq!(parse(&data), None);
    }

    proptest! {
        #[test]
        fn damaged_lists_are_safe(changes in proptest::collection::vec((any::<usize>(), any::<u8>()), 1..6),
                                  cut in 0usize..40) {
            let mut data = to_binary(dictionary([
                ("streams", Value::Array(vec![Value::Dictionary(dictionary([("type", 110u64.into())]))])),
                ("key", Value::Data(vec![1; 72])),
                ("name", "ñandú".into()),
            ]));
            for (at, byte) in changes {
                let len = data.len();
                data[at % len] = byte;
            }
            data.truncate(data.len() - cut);
            let _ = parse(&data);
        }
    }
}
