// SPDX-License-Identifier: Apache-2.0
//! Reader for the float32 initializers of an ONNX file: just enough protobuf wire format for
//! `ModelProto.graph (7) -> GraphProto.initializer (5) -> TensorProto`, and nothing else.
//!
//! Strict by design: every length is checked against the bytes left, group wire types, non-float
//! tensors, external data, duplicate names, dims that disagree with the data and oversized tensors
//! are errors, and nothing is allocated from a length field before it is checked. Unknown fields
//! are skipped. The graph's nodes are never interpreted.
use std::collections::HashMap;

/// Largest file accepted (the shipped model is 10.7 MB).
pub const MAX_FILE_BYTES: usize = 64 << 20;
const MAX_TENSORS: usize = 4096;
const MAX_ELEMENTS: u64 = 16 << 20;
const MAX_RANK: usize = 8;

struct Entry<'a> {
    dims: Vec<usize>,
    data: &'a [u8], // little-endian f32 bytes
}

pub struct Initializers<'a> {
    tensors: HashMap<String, Entry<'a>>,
}

struct Cursor<'a> {
    b: &'a [u8],
    pos: usize,
}
impl<'a> Cursor<'a> {
    fn done(&self) -> bool {
        self.pos >= self.b.len()
    }
    fn varint(&mut self) -> Result<u64, String> {
        let mut v = 0u64;
        for i in 0..10 {
            let byte = *self.b.get(self.pos).ok_or("truncated varint")?;
            self.pos += 1;
            v |= u64::from(byte & 0x7f) << (7 * i);
            if byte & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err("varint longer than 10 bytes".into())
    }
    fn take(&mut self, n: u64) -> Result<&'a [u8], String> {
        let left = (self.b.len() - self.pos) as u64;
        if n > left {
            return Err(format!("length {n} runs past the end ({left} bytes left)"));
        }
        let s = &self.b[self.pos..self.pos + n as usize];
        self.pos += n as usize;
        Ok(s)
    }
    /// Next field: (number, wire type, payload for wire type 2 / value for 0).
    fn field(&mut self) -> Result<(u64, Value<'a>), String> {
        let key = self.varint()?;
        let num = key >> 3;
        if num == 0 {
            return Err("field number 0".into());
        }
        let v = match key & 7 {
            0 => Value::Varint(self.varint()?),
            1 => {
                self.take(8)?;
                Value::Skipped
            }
            2 => {
                let n = self.varint()?;
                Value::Bytes(self.take(n)?)
            }
            5 => {
                self.take(4)?;
                Value::Skipped
            }
            w => return Err(format!("unsupported wire type {w}")),
        };
        Ok((num, v))
    }
}
enum Value<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Skipped,
}

fn tensor<'a>(b: &'a [u8]) -> Result<(String, Entry<'a>), String> {
    let mut c = Cursor { b, pos: 0 };
    let (mut dims, mut dtype, mut name) = (Vec::new(), None, None);
    let (mut raw, mut floats): (Option<&[u8]>, Option<&[u8]>) = (None, None);
    while !c.done() {
        match c.field()? {
            (1, Value::Varint(d)) => dims.push(d),
            (1, Value::Bytes(p)) => {
                let mut pc = Cursor { b: p, pos: 0 };
                while !pc.done() {
                    dims.push(pc.varint()?);
                }
            }
            (2, Value::Varint(t)) => dtype = Some(t),
            (8, Value::Bytes(n)) => {
                name = Some(
                    std::str::from_utf8(n)
                        .map_err(|_| "tensor name is not UTF-8")?
                        .to_owned(),
                )
            }
            (4, Value::Bytes(p)) => {
                if floats.replace(p).is_some() {
                    return Err("float_data twice".into());
                }
            }
            (9, Value::Bytes(p)) => {
                if raw.replace(p).is_some() {
                    return Err("raw_data twice".into());
                }
            }
            (13, _) => return Err("external_data".into()),
            (14, Value::Varint(0)) => {}
            (14, _) => return Err("tensor data is stored outside the file".into()),
            (3 | 5 | 6 | 7 | 10 | 11 | 12 | 16, _) | (15.., _) => {} // typed arrays we do not take, doc_string, metadata...
            (n @ (1 | 2 | 4 | 8 | 9), _) => {
                return Err(format!("tensor field {n} has the wrong wire type"))
            }
            _ => {}
        }
        if dims.len() > MAX_RANK {
            return Err("rank over 8".into());
        }
    }
    let name = name.ok_or("tensor without a name")?;
    if dtype != Some(1) {
        return Err(format!("{name}: data type {dtype:?} is not float32"));
    }
    let mut n = 1u64;
    for &d in &dims {
        n = n
            .checked_mul(d)
            .filter(|n| *n <= MAX_ELEMENTS)
            .ok_or_else(|| format!("{name}: dims {dims:?} too large"))?;
    }
    let data = match (raw, floats) {
        (Some(r), None) => r,
        (None, Some(f)) => f,
        _ => {
            return Err(format!(
                "{name}: needs exactly one of raw_data and float_data"
            ))
        }
    };
    if data.len() as u64 != 4 * n {
        return Err(format!(
            "{name}: {} data bytes for dims {dims:?}",
            data.len()
        ));
    }
    Ok((
        name,
        Entry {
            dims: dims.into_iter().map(|d| d as usize).collect(),
            data,
        },
    ))
}

pub fn parse(bytes: &[u8]) -> Result<Initializers<'_>, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(format!(
            "{} bytes is over the {MAX_FILE_BYTES} byte limit",
            bytes.len()
        ));
    }
    let mut model = Cursor { b: bytes, pos: 0 };
    let mut tensors = HashMap::new();
    let mut graphs = 0;
    while !model.done() {
        if let (7, Value::Bytes(g)) = model.field()? {
            graphs += 1;
            if graphs > 1 {
                return Err("more than one graph".into());
            }
            let mut graph = Cursor { b: g, pos: 0 };
            while !graph.done() {
                if let (5, Value::Bytes(t)) = graph.field()? {
                    let (name, e) = tensor(t)?;
                    if tensors.len() >= MAX_TENSORS {
                        return Err("too many initializers".into());
                    }
                    if tensors.insert(name.clone(), e).is_some() {
                        return Err(format!("{name}: duplicate initializer"));
                    }
                }
            }
        }
    }
    if graphs == 0 {
        return Err("no graph in the file (not an ONNX model)".into());
    }
    Ok(Initializers { tensors })
}

impl Initializers<'_> {
    /// The tensor `name`, which must have exactly `shape`.
    pub fn f32(&self, name: &str, shape: &[usize]) -> Result<Vec<f32>, String> {
        let e = self
            .tensors
            .get(name)
            .ok_or_else(|| format!("missing tensor {name}"))?;
        if e.dims != shape {
            return Err(format!("{name}: shape {:?}, expected {shape:?}", e.dims));
        }
        Ok(e.data
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect())
    }
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.tensors.keys()
    }
}
