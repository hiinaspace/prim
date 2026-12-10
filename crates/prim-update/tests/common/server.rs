//! A plain-HTTP static file server on loopback, with faults a test can switch on per path prefix.
//! It runs as threads of the test process, so it ends with the test.

#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug)]
pub enum Behavior {
    NotFound,
    /// Send the headers, then `n` bytes every `tick`.
    Trickle(usize, Duration),
    /// Accept, read the request, never answer.
    Hang,
    /// Serve these bytes instead of the file (same length claimed as the replacement).
    Replace(Vec<u8>),
}

struct Shared {
    root: PathBuf,
    rules: Mutex<Vec<(String, Behavior)>>,
    log: Mutex<Vec<String>>,
}

pub struct Server {
    pub url: String,
    shared: Arc<Shared>,
}

impl Server {
    pub fn start(root: PathBuf) -> Server {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let shared = Arc::new(Shared { root, rules: Mutex::new(Vec::new()), log: Mutex::new(Vec::new()) });
        let s2 = shared.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let s = s2.clone();
                std::thread::spawn(move || handle(c, &s));
            }
        });
        Server { url: format!("http://127.0.0.1:{port}/feed/"), shared }
    }

    /// The directory served as `/feed/`.
    pub fn dir(&self) -> PathBuf {
        self.shared.root.clone()
    }

    /// Apply `b` to every request whose path (below `/feed/`) starts with `prefix`. Newest rule first.
    pub fn rule(&self, prefix: &str, b: Behavior) {
        self.shared.rules.lock().unwrap().insert(0, (prefix.to_string(), b));
    }

    pub fn clear_rules(&self) {
        self.shared.rules.lock().unwrap().clear();
    }

    pub fn requests(&self) -> Vec<String> {
        self.shared.log.lock().unwrap().clone()
    }
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 3 <= b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn handle(mut c: TcpStream, s: &Shared) {
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16384 {
        match c.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => head.extend_from_slice(&buf[..n]),
        }
    }
    let text = String::from_utf8_lossy(&head).to_string();
    let path = text.split_whitespace().nth(1).unwrap_or("/").split('?').next().unwrap().to_string();
    let rel = pct_decode(path.strip_prefix("/feed/").unwrap_or(""));
    s.log.lock().unwrap().push(rel.clone());
    let rule = s.rules.lock().unwrap().iter().find(|(p, _)| rel.starts_with(p.as_str())).map(|(_, b)| b.clone());
    let not_found = |c: &mut TcpStream| {
        let _ = c.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    };
    if rel.contains("..") {
        return not_found(&mut c);
    }
    if let Some(Behavior::NotFound) = rule {
        return not_found(&mut c);
    }
    if let Some(Behavior::Hang) = rule {
        std::thread::sleep(Duration::from_secs(600));
        return;
    }
    let body = match &rule {
        Some(Behavior::Replace(b)) => b.clone(),
        _ => match std::fs::read(s.root.join(&rel)) {
            Ok(b) => b,
            Err(_) => return not_found(&mut c),
        },
    };
    let _ = c.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
    match rule {
        Some(Behavior::Trickle(n, tick)) => {
            for chunk in body.chunks(n.max(1)) {
                if c.write_all(chunk).is_err() || c.flush().is_err() {
                    return;
                }
                std::thread::sleep(tick);
            }
        }
        _ => {
            let _ = c.write_all(&body);
        }
    }
}
