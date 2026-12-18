//! Minimal hand-written protobuf wire-format encoding and decoding: no generated
//! code, a message is a sequence of `(field number, wire type, value)`.

use anyhow::{Result, bail};

const VARINT: u8 = 0;
const FIXED64: u8 = 1;
const LEN: u8 = 2;
const FIXED32: u8 = 5;

// Writing

/// Builds a protobuf message field by field.
#[derive(Default, Clone)]
pub struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    fn varint_raw(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.buf.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.buf.push(v as u8);
    }

    fn key(&mut self, field: u32, wire: u8) {
        self.varint_raw(((field as u64) << 3) | wire as u64);
    }

    pub fn varint(&mut self, field: u32, v: u64) -> &mut Self {
        self.key(field, VARINT);
        self.varint_raw(v);
        self
    }

    pub fn int(&mut self, field: u32, v: i64) -> &mut Self {
        self.varint(field, v as u64)
    }

    pub fn boolean(&mut self, field: u32, v: bool) -> &mut Self {
        self.varint(field, v as u64)
    }

    pub fn double(&mut self, field: u32, v: f64) -> &mut Self {
        self.key(field, FIXED64);
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn float(&mut self, field: u32, v: f32) -> &mut Self {
        self.key(field, FIXED32);
        self.buf.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn bytes(&mut self, field: u32, v: &[u8]) -> &mut Self {
        self.key(field, LEN);
        self.varint_raw(v.len() as u64);
        self.buf.extend_from_slice(v);
        self
    }

    pub fn string(&mut self, field: u32, v: &str) -> &mut Self {
        self.bytes(field, v.as_bytes())
    }

    /// String field, omitted when empty (proto3 default value).
    pub fn string_opt(&mut self, field: u32, v: &str) -> &mut Self {
        if !v.is_empty() {
            self.string(field, v);
        }
        self
    }

    pub fn message(&mut self, field: u32, m: &Writer) -> &mut Self {
        self.bytes(field, &m.buf)
    }

    /// Appends the already-encoded fields of another `Writer` as is.
    pub fn extend_raw(&mut self, other: &Writer) -> &mut Self {
        self.buf.extend_from_slice(&other.buf);
        self
    }

    pub fn finish(&self) -> Vec<u8> {
        self.buf.clone()
    }
}

// Reading

#[derive(Debug, Clone, Copy)]
pub enum Value<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
}

/// Read-only view over a protobuf message.
#[derive(Debug, Clone, Copy)]
pub struct Msg<'a> {
    data: &'a [u8],
}

fn read_varint(data: &[u8], pos: &mut usize) -> Result<u64> {
    let mut v = 0u64;
    let mut shift = 0;
    loop {
        let Some(&b) = data.get(*pos) else {
            bail!("truncated protobuf (varint)")
        };
        *pos += 1;
        v |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Ok(v);
        }
        shift += 7;
        if shift > 63 {
            bail!("varint too long");
        }
    }
}

