//! Data structures shared by Adobe's file formats: big-endian primitives,
//! PackBits and "descriptors" (nested key/value settings).

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct DataError(pub &'static str);

pub type Res<T> = Result<T, DataError>;
pub const EOF: DataError = DataError("unexpected end of data");

pub struct Reader<'a> {
    pub d: &'a [u8],
    pub at: usize,
}

impl<'a> Reader<'a> {
    pub fn new(d: &'a [u8]) -> Self {
        Reader { d, at: 0 }
    }
    pub fn left(&self) -> usize {
        self.d.len() - self.at
    }
    pub fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        if n > self.left() {
            return Err(EOF);
        }
        self.at += n;
        Ok(&self.d[self.at - n..self.at])
    }
    /// A sub-reader over the next `n` bytes (or what is left of them).
    pub fn sub(&mut self, n: usize) -> Reader<'a> {
        let n = n.min(self.left());
        Reader { d: self.take(n).unwrap(), at: 0 }
    }
    pub fn arr<const N: usize>(&mut self) -> Res<[u8; N]> {
        Ok(self.take(N)?.try_into().unwrap())
    }
    pub fn u8(&mut self) -> Res<u8> {
        Ok(self.arr::<1>()?[0])
    }
    pub fn u16(&mut self) -> Res<u16> {
        Ok(u16::from_be_bytes(self.arr()?))
    }
    pub fn i16(&mut self) -> Res<i16> {
        Ok(i16::from_be_bytes(self.arr()?))
    }
    pub fn u32(&mut self) -> Res<u32> {
        Ok(u32::from_be_bytes(self.arr()?))
    }
    pub fn i32(&mut self) -> Res<i32> {
        Ok(i32::from_be_bytes(self.arr()?))
    }
    pub fn f64(&mut self) -> Res<f64> {
        Ok(f64::from_be_bytes(self.arr()?))
    }
    pub fn tag(&mut self) -> Res<[u8; 4]> {
        self.arr()
    }
    pub fn pascal(&mut self) -> Res<String> {
        let n = self.u8()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    pub fn unicode(&mut self) -> Res<String> {
        let n = self.u32()? as usize;
        let raw = self.take(n.checked_mul(2).ok_or(EOF)?)?;
        let units = raw.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes([c[0], c[1]]));
        let s: String = char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect();
        Ok(s.trim_end_matches('\0').to_string())
    }
    /// Descriptor key: explicit string, or a four-character code.
    pub fn key(&mut self) -> Res<String> {
        let n = match self.u32()? as usize {
            0 => 4,
            n => n,
        };
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

/// Expands one PackBits row to exactly `len` bytes.
pub fn unpack_bits(src: &[u8], len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut i = 0;
    while i < src.len() && out.len() < len {
        let n = src[i] as i8;
        i += 1;
        if n >= 0 {
            let end = (i + n as usize + 1).min(src.len());
            out.extend_from_slice(&src[i..end]);
            i = end;
        } else if n != -128 {
            let Some(v) = src.get(i) else { break };
            out.extend(std::iter::repeat_n(*v, (1 - n as isize) as usize));
            i += 1;
        }
    }
    out.resize(len, 0);
    out
}

pub enum Value {
    Obj(Desc),
    List(Vec<Value>),
    Num(f64),
    Bool(bool),
    Text(String),
    Enum(String),
    Bytes(Vec<u8>),
    Other,
}

pub struct Desc {
    pub class: String,
    pub items: Vec<(String, Value)>,
}

impl Desc {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.items.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn num(&self, key: &str) -> Option<f32> {
        match self.get(key)? {
            Value::Num(v) if v.is_finite() => Some(*v as f32),
            _ => None,
        }
    }
    pub fn percent(&self, key: &str, default: f32) -> f32 {
        self.num(key).map_or(default, |v| v / 100.0)
    }
    pub fn flag(&self, key: &str) -> bool {
        matches!(self.get(key), Some(Value::Bool(true)))
    }
    pub fn text(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }
    pub fn choice(&self, key: &str) -> &str {
        match self.get(key) {
            Some(Value::Enum(t)) => t,
            _ => "",
        }
    }
    pub fn bytes(&self, key: &str) -> &[u8] {
        match self.get(key) {
            Some(Value::Bytes(b)) => b,
            _ => &[],
        }
    }
    pub fn obj(&self, key: &str) -> Option<&Desc> {
        match self.get(key)? {
            Value::Obj(d) => Some(d),
            _ => None,
        }
    }
    pub fn list(&self, key: &str) -> &[Value] {
        match self.get(key) {
            Some(Value::List(l)) => l,
            _ => &[],
        }
    }
}

pub fn section_descriptor(r: &mut Reader) -> Res<Desc> {
    if r.u32()? != 16 {
        return Err(DataError("unknown descriptor version"));
    }
    descriptor(r, 0)
}

pub fn descriptor(r: &mut Reader, depth: u32) -> Res<Desc> {
    if depth > 32 {
        return Err(DataError("settings nested too deeply"));
    }
    r.unicode()?;
    let class = r.key()?;
    let count = r.u32()?;
    let mut items = Vec::new();
    for _ in 0..count {
        let key = r.key()?;
        let kind = r.tag()?;
        items.push((key, value(r, &kind, depth)?));
    }
    Ok(Desc { class, items })
}

pub fn value(r: &mut Reader, kind: &[u8; 4], depth: u32) -> Res<Value> {
    Ok(match kind {
        b"Objc" | b"GlbO" => Value::Obj(descriptor(r, depth + 1)?),
        b"VlLs" => {
            if depth > 32 {
                return Err(DataError("settings nested too deeply"));
            }
            let n = r.u32()?;
            let mut v = Vec::new();
            for _ in 0..n {
                let kind = r.tag()?;
                v.push(value(r, &kind, depth + 1)?);
            }
            Value::List(v)
        }
        b"doub" => Value::Num(r.f64()?),
        b"UntF" => {
            r.tag()?;
            Value::Num(r.f64()?)
        }
        b"UnFl" => {
            r.tag()?;
            Value::Num(f32::from_be_bytes(r.arr()?) as f64)
        }
        b"long" => Value::Num(r.i32()? as f64),
        b"comp" => Value::Num(i64::from_be_bytes(r.arr()?) as f64),
        b"bool" => Value::Bool(r.u8()? != 0),
        b"TEXT" => Value::Text(r.unicode()?),
        b"enum" => {
            r.key()?;
            Value::Enum(r.key()?)
        }
        b"type" | b"GlbC" => {
            r.unicode()?;
            r.key()?;
            Value::Other
        }
        b"tdta" | b"alis" | b"Pth " => {
            let n = r.u32()? as usize;
            Value::Bytes(r.take(n)?.to_vec())
        }
        _ => return Err(DataError("unknown setting type")),
    })
}
