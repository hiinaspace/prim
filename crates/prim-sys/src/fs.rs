//! File-system seams: private modes, single-instance locks, positioned reads.
//!
//! Windows has no mode bits. The "private" helpers there are real: they set a protected
//! DACL that admits only the current user (`restrict_*`, `create_private_new`, and a newly
//! created `private_dir`), and `private_dir` refuses an existing directory whose DACL lets
//! another account list, add to, delete from or re-ACL it. A secret is never placed in a
//! directory that only happens to be private because the profile it sits in is.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// Create `dir` (and parents) and make it owner-only (`0700` on Linux).
///
/// Windows: a directory made here gets an owner-only protected DACL; one that already
/// exists is verified and refused (`PermissionDenied`) if another account has access.
pub fn private_dir(dir: &Path) -> io::Result<()> {
    imp::private_dir(dir)
}

/// Create a new file, failing if it exists, readable and writable by the owner only from
/// the moment it exists (`0600`; Windows: owner-only protected DACL set at creation).
pub fn create_private_new(path: &Path) -> io::Result<File> {
    imp::create_private_new(path)
}

/// Create one directory, failing with `AlreadyExists` if the name is taken by anything (a
/// directory, a file, a symlink), owner-only from the moment it exists. The parent must exist.
pub fn create_private_new_dir(path: &Path) -> io::Result<()> {
    imp::create_private_new_dir(path)
}

/// Owner-only directory permissions (`0700`).
pub fn restrict_dir(dir: &Path) -> io::Result<()> {
    imp::set_mode(dir, 0o700)
}

/// Owner-only file permissions (`0600`).
pub fn restrict_file(path: &Path) -> io::Result<()> {
    imp::set_mode(path, 0o600)
}

/// Make files opened with `opts` get `mode` when created (ignored on Windows).
pub fn create_mode(opts: &mut OpenOptions, mode: u32) -> &mut OpenOptions {
    imp::create_mode(opts, mode)
}

/// Take a process-lifetime exclusive lock on `path` (created if absent). `None` when
/// another process holds it. The lock goes with the returned file.
pub fn lock_exclusive(path: &Path) -> Option<File> {
    imp::lock_exclusive(path)
}

/// Fill `buf` from `file` at `offset`, without moving a shared cursor.
pub fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
    imp::read_exact_at(file, buf, offset)
}

