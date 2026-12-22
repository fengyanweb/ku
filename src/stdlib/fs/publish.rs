//! Synchronous CLI output. Keep a staged link until any second destination
//! has been published, so a conflict can be rolled back without overwriting.
use super::*;
use std::{
    fs::OpenOptions,
    io::{self, Write},
};

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn stage(path: &Path, text: &[u8]) -> io::Result<Stage> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    for i in 0..32 {
        let tmp = path.with_file_name(format!(".ku-{}-{i}.tmp", std::process::id()));
        match opts.open(&tmp) {
            Ok(mut file) => {
                let staged = Stage(tmp);
                file.write_all(text)?;
                file.sync_all()?;
                return Ok(staged);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("temporary paths occupied"))
}

// Only remove the first link if it still refers to our staged file.
#[cfg(unix)]
fn rollback(stage: &Path, first: &Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let a = fs::symlink_metadata(stage)?;
    let b = fs::symlink_metadata(first)?;
    if !a.is_file() || !b.is_file() || (a.dev(), a.ino()) != (b.dev(), b.ino()) {
        return Err(io::Error::other("first output changed; cannot roll back"));
    }
    fs::remove_file(first)
}

#[cfg(windows)]
fn rollback(stage: &Path, first: &Path) -> io::Result<()> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FileDispositionInfo, GetFileInformationByHandle, SetFileInformationByHandle,
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    };

    // Pin both links while comparing the volume and file index. Delete
    // through the verified handle, never by re-opening a replaceable name.
    let open = |p: &Path, access| -> io::Result<_> {
        let file = OpenOptions::new()
            .access_mode(access)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(p)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: file owns a live handle and info is a writable Win32 record.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other("refusing to remove a reparse point"));
        }
        Ok((
            file,
            (
                info.dwVolumeSerialNumber,
                info.nFileIndexHigh,
                info.nFileIndexLow,
            ),
        ))
    };
    let (_source, old) = open(stage, FILE_READ_ATTRIBUTES)?;
    let (destination, new) = open(first, FILE_READ_ATTRIBUTES | DELETE)?;
    if old != new {
        return Err(io::Error::other("first output changed; cannot roll back"));
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: destination remains open and the pointer and size describe
    // the FileDispositionInfo structure for the duration of this call.
    if unsafe {
        SetFileInformationByHandle(
            destination.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            std::mem::size_of_val(&disposition) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn rollback(_stage: &Path, _first: &Path) -> io::Result<()> {
    Err(io::Error::other(
        "cannot verify file identity on this target",
    ))
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn copy_bytes(dst: &Path, bytes: &[u8]) -> io::Result<()> {
    let staged = stage(dst, bytes)?;
    fs::hard_link(&staged.0, dst)
}

fn publish(paths: &[(PathBuf, &str)]) -> io::Result<()> {
    for (p, s) in paths {
        if s.len() > MAX_WRITE_BYTES
            || p.as_os_str().len() > MAX_PATH_BYTES
            || p.file_name().is_none()
        {
            return Err(io::Error::other(
                "invalid output path or content exceeds 1000000 bytes",
            ));
        }
        match fs::symlink_metadata(p) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
            Ok(_) => return Err(io::Error::other("output exists; choose a new path")),
        }
    }
    let temps = paths
        .iter()
        .map(|(p, s)| stage(p, s.as_bytes()))
        .collect::<io::Result<Vec<_>>>()?;
    for (i, (p, _)) in paths.iter().enumerate() {
        if let Err(e) = fs::hard_link(&temps[i].0, p) {
            if i == 1 {
                rollback(&temps[0].0, &paths[0].0)?;
            }
            return Err(e);
        }
    }
    Ok(())
}

pub(super) fn eval(function: &str, args: &[Value], span: Span, base_dir: &Path) -> KuResult<Value> {
    let n = match function {
        "cwd" => 0,
        "mkdir" | "is_file" => 1,
        "write_new" => 2,
        _ => 4,
    };
    expect_arg_count(function, args.len(), n, span)?;
    let text = |i: usize| match &args[i] {
        Value::String(s) => Ok(s.as_str()),
        v => Err(expected_type("str", v, span)),
    };
    if function == "cwd" {
        return Ok(
            match std::env::current_dir()
                .ok()
                .and_then(|p| p.into_os_string().into_string().ok())
                .filter(|s| s.len() <= MAX_PATH_BYTES)
            {
                Some(s) => errors::ok(Value::String(s)),
                None => errors::err(
                    "fs",
                    "cwd_failed",
                    "working directory unavailable, too long or not UTF-8",
                ),
            },
        );
    }
    let path = resolve_path(base_dir, text(0)?);
    if function == "is_file" {
        return Ok(Value::Bool(
            path.as_os_str().len() <= MAX_PATH_BYTES
                && fs::symlink_metadata(&path).is_ok_and(|info| info.is_file()),
        ));
    }
    if function == "mkdir" {
        #[cfg(unix)]
        let opts = {
            use std::os::unix::fs::DirBuilderExt;
            let mut opts = fs::DirBuilder::new();
            opts.mode(0o700);
            opts
        };
        #[cfg(not(unix))]
        let opts = fs::DirBuilder::new();
        return Ok(
            if !text(0)?.is_empty()
                && path.as_os_str().len() <= MAX_PATH_BYTES
                && (opts.create(&path).is_ok() || path.is_dir())
            {
                errors::ok(Value::Null)
            } else {
                errors::err("fs", "mkdir_failed", "cannot create directory")
            },
        );
    }
    let mut paths = vec![(path, text(1)?)];
    if n == 4 {
        paths.push((resolve_path(base_dir, text(2)?), text(3)?));
    }
    Ok(match publish(&paths) {
        Ok(()) => errors::ok(Value::Null),
        Err(e) => errors::err(
            "fs",
            "publish_failed",
            format!("cannot publish output: {e}"),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflicts_leave_no_partial_output_or_staging_files() {
        let root = std::env::temp_dir().join(format!("ku-stage-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let a = root.join("a");
        let b = root.join("b");
        assert!(publish(&[(a.clone(), "first"), (a.clone(), "second")]).is_err());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        fs::write(&b, b"old").unwrap();
        assert!(publish(&[(a.clone(), "first"), (b.clone(), "second")]).is_err());
        assert!(!a.exists());
        assert_eq!(fs::read(&b).unwrap(), b"old");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        fs::write(&a, b"other").unwrap();
        assert!(rollback(&a, &b).is_err());
        assert_eq!(fs::read(&b).unwrap(), b"old");
        fs::remove_dir_all(root).unwrap();
    }
}