impl<'a> Msg<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data }
    }

    /// Iterates over all fields; stops silently on corrupt data.
    pub fn fields(&self) -> Fields<'a> {
        Fields {
            data: self.data,
            pos: 0,
        }
    }

    /// Checks that the whole message decodes.
    pub fn validate(&self) -> Result<()> {
        let mut pos = 0;
        while pos < self.data.len() {
            next_field(self.data, &mut pos)?;
        }
        Ok(())
    }

    pub fn all(&self, field: u32) -> impl Iterator<Item = Value<'a>> + 'a {
        self.fields().filter(move |(f, _)| *f == field).map(|(_, v)| v)
    }

    /// Last occurrence of the field (protobuf rule for non-repeated fields).
    pub fn get(&self, field: u32) -> Option<Value<'a>> {
        self.all(field).last()
    }

    pub fn uint(&self, field: u32) -> u64 {
        match self.get(field) {
            Some(Value::Varint(v)) | Some(Value::Fixed64(v)) => v,
            Some(Value::Fixed32(v)) => v as u64,
            _ => 0,
        }
    }

    pub fn int(&self, field: u32) -> i64 {
        self.uint(field) as i64
    }

    /// `sint32`/`sint64` integer (zigzag encoding).
    pub fn sint(&self, field: u32) -> i64 {
        let v = self.uint(field);
        ((v >> 1) as i64) ^ -((v & 1) as i64)
    }

    pub fn boolean(&self, field: u32) -> bool {
        self.uint(field) != 0
    }

    pub fn has(&self, field: u32) -> bool {
        self.get(field).is_some()
    }

    pub fn bytes(&self, field: u32) -> &'a [u8] {
        match self.get(field) {
            Some(Value::Bytes(b)) => b,
            _ => &[],
        }
    }

    pub fn string(&self, field: u32) -> String {
        String::from_utf8_lossy(self.bytes(field)).into_owned()
    }

    pub fn message(&self, field: u32) -> Msg<'a> {
        Msg::new(self.bytes(field))
    }

    pub fn messages(&self, field: u32) -> impl Iterator<Item = Msg<'a>> + 'a {
        self.all(field).filter_map(|v| match v {
            Value::Bytes(b) => Some(Msg::new(b)),
            _ => None,
        })
    }

    pub fn strings(&self, field: u32) -> impl Iterator<Item = String> + 'a {
        self.all(field).filter_map(|v| match v {
            Value::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        })
    }
}

pub struct Fields<'a> {
    data: &'a [u8],
    pos: usize,
}

fn next_field<'a>(data: &'a [u8], pos: &mut usize) -> Result<(u32, Value<'a>)> {
    let key = read_varint(data, pos)?;
    let field = (key >> 3) as u32;
    let value = match (key & 7) as u8 {
        VARINT => Value::Varint(read_varint(data, pos)?),
        FIXED64 => {
            let Some(b) = data.get(*pos..*pos + 8) else {
                bail!("truncated protobuf (fixed64)")
            };
            *pos += 8;
            Value::Fixed64(u64::from_le_bytes(b.try_into().unwrap()))
        }
        LEN => {
            let len = read_varint(data, pos)? as usize;
            let Some(b) = data.get(*pos..pos.saturating_add(len)) else {
                bail!("truncated protobuf (length)")
            };
            *pos += len;
            Value::Bytes(b)
        }
        FIXED32 => {
            let Some(b) = data.get(*pos..*pos + 4) else {
                bail!("truncated protobuf (fixed32)")
            };
            *pos += 4;
            Value::Fixed32(u32::from_le_bytes(b.try_into().unwrap()))
        }
        w => bail!("unknown protobuf wire type: {w}"),
    };
    Ok((field, value))
}

impl<'a> Iterator for Fields<'a> {
    type Item = (u32, Value<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.data.len() {
            return None;
        }
        match next_field(self.data, &mut self.pos) {
            Ok(f) => Some(f),
            Err(_) => {
                self.pos = self.data.len();
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut inner = Writer::new();
        inner.string(1, "abc").int(2, 300);
        let mut w = Writer::new();
        w.varint(1, 150)
            .message(2, &inner)
            .boolean(3, true)
            .string(4, "x")
            .string(4, "y");
        let data = w.finish();
        let m = Msg::new(&data);
        m.validate().unwrap();
        assert_eq!(m.uint(1), 150);
        assert_eq!(m.message(2).string(1), "abc");
        assert_eq!(m.message(2).int(2), 300);
        assert!(m.boolean(3));
        assert_eq!(m.strings(4).collect::<Vec<_>>(), vec!["x", "y"]);
    }

    #[test]
    fn zigzag() {
        // sint32 -1 => 1, 1 => 2
        let mut w = Writer::new();
        w.varint(1, 1).varint(2, 2);
        let d = w.finish();
        let m = Msg::new(&d);
        assert_eq!(m.sint(1), -1);
        assert_eq!(m.sint(2), 1);
    }
}
