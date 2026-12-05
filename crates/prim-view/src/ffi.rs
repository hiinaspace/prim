//! C ABI for the WebAssembly build: JSON in, JSON out, through linear memory.
//!
//! JS calls `pv_alloc`, writes a request, calls `pv_call(ptr, len)` (which returns the length of
//! the answer), reads it at `pv_result()`, and frees the request with `pv_free`.
//! Requests: {"op":"view","reports":..,"ui":..} -> UiTree,
//!           {"op":"update","reports":..,"ui":..,"event":..} -> {"ui":..,"intents":[..]},
//!           {"op":"phase","reports":..} -> {"phase":".."}.

use crate::{model::*, update, view};
use serde::Deserialize;
use std::cell::RefCell;

thread_local! { static RESULT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) }; }

#[derive(Deserialize)]
struct Req {
    op: String,
    #[serde(default)]
    reports: Reports,
    #[serde(default)]
    ui: UiState,
    event: Option<Event>,
}

fn run(input: &[u8]) -> Result<Vec<u8>, String> {
    let req: Req = serde_json::from_slice(input).map_err(|e| e.to_string())?;
    let out = match req.op.as_str() {
        "view" => serde_json::to_vec(&view::view(&req.reports, &req.ui)),
        "update" => {
            let ev = req.event.ok_or("update needs an event")?;
            let (ui, intents) = update::update(req.ui, &req.reports, ev);
            serde_json::to_vec(&serde_json::json!({ "ui": ui, "intents": intents }))
        }
        "phase" => serde_json::to_vec(&serde_json::json!({ "phase": view::phase(&req.reports).name() })),
        other => return Err(format!("unknown op {other}")),
    };
    out.map_err(|e| e.to_string())
}

#[no_mangle]
pub extern "C" fn pv_alloc(len: usize) -> *mut u8 {
    let mut v = Vec::<u8>::with_capacity(len.max(1));
    let p = v.as_mut_ptr();
    std::mem::forget(v);
    p
}

/// # Safety
/// `ptr` and `cap` must come from `pv_alloc(cap)`.
#[no_mangle]
pub unsafe extern "C" fn pv_free(ptr: *mut u8, cap: usize) {
    drop(Vec::from_raw_parts(ptr, 0, cap.max(1)));
}

/// # Safety
/// `ptr..ptr+len` must be bytes written into memory from `pv_alloc`.
#[no_mangle]
pub unsafe extern "C" fn pv_call(ptr: *const u8, len: usize) -> usize {
    let input = std::slice::from_raw_parts(ptr, len);
    let bytes = run(input).unwrap_or_else(|e| serde_json::to_vec(&serde_json::json!({ "error": e })).unwrap_or_default());
    RESULT.with(|r| {
        *r.borrow_mut() = bytes;
        r.borrow().len()
    })
}

#[no_mangle]
pub extern "C" fn pv_result() -> *const u8 {
    RESULT.with(|r| r.borrow().as_ptr())
}
