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
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => acl::verify_private_dir(dir),
            Err(e) => Err(e),
        }
    }

    pub fn create_private_new(path: &Path) -> io::Result<File> {
        acl::create_owner_only_file(path)
    }

    pub fn create_mode(o: &mut OpenOptions, _: u32) -> &mut OpenOptions {
        o
    }

    /// Opening with share mode 0 refuses every other open of the file while ours lives.
    pub fn lock_exclusive(path: &Path) -> Option<File> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        OpenOptions::new().create(true).truncate(false).write(true).share_mode(0).open(path).ok()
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
mod acl {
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
        AclSizeInformation, ACL, ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::{CreateDirectoryW, CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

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

    /// The current user's SID in `S-1-5-21-...` form.
    pub fn user_sid() -> io::Result<String> {
        // SAFETY: standard token query; the buffer is 8-aligned and sized by the first call.
        unsafe {
            let mut tok: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok) == 0 {
                return Err(last());
            }
            let mut len = 0u32;
            GetTokenInformation(tok, TokenUser, std::ptr::null_mut(), 0, &mut len);
            let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
            let ok = GetTokenInformation(tok, TokenUser, buf.as_mut_ptr() as _, len, &mut len);
            let r = if ok == 0 { Err(last()) } else { sid_string((*(buf.as_ptr() as *const TOKEN_USER)).User.Sid) };
            CloseHandle(tok);
            r
        }
    }

    /// A security descriptor (freed on drop) that allows the current user everything and
    /// nobody else anything, with inheritance from the parent switched off.
    struct Sd(PSECURITY_DESCRIPTOR);

    impl Drop for Sd {
        fn drop(&mut self) {
            // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
            unsafe { LocalFree(self.0 as _) };
        }
    }

    fn owner_only(dir: bool) -> io::Result<Sd> {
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

    fn attrs(sd: &Sd) -> SECURITY_ATTRIBUTES {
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

    /// Refuse a directory in which any account besides the user, SYSTEM and Administrators
    /// (and CREATOR OWNER) holds an allow entry with a sensitive right.
    pub fn verify_private_dir(dir: &Path) -> io::Result<()> {
        let me = user_sid()?;
        let w = wide(dir.as_os_str());
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: NUL-terminated name; valid out pointers; `sd` freed below.
        let err = unsafe {
            GetNamedSecurityInfoW(w.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, std::ptr::null_mut(), std::ptr::null_mut(), &mut dacl, std::ptr::null_mut(), &mut sd)
        };
        if err != 0 {
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        let refuse = |who: &str| {
            io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is accessible to {who}: refusing to keep a secret there", dir.display()))
        };
        let result = (|| {
            if dacl.is_null() {
                return Err(refuse("everyone (no DACL)"));
            }
            let mut info = ACL_SIZE_INFORMATION { AceCount: 0, AclBytesInUse: 0, AclBytesFree: 0 };
            // SAFETY: `dacl` is a valid ACL from the call above; `info` is the matching struct.
            if unsafe { GetAclInformation(dacl, &mut info as *mut _ as *mut _, std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32, AclSizeInformation) } == 0 {
                return Err(last());
            }
            for i in 0..info.AceCount {
                let mut ace: *mut std::ffi::c_void = std::ptr::null_mut();
                // SAFETY: index is below AceCount.
                if unsafe { GetAce(dacl, i, &mut ace) } == 0 {
                    return Err(last());
                }
                // SAFETY: an ACE starts with its header; allow ACEs (type 0) are
                // {header u32, mask u32, sid...}.
                let (kind, mask, sid) = unsafe {
                    let p = ace as *const u8;
                    (*p, *(p.add(4) as *const u32), p.add(8) as *mut std::ffi::c_void)
                };
                if kind != 0 || mask & SENSITIVE == 0 {
                    continue;
                }
                // SAFETY: the SID follows the mask inside the ACE.
                let s = unsafe { sid_string(sid)? };
                if s != me && s != "S-1-5-18" && s != "S-1-5-32-544" && s != "S-1-3-0" {
                    return Err(refuse(&s));
                }
            }
            Ok(())
        })();
        // SAFETY: allocated by GetNamedSecurityInfoW.
        unsafe { LocalFree(sd as _) };
        result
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
