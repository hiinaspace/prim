//! A thin command-line front for `prim-update`, for tests that need a real process: its own pid,
//! its own exit. It is not part of any package.
//!
//! prim-update-driver MODE [options]
//!   MODE   start [--wait-bg SECS] | update [--check] | detect
//!   --keys FILE (one public key per line) --feed URL --channel C --pack P --current V
//!   [--meta-ms N] [--pkg-ms N] [--overall-ms N] [--apply-ms N]
//! `$APPIMAGE` is read from the environment, the way `prim` reads it.

use std::time::{Duration, Instant};

use prim_update::{Config, Install, Timeouts};

fn main() {
    let mut a: Vec<String> = std::env::args().skip(1).collect();
    if a.is_empty() {
        eprintln!("usage: prim-update-driver MODE [options]");
        std::process::exit(2);
    }
    let mode = a.remove(0);
    let mut opt = |name: &str| -> Option<String> {
        let i = a.iter().position(|x| x == name)?;
        a.remove(i);
        Some(a.remove(i))
    };
    let flag = |a: &mut Vec<String>, name: &str| -> bool {
        match a.iter().position(|x| x == name) {
            Some(i) => {
                a.remove(i);
                true
            }
            None => false,
        }
    };
    let need = |v: Option<String>, n: &str| v.unwrap_or_else(|| panic!("missing {n}"));
    let keys = need(opt("--keys"), "--keys");
    let feed = need(opt("--feed"), "--feed");
    let channel = need(opt("--channel"), "--channel");
    let pack = need(opt("--pack"), "--pack");
    let current = need(opt("--current"), "--current");
    let ms = |v: Option<String>, d: u64| Duration::from_millis(v.and_then(|x| x.parse().ok()).unwrap_or(d));
    let d = Timeouts::default();
    let timeouts = Timeouts {
        metadata_request: ms(opt("--meta-ms"), d.metadata_request.as_millis() as u64),
        package_request: ms(opt("--pkg-ms"), d.package_request.as_millis() as u64),
        overall: ms(opt("--overall-ms"), d.overall.as_millis() as u64),
        apply: ms(opt("--apply-ms"), d.apply.as_millis() as u64),
    };
    let wait_bg = opt("--wait-bg").and_then(|v| v.parse::<u64>().ok());
    let check_only = flag(&mut a, "--check");
    let cfg = Config {
        keys: std::fs::read_to_string(&keys).expect("keys file").lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect(),
        feed: feed.parse().expect("feed url"),
        channel,
        pack_id: pack,
        current: current.parse().expect("version"),
        exe: std::env::current_exe().expect("current_exe"),
        appimage: std::env::var_os("APPIMAGE").map(Into::into),
        timeouts,
    };
    let code = match mode.as_str() {
        "start" => {
            let t0 = Instant::now();
            let bg = prim_update::spawn(cfg);
            println!("STARTED ms={}", t0.elapsed().as_millis());
            if let (Some(bg), Some(w)) = (bg, wait_bg) {
                match bg.finish(Duration::from_secs(w)) {
                    Some(Ok(o)) => println!("BACKGROUND ok {o:?}"),
                    Some(Err(e)) => println!("BACKGROUND err {:?} {e}", e.kind),
                    None => println!("BACKGROUND still-running"),
                }
            }
            0
        }
        "update" => match prim_update::update_now(&cfg, check_only) {
            Ok(o) => {
                println!("OUTCOME {o:?}");
                0
            }
            Err(e) => {
                println!("ERROR {:?} {e}", e.kind);
                1
            }
        },
        "detect" => match Install::detect(&cfg) {
            Ok(i) => {
                println!("OK {}", i.image.display());
                0
            }
            Err(e) => {
                println!("REFUSED {:?} {e}", e.kind);
                1
            }
        },
        other => {
            eprintln!("unknown mode {other}");
            2
        }
    };
    std::process::exit(code);
}
