//! ARMv7 / Linux 3.18 `statx`-free filesystem helpers.
//!
//! On Echo Dot 2 (`emOS`, MT8163 Linux `3.18.19+` AArch64 kernel with 32-bit
//! ARMv7 `musl 1.2` userspace), `std::fs::read`, `std::fs::read_to_string`,
//! `File::read_to_end`, `File::read_to_string`, `Path::exists`, `Path::is_file`,
//! and `std::fs::metadata` all invoke `SYS_statx` (ARM EABI syscall 397).
//! Because the 3.18 compat syscall table does not implement `statx`, every call
//! triggers an 18-line kernel register dump to `dmesg` / `ttyMT0` / `/run/messages`.
//!
//! Every helper here uses strictly `open(2)` + fixed-buffer `read(2)` loops,
//! `mkdir(2)` + `open(O_DIRECTORY)`, and `access(2)` — zero `stat`/`fstat`/`statx`
//! syscalls.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// Check whether `path` exists using `access(path, F_OK)` (never `statx`).
pub fn path_exists(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        match CString::new(path.as_os_str().as_bytes()) {
            Ok(c) => unsafe { libc::access(c.as_ptr(), libc::F_OK) == 0 },
            Err(_) => false,
        }
    }
    #[cfg(not(unix))]
    {
        path.exists()
    }
}

/// Read an entire file into a `Vec<u8>` via `open(2)` + fixed-buffer `read(2)`
/// loop — never calling `File::metadata()` / `File::read_to_end()` / `statx`.
pub fn read_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let mut f = File::open(path)?;
    let mut out = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match f.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

