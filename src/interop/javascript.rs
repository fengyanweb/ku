//! Builds the opt-in Node.js companion with the existing scalar interop ABI.

use std::{
    ffi::OsString,
    fs,
    io::{self, Read},
    path::Path,
    process::Command,
    time::Duration,
};

use crate::{
    cli::{run_build_process_bounded, run_build_process_capture_stdout},
    error::{KuError, KuResult},
};

pub(crate) const IMPLEMENTATION_SOURCES: &[&[u8]] = &[
    include_bytes!("javascript.rs"),
    include_bytes!("javascript_bridge.c"),
    include_bytes!("javascript_worker.mjs"),
];

fn platform() -> KuResult<()> {
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        Ok(())
    } else {
        Err(KuError::message(
            "JavaScript interop currently requires a macOS or Linux host",
        ))
    }
}

fn error(path: &Path, error: io::Error) -> KuError {
    KuError::message(format!("JavaScript interop '{}': {error}", path.display()))
}

fn module_path(root: &Path) -> KuResult<String> {
    let descriptor = root.join("ku.interop");
    let invalid = || {
        KuError::message(
            "JavaScript ku.interop requires kind = \"javascript\" and module = \"path/to/library.mjs\"",
        )
    };
    let mut contents = String::new();
    if !fs::symlink_metadata(&descriptor)
        .map_err(|failure| error(&descriptor, failure))?
        .is_file()
    {
        return Err(invalid());
    }
    fs::File::open(&descriptor)
        .and_then(|file| file.take(4097).read_to_string(&mut contents))
        .map_err(|failure| error(&descriptor, failure))?;
    if contents.len() > 4096 {
        return Err(invalid());
    }
    let mut lines = contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    if lines.next() != Some("kind = \"javascript\"") {
        return Err(invalid());
    }
    let module = lines
        .next()
        .and_then(|line| line.split_once('='))
        .filter(|(key, _)| key.trim() == "module")
        .and_then(|(_, value)| value.trim().strip_prefix('"')?.strip_suffix('"'))
        .filter(|path| {
            path.len() <= 512
                && path.split('/').all(|part| {
                    !matches!(part, "" | "." | "..")
                        && part
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
                })
                && matches!(
                    Path::new(path)
                        .extension()
                        .and_then(|extension| extension.to_str()),
                    Some("mjs" | "cjs" | "js")
                )
        })
        .ok_or_else(invalid)?;
    if lines.next().is_some() {
        return Err(invalid());
    }
    let mut current = root.to_path_buf();
    let mut parts = module.split('/').peekable();
    while let Some(part) = parts.next() {
        current.push(part);
        let kind = fs::symlink_metadata(&current)
            .map_err(|failure| error(&current, failure))?
            .file_type();
        if !(if parts.peek().is_some() {
            kind.is_dir()
        } else {
            kind.is_file()
        }) {
            return Err(invalid());
        }
    }
    Ok(module.to_owned())
}

fn compiler() -> OsString {
    std::env::var_os("KU_INTEROP_CC")
        .or_else(|| std::env::var_os("CC"))
        .unwrap_or_else(|| "clang".into())
}

fn node() -> KuResult<OsString> {
    match std::env::var_os("KU_INTEROP_NODE") {
        Some(path) if Path::new(&path).is_absolute() => Ok(path),
        Some(_) => Err(KuError::message("KU_INTEROP_NODE must be an absolute path")),
        None => std::env::var_os("PATH")
            .iter()
            .flat_map(std::env::split_paths)
            .filter(|directory| directory.is_absolute())
            .map(|directory| directory.join("node"))
            .find(|candidate| executable(candidate))
            .map(|candidate| candidate.into_os_string())
            .ok_or_else(|| {
                KuError::message("JavaScript interop requires node in an absolute PATH directory or KU_INTEROP_NODE")
            }),
    }
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(path: &Path) -> bool {
    path.is_file()
}

fn version(tool: &OsString, empty_environment: bool) -> KuResult<String> {
    let mut command = Command::new(tool);
    command.arg("--version");
    if empty_environment {
        command.env_clear();
    }
    let (status, output) =
        run_build_process_capture_stdout(&mut command, Duration::from_secs(10), 8192).map_err(
            |failure| KuError::message(format!("could not identify {tool:?}: {failure}")),
        )?;
    if !status.success() {
        return Err(KuError::message(format!("{tool:?} --version failed")));
    }
    String::from_utf8(output)
        .map_err(|_| KuError::message(format!("{tool:?} version is not UTF-8")))
}

pub(crate) fn compiler_identity(root: &Path) -> KuResult<String> {
    platform()?;
    module_path(root)?;
    let node = node()?;
    let node_version = version(&node, true)?;
    if !node_version
        .trim()
        .strip_prefix('v')
        .and_then(|version| version.split('.').next()?.parse::<u32>().ok())
        .is_some_and(|major| major >= 20)
    {
        return Err(KuError::message(
            "JavaScript interop requires Node.js 20 or later",
        ));
    }
    let compiler = compiler();
    Ok(format!(
        "{compiler:?}\n{}\n{node:?}\n{node_version}",
        version(&compiler, false)?
    ))
}

pub(crate) fn prepare_bridge(
    root: &Path,
    staging: &Path,
    copy_tree: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> KuResult<std::path::PathBuf> {
    platform()?;
    let module = module_path(root)?;
    let source = staging.join("javascript_bridge.c");
    let header = staging.join("ku_interop_abi.h");
    let worker = staging.join("javascript_worker.mjs");
    let modules = staging.join("modules");
    for (path, bytes) in [
        (&source, include_bytes!("javascript_bridge.c").as_slice()),
        (&header, include_bytes!("abi.h").as_slice()),
        (&worker, include_bytes!("javascript_worker.mjs").as_slice()),
    ] {
        fs::write(path, bytes).map_err(|failure| error(path, failure))?;
    }
    copy_tree(root, &modules).map_err(|failure| error(&modules, failure))?;
    let target = if cfg!(target_os = "macos") {
        staging.join("libku_bridge.dylib")
    } else {
        staging.join("libku_bridge.so")
    };
    let mut command = Command::new(compiler());
    command.args(["-std=c11", "-O2", "-fPIC", "-fvisibility=hidden"]);
    command.arg(format!("-DKU_JS_MODULE=\"modules/{module}\""));
    if cfg!(target_os = "macos") {
        command.arg("-dynamiclib");
    } else {
        command.args(["-shared", "-Wl,--no-undefined"]);
    }
    command.arg(&source).arg("-o").arg(&target);
    if cfg!(target_os = "linux") {
        command.arg("-ldl");
    }
    let status = run_build_process_bounded(&mut command, Duration::from_secs(30))
        .map_err(|failure| error(&source, failure))?;
    if !status.success() || !target.is_file() {
        return Err(KuError::message(
            "could not build the JavaScript interop companion",
        ));
    }
    for path in [&source, &header] {
        fs::remove_file(path).map_err(|failure| error(path, failure))?;
    }
    Ok(target)
}
