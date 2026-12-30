//! The messages of the Android TV Remote protocol (v2) and of Google Cast: protobuf, each one after its length.

#[derive(Default)]
pub struct Message(Vec<u8>);

impl Message {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn int(mut self, field: u32, value: u64) -> Self {
        put(&mut self.0, (field as u64) << 3);
        put(&mut self.0, value);
        self
    }

    pub fn bytes(mut self, field: u32, value: &[u8]) -> Self {
        put(&mut self.0, (field as u64) << 3 | 2);
        put(&mut self.0, value.len() as u64);
        self.0.extend(value);
        self
    }

    pub fn text(self, field: u32, value: &str) -> Self {
        self.bytes(field, value.as_bytes())
    }

    pub fn with(self, field: u32, value: Message) -> Self {
        self.bytes(field, &value.0)
    }

    pub fn framed(&self) -> Vec<u8> {
        let mut out = Vec::new();
        put(&mut out, self.0.len() as u64);
        out.extend(&self.0);
        out
    }

    /// With the length in four bytes, as Cast has it.
    pub fn framed_wide(&self) -> Vec<u8> {
        [&(self.0.len() as u32).to_be_bytes(), &self.0[..]].concat()
    }
}

fn put(out: &mut Vec<u8>, mut value: u64) {
    while value > 0x7f {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// A number and how many bytes it took. None when `data` ends before it does.
fn varint(data: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0;
    for (i, byte) in data.iter().take(10).enumerate() {
        value |= ((byte & 0x7f) as u64) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

/// Takes the first whole message out of `data`.
pub fn take(data: &mut Vec<u8>) -> Option<Vec<u8>> {
    let (length, head) = varint(data)?;
    cut(data, head, length)
}

/// The same for `framed_wide`.
pub fn take_wide(data: &mut Vec<u8>) -> Option<Vec<u8>> {
    let length = u32::from_be_bytes(*data.first_chunk()?);
    cut(data, 4, length as u64)
}

fn cut(data: &mut Vec<u8>, head: usize, length: u64) -> Option<Vec<u8>> {
    let end = head.checked_add(usize::try_from(length).ok()?)?;
    if data.len() < end {
        return None;
    }
    let message = data[head..end].to_vec();
    data.drain(..end);
    Some(message)
}

enum Value<'a> {
    Int(u64),
    Bytes(&'a [u8]),
}

fn field(mut data: &[u8], wanted: u32) -> Option<Value<'_>> {
    let mut found = None;
    while !data.is_empty() {
        let (key, used) = varint(data)?;
        data = &data[used..];
        let value = match key & 7 {
            0 => {
                let (value, used) = varint(data)?;
                data = &data[used..];
                Some(Value::Int(value))
            }
            2 => {
                let (length, used) = varint(data)?;
                let end = used.checked_add(usize::try_from(length).ok()?)?;
                let value = data.get(used..end)?;
                data = &data[end..];
                Some(Value::Bytes(value))
            }
            kind @ (1 | 5) => {
                data = data.get(if kind == 1 { 8 } else { 4 }..)?;
                None
            }
            _ => return None,
        };
        if key >> 3 == wanted as u64 && value.is_some() {
            found = value;
        }
    }
    found
}

/// Zero when it is not there, as protobuf has it.
pub fn int(data: &[u8], wanted: u32) -> u64 {
    match field(data, wanted) {
        Some(Value::Int(value)) => value,
        _ => 0,
    }
}

pub fn sub(data: &[u8], wanted: u32) -> Option<&[u8]> {
    match field(data, wanted)? {
        Value::Bytes(value) => Some(value),
        Value::Int(_) => None,
    }
}

pub fn text(data: &[u8], wanted: u32) -> String {
    sub(data, wanted).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let message = Message::new().int(1, 300).with(10, Message::new().text(1, "olá").int(2, 0)).bytes(2, &[7; 200]);
        let mut data = message.framed();
        let whole = data.clone();
        data.extend(&whole[..5]); // the start of the next one
        let first = take(&mut data).unwrap();
        assert_eq!(data, whole[..5]);
        assert_eq!(take(&mut data), None);
        assert_eq!((int(&first, 1), int(&first, 9)), (300, 0));
        assert_eq!(text(sub(&first, 10).unwrap(), 1), "olá");
        assert_eq!(sub(&first, 2).unwrap(), [7; 200]);
    }

    #[test]
    fn wide_round_trip() {
        let mut data = Message::new().text(6, "{}").framed_wide();
        let last = data.pop().unwrap();
        assert_eq!(take_wide(&mut data), None);
        data.push(last);
        assert_eq!(text(&take_wide(&mut data).unwrap(), 6), "{}");
        assert_eq!((take_wide(&mut data), data.len()), (None, 0));
    }

    #[test]
    fn junk_is_not_a_message() {
        assert_eq!(sub(&[0x0a, 0xff], 1), None);
        assert_eq!(sub(&[0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01], 1), None);
        assert_eq!(int(&[0xff; 12], 1), 0);
        assert_eq!(take(&mut vec![0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01]), None);
    }
}