/// Read an entire UTF-8 file into a `String` without `statx`.
pub fn read_to_string(path: &Path) -> io::Result<String> {
    let bytes = read_bytes(path)?;
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Read up to `buf.len()` bytes from a small file (e.g. sysfs node) into a
/// caller-owned stack buffer with zero heap allocation and zero `statx`.
pub fn read_small_to_buf(path: &Path, buf: &mut [u8]) -> io::Result<usize> {
    let mut f = File::open(path)?;
    let mut total = 0;
    while total < buf.len() {
        match f.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

/// Returns `true` when a `mkdir(2)` errno may indicate an already-existing
/// directory (for example `EROFS` on a read-only `/` mount such as emOS/FireOS
/// Linux 3.18, `EACCES`/`EPERM` on a non-writable parent, or `EISDIR` on root/
/// mountpoints), so `ensure_dir_one` should verify via `open(O_DIRECTORY)`.
#[cfg(unix)]
fn mkdir_err_may_be_existing_dir(errno: i32) -> bool {
    matches!(
        errno,
        libc::EEXIST | libc::EROFS | libc::EACCES | libc::EPERM | libc::EISDIR
    )
}

#[cfg(unix)]
fn ensure_dir_one(path: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let c = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains interior NUL"))?;
    if unsafe { libc::mkdir(c.as_ptr(), 0o777) } == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    if err
        .raw_os_error()
        .is_some_and(mkdir_err_may_be_existing_dir)
    {
        // Verify it is a directory using open(O_DIRECTORY) instead of statx().
        let fd = unsafe {
            libc::open(
                c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if fd >= 0 {
            unsafe {
                libc::close(fd);
            }
            return Ok(());
        }
    }
    Err(err)
}

/// Create `path` and all missing parent directories without invoking `statx(397)`.
///
/// Rust's `std::fs::create_dir_all` calls `Path::is_dir()` (`statx`) on `EEXIST`,
/// which traps on ARMv7 Linux 3.18 every time an existing directory is passed.
/// Walks leaf-up (matching `std::fs::create_dir_all`) so read-only or
/// execute-only ancestors like `/` on emOS are never probed unless needed.
pub fn create_dir_all(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        if path.as_os_str().is_empty() {
            return Ok(());
        }
        match ensure_dir_one(path) {
            Ok(()) => Ok(()),
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => match path.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => {
                    create_dir_all(parent)?;
                    ensure_dir_one(path)
                }
                _ => Err(e),
            },
            Err(e) => Err(e),
        }
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(path)
    }
}

/// Copy a file's contents from `src` to `dst` via `read_bytes` + `std::fs::write`
/// without invoking `std::fs::copy` (which calls `fstat`/`statx` on ARMv7 musl).
pub fn copy_file(src: &Path, dst: &Path) -> io::Result<u64> {
    let bytes = read_bytes(src)?;
    let len = bytes.len() as u64;
    std::fs::write(dst, &bytes)?;
    Ok(len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_path(name: &str) -> std::path::PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("hm-gw-nostatx-{name}-{}-{n}", std::process::id()))
    }

    #[test]
    fn path_exists_tracks_presence_and_rejects_interior_nul() {
        let p = temp_path("exists");
        let _ = std::fs::remove_file(&p);
        assert!(!path_exists(&p));
        std::fs::write(&p, b"ok").unwrap();
        assert!(path_exists(&p));
        let _ = std::fs::remove_file(&p);
        assert!(!path_exists(&p));
        assert!(!path_exists(Path::new("/tmp/has\0nul")));
    }

    #[test]
    fn read_bytes_and_string_handle_empty_and_multichunk_files() {
        let empty = temp_path("empty");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(read_bytes(&empty).unwrap(), b"");
        assert_eq!(read_to_string(&empty).unwrap(), "");
        let _ = std::fs::remove_file(&empty);

        let large = temp_path("large");
        let payload: String = (0..10_500)
            .map(|i| (b'a' + (i % 26) as u8) as char)
            .collect();
        std::fs::write(&large, payload.as_bytes()).unwrap();
        assert_eq!(read_bytes(&large).unwrap(), payload.as_bytes());
        assert_eq!(read_to_string(&large).unwrap(), payload);
        let _ = std::fs::remove_file(&large);
    }

    #[test]
    fn read_to_string_rejects_invalid_utf8_and_missing_file() {
        let bad = temp_path("bad-utf8");
        std::fs::write(&bad, [0xff, 0xfe, 0x00]).unwrap();
        let err = read_to_string(&bad).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        let _ = std::fs::remove_file(&bad);

        let missing = temp_path("missing");
        let _ = std::fs::remove_file(&missing);
        let err = read_bytes(&missing).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn read_small_to_buf_reads_and_caps_at_buffer_len() {
        let p = temp_path("small");
        std::fs::write(&p, b"2\n").unwrap();
        let mut buf = [0u8; 32];
        let n = read_small_to_buf(&p, &mut buf).unwrap();
        assert_eq!(&buf[..n], b"2\n");

        std::fs::write(&p, b"0123456789abcdef").unwrap();
        let mut tiny = [0u8; 4];
        let n = read_small_to_buf(&p, &mut tiny).unwrap();
        assert_eq!(&tiny[..n], b"0123");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn create_dir_all_creates_nested_is_idempotent_and_rejects_regular_file() {
        let base = temp_path("mkdir-base");
        let nested = base.join("a").join("b").join("c");
        let _ = std::fs::remove_dir_all(&base);

        create_dir_all(&nested).unwrap();
        assert!(nested.is_dir());
        // Idempotent when directory already exists (the hot path on dot2).
        create_dir_all(&nested).unwrap();

        // Must fail when target is an existing regular file.
        let file = base.join("not-a-dir");
        std::fs::write(&file, b"x").unwrap();
        assert!(create_dir_all(&file).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn create_dir_all_succeeds_under_execute_only_ancestor() {
        use std::os::unix::fs::PermissionsExt;

        struct RestoreAndRemove(std::path::PathBuf);
        impl Drop for RestoreAndRemove {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let anc = temp_path("exec-only-anc");
        let _ = std::fs::set_permissions(&anc, std::fs::Permissions::from_mode(0o755));
        let _ = std::fs::remove_dir_all(&anc);
        let rw = anc.join("rw");
        std::fs::create_dir_all(&rw).unwrap();
        let _guard = RestoreAndRemove(anc.clone());

        // Make ancestor execute-only (searchable, not readable or writable).
        // A root-down loop fails when ensure_dir_one(&anc) calls open(O_RDONLY|O_DIRECTORY);
        // leaf-up recursion stops at writable `rw` and never probes `anc`.
        std::fs::set_permissions(&anc, std::fs::Permissions::from_mode(0o111)).unwrap();

        let nested = rw.join("a").join("b");
        create_dir_all(&nested).unwrap();
        assert!(nested.is_dir());

        // 1-level existing directory under a non-writable ancestor must also succeed.
        create_dir_all(&rw).unwrap();
        create_dir_all(Path::new("/")).unwrap();
        create_dir_all(Path::new("")).unwrap();

        // Missing directory directly under the non-writable ancestor must still fail
        // with the original mkdir error (EACCES) when running unprivileged.
        if unsafe { libc::geteuid() != 0 } {
            let err = create_dir_all(&anc.join("missing").join("child")).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        }
    }

    #[cfg(unix)]
    #[test]
    fn mkdir_err_classifier_and_regular_file_rejection() {
        for errno in [
            libc::EEXIST,
            libc::EROFS,
            libc::EACCES,
            libc::EPERM,
            libc::EISDIR,
        ] {
            assert!(
                mkdir_err_may_be_existing_dir(errno),
                "expected errno {errno} to be classified as possibly-existing-dir"
            );
        }
        for errno in [libc::ENOENT, libc::ENOTDIR, libc::ENOSPC] {
            assert!(
                !mkdir_err_may_be_existing_dir(errno),
                "expected errno {errno} NOT to be classified as possibly-existing-dir"
            );
        }

        let base = temp_path("mkdir-regfile");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let file = base.join("regular");
        std::fs::write(&file, b"not a directory").unwrap();

        assert!(create_dir_all(&file).is_err());
        assert!(create_dir_all(&file.join("child")).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn copy_file_copies_bytes_and_propagates_missing_source() {
        let src = temp_path("copy-src");
        let dst = temp_path("copy-dst");
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&dst);

        assert_eq!(
            copy_file(&src, &dst).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );

        let payload = b"ctrl_interface=/data/emos/sockets\nnetwork={}\n";
        std::fs::write(&src, payload).unwrap();
        let n = copy_file(&src, &dst).unwrap();
        assert_eq!(n, payload.len() as u64);
        assert_eq!(read_bytes(&dst).unwrap(), payload);

        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_file(&dst);
    }
}
