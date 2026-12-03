// Shared helpers for the vector tests (included with `mod common;`).
#![allow(dead_code)]

use serde_json::Value;
use std::path::{Path, PathBuf};

pub fn dir(kind: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors")
        .join(kind)
}

pub fn load(kind: &str) -> Vec<(String, Vec<Value>)> {
    let mut out = Vec::new();
    let mut paths: Vec<_> = std::fs::read_dir(dir(kind))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    paths.sort();
    for p in paths {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        let name = p.file_stem().unwrap().to_string_lossy().into_owned();
        out.push((name, v.as_array().unwrap().clone()));
    }
    out
}

/// "YYYY-MM-DDTHH:MM:SS.mmmZ" to milliseconds since the epoch.
pub fn ms(ts: &str) -> i64 {
    let n = |a: usize, b: usize| ts[a..b].parse::<i64>().unwrap();
    let (y, m, d) = (n(0, 4), n(5, 7), n(8, 10));
    let (hh, mm, ss, mss) = (n(11, 13), n(14, 16), n(17, 19), n(20, 23));
    // days_from_civil (Howard Hinnant)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    ((days * 24 + hh) * 60 + mm) * 60_000 + ss * 1000 + mss
}

pub fn ops(entries: &[Value]) -> Vec<(Value, i64)> {
    entries
        .iter()
        .map(|e| (e["operation"].clone(), ms(e["createdAt"].as_str().unwrap())))
        .collect()
}

pub fn is_legacy(entries: &[Value]) -> bool {
    entries[0]["operation"]["type"] == "create"
}
