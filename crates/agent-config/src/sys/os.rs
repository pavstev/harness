//! Which OS this is, commands on PATH, links, the clock.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// True on Windows.
pub fn is_windows() -> bool {
    cfg!(windows)
}

/// The full path of a command on PATH. On Windows the PATHEXT names come first, the bare name
/// last: `cursor` finds cursor.cmd, not the shell script next to it.
pub fn which(cmd: &str) -> Option<PathBuf> {
    which_in(cmd, &env::var_os("PATH")?)
}

/// `which` over the given search path (a test or a tool that adds folders passes its own).
pub fn which_in(cmd: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    let exts: Vec<String> = if is_windows() {
        let pe = env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into());
        pe.split(';')
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
            .chain(std::iter::once(String::new()))
            .collect()
    } else {
        vec![String::new()]
    };
    for dir in env::split_paths(path) {
        for e in &exts {
            let p = dir.join(format!("{cmd}{e}"));
            if is_executable(&p) {
                return Some(p);
            }
        }
    }
    None
}

/// True if the command resolves on PATH. The basis of "skip if installed".
pub fn have(cmd: &str) -> bool {
    which(cmd).is_some()
}

/// True if the path is a file this user can run.
pub use crate::pycompat::is_executable;

/// The target of a link, or None.
pub fn readlink(p: &Path) -> Option<PathBuf> {
    fs::read_link(p).ok()
}

/// True if the path itself is a link (a broken one counts).
pub fn is_symlink(p: &Path) -> bool {
    p.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_symlink())
}

/// The path exists, or is a link (even a broken one).
pub fn exists_or_link(p: &Path) -> bool {
    p.exists() || is_symlink(p)
}

/// Make the link `dst` -> `src`. On Windows a folder needs a folder link.
///
/// # Errors
///
/// Returns the I/O error when the link cannot be created (for example `dst` exists).
pub fn symlink(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(src, dst)
    }
    #[cfg(windows)]
    {
        if src.is_dir() {
            std::os::windows::fs::symlink_dir(src, dst)
        } else {
            std::os::windows::fs::symlink_file(src, dst)
        }
    }
}

/// Local year, month, day, hour, minute, second (UTC on Windows).
fn local_parts(secs: i64) -> (i64, i64, i64, i64, i64, i64) {
    #[cfg(unix)]
    {
        #[repr(C)]
        struct Tm {
            sec: i32,
            min: i32,
            hour: i32,
            mday: i32,
            mon: i32,
            year: i32,
            wday: i32,
            yday: i32,
            isdst: i32,
            gmtoff: i64,
            zone: *const u8,
        }
        unsafe extern "C" {
            fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
        }
        let mut tm = Tm {
            sec: 0,
            min: 0,
            hour: 0,
            mday: 0,
            mon: 0,
            year: 0,
            wday: 0,
            yday: 0,
            isdst: 0,
            gmtoff: 0,
            zone: std::ptr::null(),
        };
        // SAFETY: both pointers are valid for the call; localtime_r only writes into `tm`.
        let r = unsafe { localtime_r(&raw const secs, &raw mut tm) };
        if !r.is_null() {
            return (
                i64::from(tm.year) + 1900,
                i64::from(tm.mon) + 1,
                i64::from(tm.mday),
                i64::from(tm.hour),
                i64::from(tm.min),
                i64::from(tm.sec),
            );
        }
    }
    utc_parts(secs)
}

/// Year, month, day, hour, minute, second in UTC.
pub fn utc_parts(secs: i64) -> (i64, i64, i64, i64, i64, i64) {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (yy, mm, dd) = crate::pycompat::civil_from_days(days);
    (yy, mm, dd, rem / 3600, rem % 3600 / 60, rem % 60)
}

/// The time now as YYYYmmdd-HHMMSS, for backup names.
pub fn timestamp() -> String {
    let (y, mo, d, h, mi, s) = local_parts(crate::paths::unix_now());
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timestamp_shape() {
        let t = timestamp();
        assert_eq!(t.len(), 15);
        assert_eq!(&t[8..9], "-");
    }
    #[test]
    fn utc_date_math() {
        assert_eq!(utc_parts(1_792_413_296), (2026, 10, 19, 12, 34, 56));
        assert_eq!(utc_parts(0), (1970, 1, 1, 0, 0, 0));
    }
    #[test]
    fn which_finds_sh() {
        if cfg!(unix) {
            assert!(have("sh"));
        }
        assert!(!have("surely-not-a-command-xyz"));
    }
}