/// Write all of `buf` to `file` at `offset`, without moving a shared cursor.
pub fn write_all_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
    imp::write_all_at(file, buf, offset)
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::fs::{FileExt, OpenOptionsExt, PermissionsExt};

    pub fn set_mode(p: &Path, mode: u32) -> io::Result<()> {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode))
    }

    pub fn private_dir(dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        restrict_dir(dir)
    }

    pub fn create_private_new(path: &Path) -> io::Result<File> {
        OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)
    }

    pub fn create_private_new_dir(path: &Path) -> io::Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(path)
    }

    pub fn create_mode(o: &mut OpenOptions, mode: u32) -> &mut OpenOptions {
        o.mode(mode)
    }

    pub fn lock_exclusive(path: &Path) -> Option<File> {
        use std::os::fd::AsRawFd;
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let f = OpenOptions::new().create(true).truncate(false).write(true).open(path).ok()?;
        // SAFETY: flock on a descriptor we own.
        (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(f)
    }

    pub fn read_exact_at(f: &File, buf: &mut [u8], off: u64) -> io::Result<()> {
        f.read_exact_at(buf, off)
    }

    pub fn write_all_at(f: &File, buf: &[u8], off: u64) -> io::Result<()> {
        f.write_all_at(buf, off)
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::os::windows::fs::{FileExt, OpenOptionsExt};

    /// Only the owner-only modes mean something here; they are applied for real.
    pub fn set_mode(p: &Path, mode: u32) -> io::Result<()> {
        if mode & 0o077 == 0 {
            acl::set_owner_only(p, p.is_dir())
        } else {
            Ok(())
        }
    }

    pub fn private_dir(dir: &Path) -> io::Result<()> {
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match acl::create_owner_only_dir(dir) {
            // Ours, with our DACL; what remains is whether its ancestors can be abused.
            Ok(()) => acl::verify_ancestors(dir, &acl::user_sid()?),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => acl::verify_private_dir(dir),
            Err(e) => Err(e),
        }
    }

    pub fn create_private_new(path: &Path) -> io::Result<File> {
        acl::create_owner_only_file(path)
    }

    pub fn create_private_new_dir(path: &Path) -> io::Result<()> {
        acl::create_owner_only_dir(path)
    }

    pub fn create_mode(o: &mut OpenOptions, _: u32) -> &mut OpenOptions {
        o
    }

    /// Try to lock byte 0 of `f` exclusively without waiting. `LockFileEx` locks belong to
    /// the handle, die with it (including when the process crashes), and do not stop
    /// anyone else merely opening or reading the file, as a scanner or backup tool does.
    fn try_lock(f: &File) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY};
        use windows_sys::Win32::System::IO::OVERLAPPED;
        // SAFETY: a valid file handle and a zeroed OVERLAPPED (offset 0), which LockFileEx
        // only reads when the call is synchronous.
        unsafe {
            let mut ov: OVERLAPPED = std::mem::zeroed();
            LockFileEx(f.as_raw_handle() as _, LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, &mut ov) != 0
        }
    }

    pub fn lock_exclusive(path: &Path) -> Option<File> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let f = OpenOptions::new().create(true).truncate(false).read(true).write(true)
            // No FILE_SHARE_DELETE: while the lock is held the file cannot be renamed or
            // deleted out from under the holder, so a replacement cannot be locked beside it.
            .share_mode(3)
            .open(path)
            .ok()?;
        try_lock(&f).then_some(f)
    }

    pub fn read_exact_at(f: &File, mut buf: &mut [u8], mut off: u64) -> io::Result<()> {
        while !buf.is_empty() {
            match f.seek_read(buf, off)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => {
                    buf = &mut buf[n..];
                    off += n as u64;
                }
            }
        }
        Ok(())
    }

    pub fn write_all_at(f: &File, mut buf: &[u8], mut off: u64) -> io::Result<()> {
        while !buf.is_empty() {
            match f.seek_write(buf, off)? {
                0 => return Err(io::ErrorKind::WriteZero.into()),
                n => {
                    buf = &buf[n..];
                    off += n as u64;
                }
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
pub(crate) mod acl {
    use std::fs::File;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use std::path::Path;
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, ERROR_ALREADY_EXISTS, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW,
        SetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        GetAce, GetAclInformation, GetSecurityDescriptorDacl, GetTokenInformation, TokenUser,
        AclSizeInformation, ACL, ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::{CreateDirectoryW, CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(Some(0)).collect()
    }

    fn last() -> io::Error {
        io::Error::last_os_error()
    }

    unsafe fn sid_string(sid: *mut std::ffi::c_void) -> io::Result<String> {
        let mut w: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(sid, &mut w) == 0 {
            return Err(last());
        }
        let mut n = 0;
        while *w.add(n) != 0 {
            n += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(w, n));
        LocalFree(w as _);
        Ok(s)
    }

    /// The user SID of a token, as `S-1-5-21-...`.
    ///
    /// # Safety
    /// `tok` must be a valid token handle opened with `TOKEN_QUERY`.
    unsafe fn token_user(tok: HANDLE) -> io::Result<String> {
        let mut len = 0u32;
        GetTokenInformation(tok, TokenUser, std::ptr::null_mut(), 0, &mut len);
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        if GetTokenInformation(tok, TokenUser, buf.as_mut_ptr() as _, len, &mut len) == 0 {
            return Err(last());
        }
        sid_string((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid)
    }

    /// The current user's SID in `S-1-5-21-...` form.
    pub fn user_sid() -> io::Result<String> {
        // SAFETY: standard token query on our own process.
        unsafe {
            let mut tok: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
                return Err(last());
            }
            let r = token_user(tok);
            CloseHandle(tok);
            r
        }
    }

    /// The user SID that process `pid` runs as. Needs only limited query rights, which any
    /// process of the same user grants and which a process of another user may refuse (that
    /// refusal is an error here, and callers treat an error as "not us").
    pub fn process_user_sid(pid: u32) -> io::Result<String> {
        // SAFETY: open, query, close.
        unsafe {
            // SYNCHRONIZE (0x100000) so a process that has already exited can be told apart.
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | 0x0010_0000, 0, pid);
            if p.is_null() {
                return Err(last());
            }
            // An exited process's number may name something else by now; its token is no evidence.
            if windows_sys::Win32::System::Threading::WaitForSingleObject(p, 0) != windows_sys::Win32::Foundation::WAIT_TIMEOUT {
                CloseHandle(p);
                return Err(io::Error::new(io::ErrorKind::NotFound, format!("process {pid} has exited")));
            }
            let mut tok: HANDLE = std::ptr::null_mut();
            let r = if OpenProcessToken(p, TOKEN_QUERY, &mut tok) == 0 {
                Err(last())
            } else {
                let r = token_user(tok);
                CloseHandle(tok);
                r
            };
            CloseHandle(p);
            r
        }
    }

    /// A security descriptor (freed on drop) that allows the current user everything and
    /// nobody else anything, with inheritance from the parent switched off.
    pub(crate) struct Sd(pub(crate) PSECURITY_DESCRIPTOR);

    impl Drop for Sd {
        fn drop(&mut self) {
            // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
            unsafe { LocalFree(self.0 as _) };
        }
    }

    pub(crate) fn owner_only(dir: bool) -> io::Result<Sd> {
        let sid = user_sid()?;
        let sddl = if dir { format!("D:P(A;OICI;FA;;;{sid})") } else { format!("D:P(A;;FA;;;{sid})") };
        let w = wide(std::ffi::OsStr::new(&sddl));
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: NUL-terminated SDDL; the output pointer is valid.
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
            return Err(last());
        }
        Ok(Sd(sd))
    }

    /// The pipe's descriptor: the current user may do anything, nobody else anything at all
    /// (not even SYSTEM or Administrators: those can still take ownership if they must).
    pub(crate) fn pipe_sd() -> io::Result<Sd> {
        let sid = user_sid()?;
        let w = wide(std::ffi::OsStr::new(&format!("D:P(A;;GA;;;{sid})")));
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: NUL-terminated SDDL; the output pointer is valid.
        if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(w.as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
            return Err(last());
        }
        Ok(Sd(sd))
    }

    pub(crate) fn attrs(sd: &Sd) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: 0 }
    }

    pub fn create_owner_only_file(path: &Path) -> io::Result<File> {
        let sd = owner_only(false)?;
        let sa = attrs(&sd);
        let w = wide(path.as_os_str());
        // SAFETY: valid name and attributes; CREATE_NEW fails if the file exists.
        let h = unsafe { CreateFileW(w.as_ptr(), GENERIC_WRITE, FILE_SHARE_READ, &sa, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, std::ptr::null_mut()) };
        if h == INVALID_HANDLE_VALUE {
            return Err(last());
        }
        // SAFETY: a fresh handle we own.
        Ok(unsafe { File::from_raw_handle(h as _) })
    }

    /// Create the leaf directory with the owner-only DACL; `AlreadyExists` if it exists.
    pub fn create_owner_only_dir(path: &Path) -> io::Result<()> {
        let sd = owner_only(true)?;
        let sa = attrs(&sd);
        let w = wide(path.as_os_str());
        // SAFETY: valid name and attributes.
        if unsafe { CreateDirectoryW(w.as_ptr(), &sa) } == 0 {
            let e = last();
            return Err(if e.raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32) { io::ErrorKind::AlreadyExists.into() } else { e });
        }
        Ok(())
    }

    /// Replace the DACL of an existing file or directory with the owner-only one.
    pub fn set_owner_only(path: &Path, dir: bool) -> io::Result<()> {
        let sd = owner_only(dir)?;
        let mut present = 0i32;
        let mut defaulted = 0i32;
        let mut dacl: *mut ACL = std::ptr::null_mut();
        // SAFETY: the descriptor is valid; out pointers are valid.
        if unsafe { GetSecurityDescriptorDacl(sd.0, &mut present, &mut dacl, &mut defaulted) } == 0 || present == 0 {
            return Err(last());
        }
        let w = wide(path.as_os_str());
        // SAFETY: NUL-terminated name; `dacl` points into `sd`, alive until the end of this fn.
        let err = unsafe {
            SetNamedSecurityInfoW(
                w.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                dacl,
                std::ptr::null(),
            )
        };
        if err != 0 {
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        Ok(())
    }

    /// Rights that let an account read the directory's contents or change what is in it.
    const SENSITIVE: u32 = 0x1 /* list / read data */ | 0x2 /* add file */ | 0x4 /* add subdir */
        | 0x40 /* delete child */ | 0x1_0000 /* delete */ | 0x4_0000 /* write DAC */ | 0x8_0000 /* write owner */
        | 0x1000_0000 /* generic all */ | 0x4000_0000 /* generic write */ | 0x8000_0000 /* generic read */;

    /// For an ancestor: rights that let an account replace or rename what is below it, or
    /// grant itself such rights. Adding siblings (0x2, 0x4) or listing (0x1) is harmless.
    const ANCESTOR_SENSITIVE: u32 = 0x40 /* delete child */ | 0x1_0000 /* delete */ | 0x4_0000 | 0x8_0000
        | 0x1000_0000 | 0x4000_0000;

    /// One access-control entry reduced to what the judgement needs.
    pub struct Ace {
        pub kind: u8,
        pub flags: u8,
        pub mask: u32,
        pub sid: String,
    }

    /// The one service SID that owns system files. Other `S-1-5-80-*` SIDs are per-service
    /// accounts anyone can create, so they are not trusted by prefix.
    const TRUSTED_INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";

    fn trusted(sid: &str, me: &str) -> bool {
        sid == me || sid == "S-1-5-18" || sid == "S-1-5-32-544" || sid == "S-1-3-0" || sid == TRUSTED_INSTALLER
    }

    /// The rule, free of any OS call so it can be tested with made-up descriptors: the
    /// directory (or ancestor) must be owned by us, SYSTEM, Administrators or
    /// TrustedInstaller, and no other account may hold an allow entry (of any allow type,
    /// effective on this object) with a sensitive right.
    pub fn judge(owner: &str, aces: &[Ace], me: &str, ancestor: bool) -> Result<(), String> {
        if !trusted(owner, me) {
            return Err(format!("owned by {owner}"));
        }
        let sensitive = if ancestor { ANCESTOR_SENSITIVE } else { SENSITIVE };
        for a in aces {
            // Allow, compound, object, callback and callback-object ACEs grant; deny and audit do not.
            let allows = matches!(a.kind, 0 | 4 | 5 | 9 | 11);
            let inherit_only = a.flags & 0x08 != 0;
            if allows && !inherit_only && a.mask & sensitive != 0 && !trusted(&a.sid, me) {
                return Err(format!("{} holds rights 0x{:x}", a.sid, a.mask));
            }
        }
        Ok(())
    }

    /// Read owner and entries of `path`.
    fn read_security(path: &Path) -> io::Result<(String, Vec<Ace>)> {
        let w = wide(path.as_os_str());
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut owner: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: NUL-terminated name; valid out pointers; `sd` freed below.
        let err = unsafe {
            GetNamedSecurityInfoW(
                w.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION,
                &mut owner,
                std::ptr::null_mut(),
                &mut dacl,
                std::ptr::null_mut(),
                &mut sd,
            )
        };
        if err != 0 {
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        let r = (|| {
            if owner.is_null() {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "no owner"));
            }
            // SAFETY: a valid owner SID inside `sd`.
            let owner = unsafe { sid_string(owner)? };
            if dacl.is_null() {
                // No DACL: everyone has every right.
                return Ok((owner, vec![Ace { kind: 0, flags: 0, mask: 0x1000_0000, sid: "S-1-1-0".into() }]));
            }
            let mut info = ACL_SIZE_INFORMATION { AceCount: 0, AclBytesInUse: 0, AclBytesFree: 0 };
            // SAFETY: `dacl` is a valid ACL from the call above; `info` is the matching struct.
            if unsafe { GetAclInformation(dacl, &mut info as *mut _ as *mut _, std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32, AclSizeInformation) } == 0 {
                return Err(last());
            }
            let mut aces = Vec::new();
            for i in 0..info.AceCount {
                let mut ace: *mut std::ffi::c_void = std::ptr::null_mut();
                // SAFETY: index is below AceCount.
                if unsafe { GetAce(dacl, i, &mut ace) } == 0 {
                    return Err(last());
                }
                // SAFETY: an ACE is {type u8, flags u8, size u16, mask u32, ...}; the SID
                // follows at an offset that depends on the type. Object ACEs carry a flags
                // word and up to two GUIDs first; compound ACEs a header and the server SID.
                let (kind, flags, mask, sid) = unsafe {
                    let p = ace as *const u8;
                    let kind = *p;
                    let mut off = 8usize;
                    if kind == 5 || kind == 11 {
                        let f = *(p.add(8) as *const u32);
                        off = 12 + if f & 1 != 0 { 16 } else { 0 } + if f & 2 != 0 { 16 } else { 0 };
                    } else if kind == 4 {
                        off = 12;
                    }
                    (kind, *p.add(1), *(p.add(4) as *const u32), p.add(off) as *mut std::ffi::c_void)
                };
                // SAFETY: the SID lies inside the ACE.
                let sid = unsafe { sid_string(sid)? };
                aces.push(Ace { kind, flags, mask, sid });
            }
            Ok((owner, aces))
        })();
        // SAFETY: allocated by GetNamedSecurityInfoW.
        unsafe { LocalFree(sd as _) };
        r
    }

    fn check(path: &Path, me: &str, ancestor: bool) -> io::Result<()> {
        let (owner, aces) = read_security(path)?;
        judge(&owner, &aces, me, ancestor).map_err(|why| {
            io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is not private ({why}): refusing to keep a secret there", path.display()))
        })
    }

    /// Refuse a directory that others own or can read or change, and one whose ancestors
    /// others can use to replace it. The directory itself is checked for secrecy as well.
    pub fn verify_private_dir(dir: &Path) -> io::Result<()> {
        let me = user_sid()?;
        check(dir, &me, false)?;
        verify_ancestors(dir, &me)
    }

    pub fn verify_ancestors(dir: &Path, me: &str) -> io::Result<()> {
        let abs = std::path::absolute(dir)?;
        for anc in abs.ancestors().skip(1) {
            if anc.as_os_str().is_empty() {
                continue;
            }
            check(anc, me, true)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("prim-sys-fs-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn read_exact_at_reads_the_requested_window_and_stops_at_eof() {
        let d = tmp("readat");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("f");
        std::fs::write(&p, b"0123456789").unwrap();
        let f = File::open(&p).unwrap();
        let mut b = [0u8; 4];
        read_exact_at(&f, &mut b, 3).unwrap();
        assert_eq!(&b, b"3456");
        assert_eq!(read_exact_at(&f, &mut b, 8).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn exclusive_lock_is_exclusive_and_released_with_the_file() {
        let d = tmp("lock");
        let p = d.join("sub").join("x.lock");
        let first = lock_exclusive(&p).expect("first holder");
        assert!(lock_exclusive(&p).is_none(), "second holder must be refused");
        drop(first);
        assert!(lock_exclusive(&p).is_some(), "free again after the holder is gone");
        assert!(lock_exclusive(&p).is_some());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn private_dir_is_0700_and_create_mode_applies() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let d = tmp("modes");
        private_dir(&d).unwrap();
        assert_eq!(std::fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
        let p = d.join("secret");
        let mut o = OpenOptions::new();
        let mut f = create_mode(o.write(true).create(true), 0o600).open(&p).unwrap();
        f.write_all(b"x").unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(&d).unwrap();
    }
}

#[cfg(all(test, windows))]
mod win_tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("prim-sys-fsW-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn restrict_file_really_restricts() {
        let d = tmp("rf");
        let f = d.join("secret");
        std::fs::write(&f, b"x").unwrap();
        restrict_file(&f).unwrap();
        let r = crate::acl_test::report(&f);
        assert!(r.protected);
        assert_eq!(r.entries, vec![(crate::acl_test::current_sid(), "Allow".to_string())]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn private_dir_refuses_a_directory_other_accounts_can_write() {
        let d = tmp("open");
        crate::acl_test::grant_everyone(&d);
        assert!(private_dir(&d).is_err(), "a directory Everyone can write is not a place for a secret");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Whoever can rename or replace a parent can swap our directory for theirs, so a
    /// parent other accounts can write is as bad as an open leaf.
    #[test]
    fn private_dir_refuses_a_directory_whose_parent_other_accounts_can_write() {
        let d = tmp("anc");
        crate::acl_test::grant_everyone(&d);
        let r = private_dir(&d.join("prim"));
        assert!(r.is_err(), "a new private dir under a world-writable parent was accepted");
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn ace(kind: u8, flags: u8, mask: u32, sid: &str) -> acl::Ace {
        acl::Ace { kind, flags, mask, sid: sid.into() }
    }
    const ME: &str = "S-1-5-21-1-2-3-1001";
    const OTHER: &str = "S-1-5-21-1-2-3-1002";

    #[test]
    fn a_directory_owned_by_someone_else_is_refused() {
        assert!(acl::judge(OTHER, &[ace(0, 0, 0x1f01ff, ME)], ME, false).is_err());
        assert!(acl::judge(ME, &[ace(0, 0, 0x1f01ff, ME)], ME, false).is_ok());
        assert!(acl::judge("S-1-5-32-544", &[ace(0, 0, 0x1f01ff, "S-1-5-18")], ME, false).is_ok());
        assert!(acl::judge("S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464", &[], ME, true).is_ok());
    }

    /// A per-service SID is not TrustedInstaller: it must not be trusted by its prefix.
    #[test]
    fn trusted_service_sid_is_exactly_trustedinstaller() {
        assert!(acl::judge("S-1-5-80-956008885-1", &[], ME, true).is_err(), "a made-up service SID owns an ancestor");
        assert!(acl::judge(ME, &[ace(0, 0, 0x1f01ff, "S-1-5-80-123-456")], ME, false).is_err(), "a service SID holds rights");
    }

    /// Whoever can delete or rename a held lock file can put another one beside it. The
    /// holder opens without delete sharing, so neither is possible while it is held.
    #[test]
    fn a_held_lock_file_cannot_be_renamed_or_deleted() {
        let d = tmp("lockdel");
        let p = d.join("x.lock");
        let held = lock_exclusive(&p).unwrap();
        assert!(std::fs::remove_file(&p).is_err(), "a held lock file was deleted");
        assert!(std::fs::rename(&p, d.join("y.lock")).is_err(), "a held lock file was renamed");
        drop(held);
        std::fs::remove_file(&p).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn every_kind_of_allow_entry_counts_but_deny_and_inherit_only_do_not() {
        for kind in [0u8, 4, 5, 9, 11] {
            assert!(acl::judge(ME, &[ace(kind, 0, 0x1, OTHER)], ME, false).is_err(), "allow kind {kind} ignored");
        }
        assert!(acl::judge(ME, &[ace(1, 0, 0x1f01ff, OTHER)], ME, false).is_ok(), "a deny entry grants nothing");
        assert!(acl::judge(ME, &[ace(0, 0x08, 0x1f01ff, OTHER)], ME, false).is_ok(), "inherit-only does not apply to this object");
    }

    #[test]
    fn an_ancestor_others_can_only_add_siblings_to_is_fine_but_one_they_can_delete_in_is_not() {
        assert!(acl::judge(ME, &[ace(0, 0, 0x2 | 0x4 | 0x1, OTHER)], ME, true).is_ok());
        assert!(acl::judge(ME, &[ace(0, 0, 0x40, OTHER)], ME, true).is_err());
        assert!(acl::judge(ME, &[ace(0, 0, 0x4_0000, OTHER)], ME, true).is_err());
        assert!(acl::judge(OTHER, &[], ME, true).is_err(), "an ancestor owned by a stranger lets them re-ACL it");
    }

    #[test]
    fn a_new_private_dir_is_owner_only() {
        let d = tmp("new").join("sub");
        private_dir(&d).unwrap();
        let r = crate::acl_test::report(&d);
        assert!(r.protected);
        assert_eq!(r.entries, vec![(crate::acl_test::current_sid(), "Allow".to_string())]);
        std::fs::remove_dir_all(d.parent().unwrap()).unwrap();
    }
}
