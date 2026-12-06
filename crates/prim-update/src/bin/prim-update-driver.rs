//! A thin command-line front for `prim-update`, for tests that need a real process: its own pid,
//! its own parent chain, its own exit. It is not part of any package.
//!
//! prim-update-driver MODE [options]
//!   MODE   start [--wait-bg SECS] | update [--check] | check | apply | detect
//!   --root FILE --feed URL --channel C --pack P --current V [--fuse PATH]
//!   [--meta-ms N] [--pkg-ms N] [--overall-ms N] [--apply-ms N] [--lock-ms N]
//! `$APPIMAGE` and `$APPDIR` are read from the environment, the way `prim` reads them.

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
    let root = need(opt("--root"), "--root");
    let feed = need(opt("--feed"), "--feed");
    let channel = need(opt("--channel"), "--channel");
    let pack = need(opt("--pack"), "--pack");
    let current = need(opt("--current"), "--current");
    let fuse = opt("--fuse").unwrap_or_else(|| "/dev/fuse".into());
    let ms = |v: Option<String>, d: u64| Duration::from_millis(v.and_then(|x| x.parse().ok()).unwrap_or(d));
    let d = Timeouts::default();
    let timeouts = Timeouts {
        metadata_request: ms(opt("--meta-ms"), d.metadata_request.as_millis() as u64),
        package_request: ms(opt("--pkg-ms"), d.package_request.as_millis() as u64),
        overall: ms(opt("--overall-ms"), d.overall.as_millis() as u64),
        apply: ms(opt("--apply-ms"), d.apply.as_millis() as u64),
        lock_wait: ms(opt("--lock-ms"), d.lock_wait.as_millis() as u64),
        start_apply: ms(opt("--start-apply-ms"), d.start_apply.as_millis() as u64),
        offline_grace: ms(opt("--grace-ms"), d.offline_grace.as_millis() as u64),
    };
    let built_at = opt("--built-at");
    let wait_bg = opt("--wait-bg").and_then(|v| v.parse::<u64>().ok());
    let check_only = flag(&mut a, "--check");
    let cfg = Config {
        root_json: std::fs::read(&root).expect("root file"),
        feed: feed.parse().expect("feed url"),
        channel,
        pack_id: pack,
        current: current.parse().expect("version"),
        exe: std::env::current_exe().expect("current_exe"),
        appimage: std::env::var_os("APPIMAGE").map(Into::into),
        appdir: std::env::var_os("APPDIR").map(Into::into),
        fuse_dev: fuse.into(),
        timeouts,
        built_at,
    };
    let code = match mode.as_str() {
        "start" => {
            let t0 = Instant::now();
            let s = prim_update::on_start(cfg);
            let ms = t0.elapsed().as_millis();
            match &s.applied {
                Some((v, _)) => println!("STARTED ms={ms} applied={v}"),
                None => println!("STARTED ms={ms} applied=none"),
            }
            if let (Some(bg), Some(w)) = (s.background, wait_bg) {
                match bg.finish(Duration::from_secs(w)) {
                    Some(Ok(o)) => println!("BACKGROUND ok {o:?}"),
                    Some(Err(e)) => println!("BACKGROUND err {:?} {e}", e.kind),
                    None => println!("BACKGROUND still-running"),
                }
            }
            0
        }
        "update" => match prim_update::update_now(&cfg, check_only) {
            Ok(r) => {
                println!("REPORT {r:?}");
                0
            }
            Err(e) => {
                println!("ERROR {:?} {e}", e.kind);
                1
            }
        },
        "check" => match Install::detect(&cfg).and_then(|i| prim_update::check_blocking(&cfg, &i, check_only, cfg.timeouts.lock_wait)) {
            Ok(o) => {
                println!("OUTCOME {o:?}");
                0
            }
            Err(e) => {
                println!("ERROR {:?} {e}", e.kind);
                1
            }
        },
        "apply" => match Install::detect(&cfg).and_then(|i| prim_update::apply_staged(&cfg, &i, cfg.timeouts.lock_wait)) {
            Ok(v) => {
                println!("APPLIED {v:?}");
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
