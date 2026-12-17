//! The ONNX initializer reader: real file, hand-built protobuf, and hostile input.
use prim_viseme::onnx;

fn varint(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}
fn field(num: u32, wire: u8, payload: &[u8], out: &mut Vec<u8>) {
    varint(((num as u64) << 3) | wire as u64, out);
    if wire == 2 {
        varint(payload.len() as u64, out);
    }
    out.extend_from_slice(payload);
}
/// ModelProto { graph (7) { initializer (5) { dims, data_type, name, raw_data } } }
fn model(
    name: &str,
    dims: &[u64],
    dtype: u64,
    raw: &[u8],
    extra: &[(u32, u8, Vec<u8>)],
) -> Vec<u8> {
    let mut t = Vec::new();
    for d in dims {
        let mut v = Vec::new();
        varint(*d, &mut v);
        field(1, 0, &v, &mut t);
    }
    let mut v = Vec::new();
    varint(dtype, &mut v);
    field(2, 0, &v, &mut t);
    field(8, 2, name.as_bytes(), &mut t);
    field(9, 2, raw, &mut t);
    for (n, w, p) in extra {
        field(*n, *w, p, &mut t);
    }
    let mut g = Vec::new();
    field(5, 2, &t, &mut g);
    let mut m = Vec::new();
    field(1, 0, &[8], &mut m); // ir_version, ignored
    field(7, 2, &g, &mut m);
    m
}
fn f32s(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

#[test]
fn reads_the_shipped_model() {
    let bytes = std::fs::read(crate::common::model_path()).unwrap();
    let t = onnx::parse(&bytes).unwrap();
    assert_eq!(t.names().count(), 88);
    let mean = t.f32("m.cmvn.mean", &[80]).unwrap();
    assert!((mean[0] - -11.476527).abs() < 1e-6, "{}", mean[0]);
    assert_eq!(
        t.f32("onnx::MatMul_401", &[256, 15]).unwrap().len(),
        256 * 15
    );
    assert!(t.f32("m.blocks.9.pw1.weight", &[512, 256, 1]).is_ok());
    assert!(
        t.f32("m.blocks.9.pw1.weight", &[256, 512, 1]).is_err(),
        "shape is checked"
    );
    assert!(t.f32("no.such", &[1]).is_err());
}

#[test]
fn reads_raw_data_and_float_data_and_skips_unknown_fields() {
    let raw = model(
        "w",
        &[2, 2],
        1,
        &f32s(&[1.0, 2.0, 3.0, 4.5]),
        &[
            (100, 0, vec![7]),
            (101, 2, vec![1, 2, 3]),
            (102, 5, vec![0; 4]),
            (103, 1, vec![0; 8]),
        ],
    );
    assert_eq!(
        onnx::parse(&raw).unwrap().f32("w", &[2, 2]).unwrap(),
        vec![1.0, 2.0, 3.0, 4.5]
    );
    // float_data (field 4, packed) instead of raw_data
    let mut t = Vec::new();
    field(1, 0, &[2], &mut t);
    field(2, 0, &[1], &mut t);
    field(8, 2, b"w", &mut t);
    field(4, 2, &f32s(&[0.5, -1.0]), &mut t);
    let mut g = Vec::new();
    field(5, 2, &t, &mut g);
    let mut m = Vec::new();
    field(7, 2, &g, &mut m);
    assert_eq!(
        onnx::parse(&m).unwrap().f32("w", &[2]).unwrap(),
        vec![0.5, -1.0]
    );
}

#[test]
fn rejects_unexpected_tensors() {
    let ok = f32s(&[1.0, 2.0]);
    assert!(
        onnx::parse(&model("w", &[2], 7, &ok, &[])).is_err(),
        "int64 tensor"
    );
    assert!(
        onnx::parse(&model("w", &[3], 1, &ok, &[])).is_err(),
        "length disagrees with dims"
    );
    assert!(
        onnx::parse(&model("w", &[2], 1, &ok[..7], &[])).is_err(),
        "raw_data not a multiple of 4"
    );
    assert!(
        onnx::parse(&model("w", &[2], 1, &ok, &[(14, 0, vec![1])])).is_err(),
        "external data"
    );
    assert!(
        onnx::parse(&model("w", &[u64::MAX], 1, &ok, &[])).is_err(),
        "absurd dims"
    );
    assert!(
        onnx::parse(&model("w", &[1 << 40], 1, &ok, &[])).is_err(),
        "oversized tensor"
    );
    let mut dup = model("w", &[2], 1, &ok, &[]);
    dup.extend(model("w", &[2], 1, &ok, &[]));
    assert!(onnx::parse(&dup).is_err(), "duplicate name");
}

#[test]
fn hostile_bytes_never_panic() {
    let bytes = std::fs::read(crate::common::model_path()).unwrap();
    // every truncation of the head of the file, plus a few byte-flipped copies
    for n in (0..4096).chain([bytes.len() / 2, bytes.len() - 1]) {
        let _ = onnx::parse(&bytes[..n]);
    }
    let mut x = 0x9e3779b9u32;
    for _ in 0..200 {
        let mut b = bytes[..8192].to_vec();
        for _ in 0..8 {
            x = x.wrapping_mul(1664525).wrapping_add(1013904223);
            let i = (x >> 8) as usize % b.len();
            b[i] ^= (x & 0xff) as u8 | 1;
        }
        let _ = onnx::parse(&b);
    }
    assert!(
        onnx::parse(&bytes[..bytes.len() - 1]).is_err(),
        "a truncated file is an error"
    );
}
