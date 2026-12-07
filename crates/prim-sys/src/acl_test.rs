//! Test-only: read a path's DACL with PowerShell, so the tests do not share code (or
//! mistakes) with the production ACL writer.
#![cfg(all(test, windows))]

use std::path::Path;
use std::process::Command;

pub struct Report {
    /// The DACL does not inherit from the parent.
    pub protected: bool,
    /// `(sid, "Allow"|"Deny")` for every entry.
    pub entries: Vec<(String, String)>,
}

fn ps(script: &str) -> String {
    let o = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", script]).output().unwrap();
    assert!(o.status.success(), "powershell: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub fn current_sid() -> String {
    ps("[Security.Principal.WindowsIdentity]::GetCurrent().User.Value").trim().to_string()
}

pub fn report(p: &Path) -> Report {
    let path = p.display().to_string().replace('\'', "''");
    let out = ps(&format!(
        "$a = Get-Acl -LiteralPath '{path}'; 'protected=' + $a.AreAccessRulesProtected; \
         $a.GetAccessRules($true,$true,[Security.Principal.SecurityIdentifier]) | ForEach-Object {{ 'ace=' + $_.IdentityReference.Value + ' ' + $_.AccessControlType }}"
    ));
    let mut r = Report { protected: false, entries: vec![] };
    for l in out.lines().map(str::trim) {
        if let Some(v) = l.strip_prefix("protected=") {
            r.protected = v == "True";
        } else if let Some(v) = l.strip_prefix("ace=") {
            let (s, t) = v.split_once(' ').unwrap();
            r.entries.push((s.into(), t.into()));
        }
    }
    r
}

/// Grant Everyone full control of `dir` (inherited by its children).
pub fn grant_everyone(dir: &Path) {
    let o = Command::new("icacls").arg(dir).args(["/grant", "*S-1-1-0:(OI)(CI)(F)"]).output().unwrap();
    assert!(o.status.success(), "icacls: {}", String::from_utf8_lossy(&o.stdout));
}
