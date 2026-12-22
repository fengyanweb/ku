//! Synchronous operations on caller-selected directories. Only the last
//! component is checked for links. Parent directories must be trusted.
use super::*;
use std::io::{self, Read};

fn normal(path: &Path, directory: bool) -> bool {
    // A trailing slash or "/." otherwise dereferences the final symlink.
    let path = if directory {
        path.components().as_path()
    } else {
        path
    };
    fs::symlink_metadata(path).is_ok_and(|info| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if info.file_attributes() & 0x400 != 0 {
                return false;
            }
        }
        if directory {
            info.is_dir()
        } else {
            info.is_file()
        }
    })
}

fn temporary(base: &Path, parent: &str, directory: bool) -> io::Result<String> {
    #[cfg(windows)]
    if parent.len() == 2 && parent.ends_with(':') {
        return Err(io::Error::other("ambiguous drive-relative directory"));
    }
    let sep = if parent.ends_with(std::path::is_separator) {
        ""
    } else {
        std::path::MAIN_SEPARATOR_STR
    };
    for _ in 0..32 {
        let id = getrandom::u64().map_err(|_| io::Error::other("randomness unavailable"))?;
        let name = format!("{parent}{sep}.ku-{id:016x}");
        let path = resolve_path(base, &name);
        if path.as_os_str().len() > MAX_PATH_BYTES {
            return Err(io::Error::other("temporary path too long"));
        }
        let result = if directory {
            let opts = &mut fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                opts.mode(0o700);
            }
            opts.create(&path)
        } else {
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            opts.open(&path).map(drop)
        };
        match result {
            Ok(()) => return Ok(name),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("temporary paths occupied"))
}

fn copy_new(src: &Path, dst: &Path) -> io::Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let f = opts.open(src)?;
    let meta = f.metadata()?;
    if !meta.is_file() || meta.len() > MAX_READ_BYTES {
        return Err(io::Error::other("expected a bounded regular file"));
    }
    let mut bytes = Vec::new();
    f.take(MAX_READ_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_WRITE_BYTES || bytes.len() as u64 != meta.len() {
        return Err(io::Error::other("file size changed during copy"));
    }
    publish::copy_bytes(dst, &bytes)
}

// Never fall back to a pre-check and overwriting rename.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn move_new(src: &Path, dst: &Path) -> bool {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let (Ok(a), Ok(b)) = (
        CString::new(src.as_os_str().as_bytes()),
        CString::new(dst.as_os_str().as_bytes()),
    ) else {
        return false;
    };
    // SAFETY: both NUL-terminated paths are kept alive across the synchronous call.
    unsafe {
        #[cfg(target_os = "linux")]
        {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                a.as_ptr(),
                libc::AT_FDCWD,
                b.as_ptr(),
                libc::RENAME_NOREPLACE,
            ) == 0
        }
        #[cfg(target_os = "macos")]
        {
            libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) == 0
        }
    }
}
#[cfg(windows)]
fn move_new(src: &Path, dst: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let wide = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let (a, b) = (wide(src), wide(dst));
    // SAFETY: valid terminated wide strings. Neither replace nor copy is enabled.
    unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(a.as_ptr(), b.as_ptr(), 0) != 0 }
}
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn move_new(_: &Path, _: &Path) -> bool {
    false
}

pub(super) fn eval(name: &str, args: &[Value], span: Span, base: &Path) -> KuResult<Value> {
    let pair = matches!(name, "copy_new" | "move_new");
    expect_arg_count(name, args.len(), if pair { 2 } else { 1 }, span)?;
    let text = |i: usize| match &args[i] {
        Value::String(s) => Ok(s.as_str()),
        v => Err(expected_type("str", v, span)),
    };
    let first = text(0)?;
    let src = resolve_path(base, first);
    let valid = |s: &str, p: &Path| {
        !s.is_empty()
            && !s.contains('\0')
            && s.len() <= MAX_PATH_BYTES
            && p.as_os_str().len() <= MAX_PATH_BYTES
    };
    let ok = valid(first, &src);
    if name == "is_dir" {
        return Ok(Value::Bool(ok && normal(&src, true)));
    }
    let failed = || {
        errors::err(
            "fs",
            "operation_failed",
            "invalid path, object kind, size, conflict or filesystem error",
        )
    };
    if !ok {
        return Ok(failed());
    }
    if matches!(name, "size" | "modified_unix") {
        // Inspect the same metadata snapshot for kind and value. Never follow
        // the last component. Negative timestamps round down to whole seconds.
        let Some(number) = fs::symlink_metadata(&src).ok().and_then(|info| {
            if !info.is_file() {
                return None;
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if info.file_attributes() & (0x400 | 0x40) != 0 {
                    return None;
                }
            }
            if name == "size" {
                return i64::try_from(info.len()).ok();
            }
            match info.modified().ok()?.duration_since(std::time::UNIX_EPOCH) {
                Ok(delta) => i64::try_from(delta.as_secs()).ok(),
                Err(before) => {
                    let d = before.duration();
                    i64::try_from(-i128::from(d.as_secs()) - i128::from(d.subsec_nanos() != 0)).ok()
                }
            }
        }) else {
            return Ok(failed());
        };
        return Ok(errors::ok(Value::Int(number)));
    }
    if matches!(name, "temp_dir" | "temp_file") {
        if !normal(&src, true) {
            return Ok(failed());
        }
        return Ok(match temporary(base, first, name == "temp_dir") {
            Ok(s) => errors::ok(Value::String(s)),
            Err(_) => failed(),
        });
    }
    if !normal(&src, name == "remove_empty_dir") {
        return Ok(failed());
    }
    let done = match name {
        "remove_empty_dir" => fs::remove_dir(&src).is_ok(),
        "remove_file" => fs::remove_file(&src).is_ok(),
        "copy_new" | "move_new" => {
            let second = text(1)?;
            let dst = resolve_path(base, second);
            valid(second, &dst)
                && dst.file_name().is_some()
                && if name == "move_new" {
                    move_new(&src, &dst)
                } else {
                    copy_new(&src, &dst).is_ok()
                }
        }
        _ => false,
    };
    Ok(if done {
        errors::ok(Value::Null)
    } else {
        failed()
    })
}
