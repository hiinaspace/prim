// SPDX-License-Identifier: Apache-2.0
//! Minimal safetensors reader: 8-byte LE header length, JSON header, raw little-endian data.
use serde_json::Value;
use std::collections::HashMap;

pub struct Tensors<'a> {
    data: &'a [u8],
    index: HashMap<String, (Vec<usize>, usize, usize)>,
}

pub fn parse(bytes: &[u8]) -> Result<Tensors<'_>, String> {
    let n = u64::from_le_bytes(bytes.get(..8).ok_or("short file")?.try_into().unwrap()) as usize;
    let header = bytes
        .get(8..8usize.checked_add(n).ok_or("bad header length")?)
        .ok_or("truncated header")?;
    let data = &bytes[8 + n..];
    let json: Value = serde_json::from_slice(header).map_err(|e| e.to_string())?;
    let mut index = HashMap::new();
    for (name, v) in json.as_object().ok_or("header is not an object")? {
        if name == "__metadata__" {
            continue;
        }
        if v["dtype"] != "F32" {
            return Err(format!("{name}: dtype {} is not F32", v["dtype"]));
        }
        let shape = v["shape"]
            .as_array()
            .ok_or("no shape")?
            .iter()
            .map(|d| d.as_u64().unwrap_or(0) as usize)
            .collect();
        let off = v["data_offsets"].as_array().ok_or("no offsets")?;
        let (a, b) = (
            off[0].as_u64().ok_or("offset")? as usize,
            off[1].as_u64().ok_or("offset")? as usize,
        );
        if a > b || b > data.len() {
            return Err(format!("{name}: data out of range"));
        }
        index.insert(name.clone(), (shape, a, b));
    }
    Ok(Tensors { data, index })
}

impl Tensors<'_> {
    pub fn f32(&self, name: &str, shape: &[usize]) -> Result<Vec<f32>, String> {
        let (s, a, b) = self
            .index
            .get(name)
            .ok_or_else(|| format!("missing tensor {name}"))?;
        if s != shape {
            return Err(format!("{name}: shape {s:?}, expected {shape:?}"));
        }
        let raw = &self.data[*a..*b];
        if raw.len() != 4 * shape.iter().product::<usize>() {
            return Err(format!("{name}: byte length mismatch"));
        }
        Ok(raw
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
            .collect())
    }
    /// Any shape, for test fixtures.
    pub fn any_f32(&self, name: &str) -> Result<(Vec<usize>, Vec<f32>), String> {
        let (s, _, _) = self
            .index
            .get(name)
            .ok_or_else(|| format!("missing tensor {name}"))?;
        Ok((s.clone(), self.f32(name, s)?))
    }
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.index.keys()
    }
}
