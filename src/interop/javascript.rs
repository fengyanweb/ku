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

use super::gnu_paths;

pub(crate) const IMPLEMENTATION_SOURCES: &[&[u8]] = &[
    include_bytes!("javascript.rs"),
    include_bytes!("javascript_bridge.c"),
    include_bytes!("javascript_windows.h"),
    include_bytes!("javascript_worker.mjs"),
];

fn platform() -> KuResult<()> {
    if cfg!(any(
        target_os = "macos",
        target_os = "linux",
        all(windows, target_arch = "x86_64")
    )) {
        Ok(())
    } else {
        Err(KuError::message(
            "JavaScript interop requires macOS, GNU Linux, or Windows x86_64",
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
    let leaf = if cfg!(windows) { "node.exe" } else { "node" };
    match std::env::var_os("KU_INTEROP_NODE") {
        Some(path) if Path::new(&path).is_absolute() && executable(Path::new(&path)) => Ok(path),
        Some(_) => Err(KuError::message("KU_INTEROP_NODE must be the absolute path to an executable Node.js binary")),
        None => std::env::var_os("PATH")
            .iter()
            .flat_map(std::env::split_paths)
            .filter(|directory| directory.is_absolute())
            .map(|directory| directory.join(leaf))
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
    path.extension()
        .and_then(|suffix| suffix.to_str())
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case("exe"))
        && path.is_file()
}

fn probe(tool: &OsString, flag: &str, empty_environment: bool) -> KuResult<String> {
    let mut command = Command::new(tool);
    command.arg(flag);
    if empty_environment {
        command.env_clear();
    }
    let (status, output) =
        run_build_process_capture_stdout(&mut command, Duration::from_secs(10), 8192).map_err(
            |failure| KuError::message(format!("could not identify {tool:?}: {failure}")),
        )?;
    if !status.success() {
        return Err(KuError::message(format!("{tool:?} {flag} failed")));
    }
    String::from_utf8(output)
        .map_err(|_| KuError::message(format!("{tool:?} version is not UTF-8")))
}

fn windows_compiler_target(compiler: &OsString) -> KuResult<Option<String>> {
    if !cfg!(windows) {
        return Ok(None);
    }
    let target = probe(compiler, "-dumpmachine", false)?;
    let target = target.trim();
    if !target.starts_with("x86_64-")
        || !(target.ends_with("-windows-msvc") || gnu_paths::is_target(target))
    {
        return Err(KuError::message(format!(
            "JavaScript interop requires an x86_64 Windows C compiler, found {target:?}"
        )));
    }
    Ok(Some(target.to_owned()))
}

pub(crate) fn compiler_identity(root: &Path) -> KuResult<String> {
    platform()?;
    module_path(root)?;
    let node = node()?;
    let node_version = probe(&node, "--version", true)?;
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
    let target = windows_compiler_target(&compiler)?.unwrap_or_default();
    Ok(format!(
        "{compiler:?}\n{}\n{target}\n{node:?}\n{node_version}",
        probe(&compiler, "--version", false)?
    ))
}

pub(crate) fn prepare_bridge(
    root: &Path,
    staging: &Path,
    copy_tree: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> KuResult<std::path::PathBuf> {
    platform()?;
    let module = module_path(root)?;
    let compiler = compiler();
    let windows_gnu = windows_compiler_target(&compiler)?
        .as_deref()
        .is_some_and(gnu_paths::is_target);
    let workspace = windows_gnu.then(gnu_paths::Workspace::create).transpose()?;
    let tool_root = workspace
        .as_ref()
        .map_or(staging, gnu_paths::Workspace::path);
    let sources = [
        (
            "javascript_bridge.c",
            include_bytes!("javascript_bridge.c").as_slice(),
        ),
        ("ku_interop_abi.h", include_bytes!("abi.h").as_slice()),
    ];
    for (leaf, contents) in sources {
        let path = tool_root.join(leaf);
        fs::write(&path, contents).map_err(|failure| error(&path, failure))?;
    }
    let windows_source = tool_root.join("javascript_windows.h");
    if cfg!(windows) {
        fs::write(&windows_source, include_bytes!("javascript_windows.h"))
            .map_err(|failure| error(&windows_source, failure))?;
    }
    let worker = staging.join("javascript_worker.mjs");
    fs::write(&worker, include_bytes!("javascript_worker.mjs"))
        .map_err(|failure| error(&worker, failure))?;
    let modules = staging.join("modules");
    copy_tree(root, &modules).map_err(|failure| error(&modules, failure))?;
    let target_leaf = if cfg!(windows) {
        "ku_bridge.dll"
    } else if cfg!(target_os = "macos") {
        "libku_bridge.dylib"
    } else {
        "libku_bridge.so"
    };
    let target = staging.join(target_leaf);
    let mut command = Command::new(compiler);
    command.args(["-std=c11", "-O2", "-fvisibility=hidden"]);
    if !cfg!(windows) {
        command.arg("-fPIC");
    }
    command.arg(format!("-DKU_JS_MODULE=\"modules/{module}\""));
    if cfg!(target_os = "macos") {
        command.arg("-dynamiclib");
    } else {
        command.arg("-shared");
    }
    if windows_gnu {
        command.args(["-static", "-static-libgcc"]);
    }
    if cfg!(target_os = "linux") {
        command.arg("-Wl,--no-undefined");
    }
    let source = tool_root.join("javascript_bridge.c");
    if let Some(workspace) = &workspace {
        workspace.configure(&mut command);
        command.arg("javascript_bridge.c").args(["-o", target_leaf]);
    } else {
        command.arg(&source).arg("-o").arg(&target);
    }
    if cfg!(target_os = "linux") {
        command.arg("-ldl");
    } else if cfg!(windows) {
        command.arg("-lbcrypt");
    }
    let status = run_build_process_bounded(&mut command, Duration::from_secs(30))
        .map_err(|failure| error(&source, failure))?;
    if !status.success() || !tool_root.join(target_leaf).is_file() {
        return Err(KuError::message(
            "could not build the JavaScript interop companion",
        ));
    }
    if let Some(workspace) = &workspace {
        workspace.copy_output(Path::new(target_leaf), &target, 16 * 1024 * 1024)?;
        let notices = staging.join(gnu_paths::NOTICE_DIRECTORY);
        fs::create_dir(&notices).map_err(|failure| error(&notices, failure))?;
        let path = notices.join(gnu_paths::NOTICE_LEAF);
        fs::write(&path, gnu_paths::NOTICE).map_err(|failure| error(&path, failure))?;
    } else {
        for (leaf, _) in sources {
            let path = tool_root.join(leaf);
            fs::remove_file(&path).map_err(|failure| error(&path, failure))?;
        }
        if cfg!(windows) {
            fs::remove_file(&windows_source).map_err(|failure| error(&windows_source, failure))?;
        }
    }
    Ok(target)
}
