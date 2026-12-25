//! A protobuf message as its raw fields, to change part of Discord's account settings and send
//! the rest back exactly as it came, including fields runecord doesn't know.

#[derive(Clone, Debug, PartialEq)]
pub enum Wire {
    Varint(u64),
    Fixed64([u8; 8]),
    Bytes(Vec<u8>),
    Fixed32([u8; 4]),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Msg(Vec<(u32, Wire)>);

fn read_varint(b: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn write_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

impl Msg {
    pub fn decode(b: &[u8]) -> Option<Self> {
        let mut fields = Vec::new();
        let mut at = 0;
        while at < b.len() {
            let tag = read_varint(b, &mut at)?;
            let wire = match tag & 7 {
                0 => Wire::Varint(read_varint(b, &mut at)?),
                1 => {
                    let v = b.get(at..at + 8)?.try_into().ok()?;
                    at += 8;
                    Wire::Fixed64(v)
                }
                2 => {
                    let len = usize::try_from(read_varint(b, &mut at)?).ok()?;
                    let v = b.get(at..at.checked_add(len)?)?.to_vec();
                    at += len;
                    Wire::Bytes(v)
                }
                5 => {
                    let v = b.get(at..at + 4)?.try_into().ok()?;
                    at += 4;
                    Wire::Fixed32(v)
                }
                _ => return None,
            };
            fields.push((u32::try_from(tag >> 3).ok()?, wire));
        }
        Some(Self(fields))
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (number, wire) in &self.0 {
            let kind = match wire {
                Wire::Varint(_) => 0,
                Wire::Fixed64(_) => 1,
                Wire::Bytes(_) => 2,
                Wire::Fixed32(_) => 5,
            };
            write_varint(&mut out, u64::from(*number) << 3 | kind);
            match wire {
                Wire::Varint(v) => write_varint(&mut out, *v),
                Wire::Fixed64(v) => out.extend_from_slice(v),
                Wire::Fixed32(v) => out.extend_from_slice(v),
                Wire::Bytes(v) => {
                    write_varint(&mut out, v.len() as u64);
                    out.extend_from_slice(v);
                }
            }
        }
        out
    }

    /// The field's last value, as protobuf resolves repeats of a singular field.
    pub fn get(&self, number: u32) -> Option<&Wire> {
        self.0.iter().rev().find(|f| f.0 == number).map(|f| &f.1)
    }

    pub fn all(&self, number: u32) -> impl Iterator<Item = &Wire> {
        self.0.iter().filter(move |f| f.0 == number).map(|f| &f.1)
    }

    pub fn varint(&self, number: u32) -> Option<u64> {
        match self.get(number)? {
            Wire::Varint(v) => Some(*v),
            _ => None,
        }
    }

    pub fn bytes(&self, number: u32) -> Option<&[u8]> {
        match self.get(number)? {
            Wire::Bytes(b) => Some(b),
            _ => None,
        }
    }

    pub fn string(&self, number: u32) -> Option<String> {
        String::from_utf8(self.bytes(number)?.to_vec()).ok()
    }

    /// A nested message; empty when absent or unreadable.
    pub fn msg(&self, number: u32) -> Msg {
        self.bytes(number).and_then(Msg::decode).unwrap_or_default()
    }

    /// Replaces every value of a field, keeping its place.
    pub fn set(&mut self, number: u32, wire: Wire) {
        match self.0.iter().position(|f| f.0 == number) {
            Some(i) => {
                self.0[i].1 = wire;
                let mut n = 0;
                self.0.retain(|f| {
                    n += 1;
                    f.0 != number || n - 1 == i
                });
            }
            None => self.0.push((number, wire)),
        }
    }

    pub fn set_msg(&mut self, number: u32, msg: &Msg) {
        self.set(number, Wire::Bytes(msg.encode()));
    }

    pub fn set_string(&mut self, number: u32, s: &str) {
        self.set(number, Wire::Bytes(s.as_bytes().to_vec()));
    }

    /// One of the `google.protobuf.*Value` wrappers.
    pub fn wrapped(&self, number: u32) -> Option<Msg> {
        self.bytes(number).and_then(Msg::decode)
    }

    pub fn set_wrapped(&mut self, number: u32, value: Wire) {
        let mut wrapper = Msg::default();
        wrapper.set(1, value);
        self.set_msg(number, &wrapper);
    }

    pub fn clear(&mut self, number: u32) {
        self.0.retain(|f| f.0 != number);
    }

    pub fn push(&mut self, number: u32, wire: Wire) {
        self.0.push((number, wire));
    }

    /// Only this field, as a partial update sends it.
    pub fn only(&self, number: u32) -> Msg {
        Msg(self.0.iter().filter(|f| f.0 == number).cloned().collect())
    }

    /// Takes over every top-level field `other` holds, as Discord merges partial updates.
    pub fn merge(&mut self, other: Msg) {
        self.0.retain(|f| other.0.iter().all(|o| o.0 != f.0));
        self.0.extend(other.0);
    }

    /// An entry of a `map<string, …>` field.
    pub fn map_entries(&self, number: u32) -> impl Iterator<Item = (String, Msg)> {
        self.all(number).filter_map(|w| match w {
            Wire::Bytes(b) => {
                let entry = Msg::decode(b)?;
                Some((entry.string(1)?, entry.msg(2)))
            }
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_one_field_keeps_unknown_ones_byte_for_byte() {
        let mut inner = Msg::default();
        inner.set(9, Wire::Fixed32([1, 2, 3, 4]));
        inner.set_string(1, "old");
        let mut m = Msg::default();
        m.push(200, Wire::Fixed64([7; 8]));
        m.set_msg(3, &inner);
        m.push(4, Wire::Varint(300));
        m.push(4, Wire::Varint(301));
        let bytes = m.encode();
        let mut back = Msg::decode(&bytes).unwrap();
        assert_eq!(back.encode(), bytes);
        let mut inner = back.msg(3);
        inner.set_string(1, "new");
        back.set_msg(3, &inner);
        let again = Msg::decode(&back.encode()).unwrap();
        assert_eq!(again.msg(3).string(1).as_deref(), Some("new"));
        assert_eq!(again.msg(3).get(9), Some(&Wire::Fixed32([1, 2, 3, 4])));
        assert_eq!(again.all(4).count(), 2);
        assert_eq!(again.varint(4), Some(301));
        assert_eq!(again.only(3).0.len(), 1);
    }

    #[test]
    fn truncated_messages_are_refused() {
        let mut m = Msg::default();
        m.set_string(1, "hello");
        m.push(2, Wire::Varint(u64::MAX));
        let bytes = m.encode();
        assert_eq!(Msg::decode(&bytes), Some(m));
        for n in [1, 3, bytes.len() - 1] {
            assert!(Msg::decode(&bytes[..n]).is_none(), "{n}");
        }
        assert!(Msg::decode(&[0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01]).is_none());
    }
}
