//! Build an opted-in local Rust or Go package, then reuse the C binding producer.

use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use serde_json::Value;

use crate::{
    cli::{run_build_process_bounded, run_build_process_capture_stdout},
    error::{KuError, KuResult},
};

pub(crate) const IMPLEMENTATION_SOURCES: &[&[u8]] = &[include_bytes!("rust_go.rs")];

const DESCRIPTOR_LIMIT: u64 = 64 * 1024;
const COMMAND_LIMIT: Duration = Duration::from_secs(120);
const TOOL_OUTPUT_LIMIT: usize = 8 * 1024 * 1024;
const TOOL_ID_LIMIT: usize = 16 * 1024;
const ARCHIVE: &str = "ku-foreign-build.a";
const MSVC_ARCHIVE: &str = "ku-foreign-build.lib";

fn error(message: impl std::fmt::Display) -> KuError {
    KuError::message(format!("Rust/Go package interop: {message}"))
}

fn portable_path(value: &str) -> KuResult<PathBuf> {
    if value.len() > 512
        || value.split('/').any(|part| {
            part.is_empty()
                || matches!(part, "." | "..")
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        })
    {
        return Err(error("expected a portable path inside src"));
    }
    Ok(PathBuf::from(value))
}

fn read_descriptor(path: &Path) -> KuResult<String> {
    let info = fs::symlink_metadata(path).map_err(error)?;
    if !info.is_file() || info.len() > DESCRIPTOR_LIMIT {
        return Err(error(format!(
            "{} is not a bounded regular descriptor",
            path.display()
        )));
    }
    let mut text = String::new();
    fs::File::open(path)
        .map_err(error)?
        .take(DESCRIPTOR_LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(error)?;
    if text.len() as u64 > DESCRIPTOR_LIMIT {
        return Err(error("descriptor exceeds its size limit"));
    }
    Ok(text)
}

struct Descriptor {
    manifest: PathBuf,
    native: PathBuf,
}

impl Descriptor {
    fn read(root: &Path, kind: &str) -> KuResult<Self> {
        let text = read_descriptor(&root.join("ku.interop"))?;
        let mut lines = text.lines();
        let expected = format!("kind = \"{kind}\"");
        if !matches!(kind, "rust" | "go") || lines.next().map(str::trim) != Some(&expected) {
            return Err(error("unexpected interop kind"));
        }
        let (mut manifest, mut native) = (None, None);
        for line in lines
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| error("invalid descriptor field"))?;
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .ok_or_else(|| error("descriptor paths must be quoted"))?;
            match key.trim() {
                "manifest" if manifest.is_none() => manifest = Some(portable_path(value)?),
                "native" if native.is_none() => native = Some(portable_path(value)?),
                _ => return Err(error("expected one manifest and one native descriptor")),
            }
        }
        let manifest = manifest.ok_or_else(|| error("missing manifest"))?;
        let native = native.ok_or_else(|| error("missing native binding descriptor"))?;
        let expected_manifest = if kind == "rust" {
            "Cargo.toml"
        } else {
            "go.mod"
        };
        if manifest.file_name().and_then(|s| s.to_str()) != Some(expected_manifest)
            || native == Path::new("ku.interop")
        {
            return Err(error(format!("manifest must name {expected_manifest} and native must name a separate binding descriptor")));
        }
        Ok(Self { manifest, native })
    }
}

fn tool(setting: &str, fallback: &str) -> OsString {
    env::var_os(setting).unwrap_or_else(|| OsString::from(fallback))
}

fn common_cc() -> Option<OsString> {
    env::var_os("KU_INTEROP_CC").or_else(|| env::var_os("CC"))
}

fn probe(command: &mut Command) -> KuResult<String> {
    let (status, bytes) =
        run_build_process_capture_stdout(command, Duration::from_secs(15), TOOL_ID_LIMIT)
            .map_err(error)?;
    if !status.success() {
        return Err(error(format!(
            "tool identity probe failed: {:?}",
            command.get_program()
        )));
    }
    String::from_utf8(bytes).map_err(error)
}

fn native_compiler(kind: &str) -> KuResult<(OsString, String)> {
    let compiler = if cfg!(windows) && kind == "go" {
        // Go's Windows cgo archive and the allocating C shim must use the
        // same MinGW toolchain, independent of the Ku consumer's Rust ABI.
        env::var_os("KU_INTEROP_GO_CC")
            .or_else(|| {
                if cfg!(target_env = "gnu") {
                    common_cc()
                } else {
                    None
                }
            })
            .unwrap_or_else(|| OsString::from("gcc"))
    } else {
        common_cc().unwrap_or_else(|| OsString::from("clang"))
    };
    let target = probe(Command::new(&compiler).arg("-dumpmachine"))?;
    let target = target.trim();
    let matching_arch = match env::consts::ARCH {
        "aarch64" => target.starts_with("arm64-") || target.starts_with("aarch64-"),
        "x86_64" => target.starts_with("x86_64-"),
        _ => false,
    };
    let matching_os = match env::consts::OS {
        "macos" => target.contains("-apple-darwin") || target.contains("-apple-macos"),
        "linux" => cfg!(target_env = "gnu") && target.contains("-linux-gnu"),
        "windows" if kind == "go" || cfg!(target_env = "gnu") => {
            env::consts::ARCH == "x86_64" && super::gnu_paths::is_target(target)
        }
        "windows" if cfg!(target_env = "msvc") => {
            env::consts::ARCH == "x86_64" && target.contains("-windows-msvc")
        }
        _ => false,
    };
    if !matching_arch || !matching_os {
        return Err(error(format!(
            "C compiler target {target:?} does not match the {kind} companion ABI for host {}",
            env!("KU_BUILD_TARGET")
        )));
    }
    Ok((compiler, target.to_owned()))
}

pub(crate) fn compiler_identity(root: &Path, kind: &str) -> KuResult<String> {
    let descriptor = Descriptor::read(root, kind)?;
    let (compiler, target) = native_compiler(kind)?;
    let version = probe(Command::new(&compiler).arg("--version"))?;
    let language_tools = match kind {
        "rust" => rust_identity(&root.join(descriptor.manifest))?,
        "go" => {
            let go = tool("KU_INTEROP_GO", "go");
            let version = probe(go_command(&go).arg("version"))?;
            format!("{go:?}\n{version}")
        }
        _ => return Err(error("unexpected interop kind")),
    };
    Ok(format!(
        "{compiler:?}\n{version}\n{target}\n{language_tools}"
    ))
}

fn rust_identity(manifest: &Path) -> KuResult<String> {
    let cargo = tool("KU_INTEROP_CARGO", "cargo");
    let rustc = tool("KU_INTEROP_RUSTC", "rustc");
    let directory = manifest.parent().expect("manifest has a parent");
    let cargo_id = probe(
        Command::new(&cargo)
            .current_dir(directory)
            .env("RUSTUP_AUTO_INSTALL", "0")
            .arg("--version"),
    )?;
    let rustc_id = probe(
        Command::new(&rustc)
            .current_dir(directory)
            .env("RUSTUP_AUTO_INSTALL", "0")
            .arg("-vV"),
    )?;
    Ok(format!("{cargo:?}\n{cargo_id}\n{rustc:?}\n{rustc_id}"))
}

struct Scratch(PathBuf);

impl Scratch {
    fn create(parent: &Path) -> KuResult<Self> {
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(error)?;
        let path = parent.join(format!(".foreign-{:032x}", u128::from_be_bytes(nonce)));
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder.create(&path).map_err(error)?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn prepare_bridge(
    root: &Path,
    staging: &Path,
    kind: &str,
    copy_tree: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> KuResult<PathBuf> {
    let (compiler, target) = native_compiler(kind)?;
    let staging = staging.canonicalize().map_err(error)?;
    // Use tool-compatible short paths on Windows, while the bound companion
    // is still delivered back to the project's original Unicode path.
    let windows_scratch = if cfg!(windows) {
        Some(super::gnu_paths::Workspace::create()?)
    } else {
        None
    };
    let local_scratch;
    let scratch = if let Some(workspace) = &windows_scratch {
        workspace.path()
    } else {
        local_scratch = Scratch::create(&staging)?;
        &local_scratch.0
    };
    let source = scratch.join("source");
    fs::create_dir(&source).map_err(error)?;
    copy_tree(root, &source).map_err(error)?;
    let descriptor = Descriptor::read(&source, kind)?;
    let manifest = source.join(&descriptor.manifest);
    let source_path = source.canonicalize().map_err(error)?;
    let manifest_path = manifest.canonicalize().map_err(error)?;
    if !manifest_path.starts_with(&source_path) || !manifest_path.is_file() {
        return Err(error(
            "manifest is outside the staged source or is not a file",
        ));
    }
    let native = source.join(&descriptor.native);
    let mut bindings = read_descriptor(&native)?;
    let fields = bindings
        .lines()
        .map(str::trim)
        .filter_map(|line| line.split_once('='));
    let mut is_c = false;
    let mut system_fields = std::collections::BTreeSet::new();
    for (key, value) in fields {
        let key = key.trim();
        if key == "target" || key.starts_with("archive.") {
            return Err(error(
                "foreign source packages cannot override their archive or target",
            ));
        }
        if key == "language" && value.trim() == "\"c\"" {
            is_c = true;
        }
        if key.starts_with("system.") {
            system_fields.insert(key.to_owned());
        }
    }
    if !is_c {
        return Err(error("Rust and Go bindings require language = \"c\""));
    }
    let archive_name = if cfg!(all(windows, target_env = "msvc")) && kind == "rust" {
        MSVC_ARCHIVE
    } else {
        ARCHIVE
    };
    let archive = source.join(archive_name);
    if fs::symlink_metadata(&archive).is_ok() {
        return Err(error(format!(
            "{archive_name} is reserved for the generated archive"
        )));
    }
    let link_args = match kind {
        "rust" => {
            if rust_identity(&root.join(descriptor.manifest))? != rust_identity(&manifest)? {
                return Err(error("Rust compiler identity differs in the private build directory. Set KU_INTEROP_CARGO and KU_INTEROP_RUSTC to the installed tools"));
            }
            build_rust(&source_path, &manifest, &manifest_path, scratch, &archive)?
        }
        "go" => {
            build_go(&manifest, scratch, &archive, &compiler)?;
            if cfg!(windows) {
                ["-lntdll", "-lws2_32", "-lwinmm"]
                    .map(str::to_owned)
                    .to_vec()
            } else {
                Vec::new()
            }
        }
        _ => return Err(error("unexpected interop kind")),
    };
    bindings.push_str(&format!(
        "\ntarget = \"{target}\"\narchive.1 = \"{archive_name}\"\n"
    ));
    if cfg!(target_os = "linux") {
        // The Rust standard library and cgo may require these platform libraries.
        let mut index = 1;
        for name in ["dl", "m", "pthread"] {
            while system_fields.contains(&format!("system.{index}")) {
                index += 1;
            }
            bindings.push_str(&format!("system.{index} = \"{name}\"\n"));
            index += 1;
        }
    }
    fs::write(source.join("ku.interop"), bindings).map_err(error)?;
    super::c_ffi::prepare_bridge_with_compiler(&source, &staging, Some(compiler), &link_args)
}

fn cargo_command(manifest: &Path, subcommand: &str) -> Command {
    let mut command = Command::new(tool("KU_INTEROP_CARGO", "cargo"));
    command.current_dir(manifest.parent().expect("manifest has a parent"));
    for (key, _) in env::vars_os() {
        if key
            .to_str()
            .is_some_and(|name| name != "CARGO_HOME" && name.starts_with("CARGO_"))
        {
            command.env_remove(key);
        }
    }
    command
        .env("RUSTUP_AUTO_INSTALL", "0")
        .env("RUSTC", tool("KU_INTEROP_RUSTC", "rustc"))
        .env("RUSTC_WRAPPER", "")
        .env("RUSTC_WORKSPACE_WRAPPER", "")
        .env("CARGO_BUILD_RUSTFLAGS", "")
        .env("CARGO_ENCODED_RUSTFLAGS", "")
        .env_remove("RUSTFLAGS")
        .args([subcommand, "--locked", "--offline", "--manifest-path"])
        .arg(manifest);
    command
}

fn build_rust(
    source: &Path,
    manifest: &Path,
    manifest_path: &Path,
    scratch: &Path,
    archive: &Path,
) -> KuResult<Vec<String>> {
    let (status, bytes) = run_build_process_capture_stdout(
        cargo_command(manifest, "metadata").args(["--format-version", "1"]),
        COMMAND_LIMIT,
        TOOL_OUTPUT_LIMIT,
    )
    .map_err(error)?;
    if !status.success() {
        return Err(error("Cargo could not resolve the locked package offline. Check Cargo.lock and its cached or vendored dependencies"));
    }
    let metadata: Value = serde_json::from_slice(&bytes).map_err(error)?;
    let packages = metadata["packages"]
        .as_array()
        .ok_or_else(|| error("invalid Cargo metadata"))?;
    let mut root = None;
    for package in packages {
        let path = package["manifest_path"]
            .as_str()
            .ok_or_else(|| error("Cargo package has no manifest path"))?;
        if package["source"].is_null() {
            let path = Path::new(path).canonicalize().map_err(error)?;
            if !path.starts_with(source) {
                return Err(error(
                    "Cargo path dependencies must stay inside the Ku package's src tree",
                ));
            }
            if path == manifest_path {
                root = package["id"].as_str();
            }
        }
    }
    let root = root.ok_or_else(|| error("Cargo manifest does not name a local library package"))?;
    let target = scratch.join("cargo-target");
    let mut command = cargo_command(manifest, if cfg!(windows) { "rustc" } else { "build" });
    command
        .args([
            "--release",
            "--lib",
            "--jobs",
            "1",
            "--message-format=json",
            "--target",
            env!("KU_BUILD_TARGET"),
            "--target-dir",
        ])
        .arg(&target);
    if cfg!(windows) {
        command.args(["--", "--print", "native-static-libs"]);
        command.env("TMP", scratch).env("TEMP", scratch);
    }
    let (status, bytes) =
        run_build_process_capture_stdout(&mut command, COMMAND_LIMIT, TOOL_OUTPUT_LIMIT)
            .map_err(error)?;
    let messages: Vec<Value> = bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .filter_map(|line| serde_json::from_slice(line).ok())
        .collect();
    if !status.success() {
        let message = messages
            .iter()
            .rev()
            .find(|message| message["message"]["level"] == "error")
            .and_then(|message| message["message"]["message"].as_str())
            .unwrap_or("see the selected Cargo toolchain and package inputs");
        return Err(error(format!(
            "Cargo build failed: {}",
            message.chars().take(512).collect::<String>()
        )));
    }
    let mut outputs = messages
        .iter()
        .filter(|entry| {
            entry["reason"] == "compiler-artifact"
                && entry["package_id"] == root
                && entry["target"]["crate_types"]
                    .as_array()
                    .is_some_and(|xs| xs.iter().any(|x| x == "staticlib"))
        })
        .filter_map(|entry| entry["filenames"].as_array())
        .flatten()
        .filter_map(Value::as_str)
        .filter(|path| path.ends_with(".a") || (cfg!(windows) && path.ends_with(".lib")));
    let output = outputs
        .next()
        .filter(|_| outputs.next().is_none())
        .ok_or_else(|| {
            error(
                "Cargo must produce one staticlib archive. Set [lib] crate-type = [\"staticlib\"]",
            )
        })?;
    let output = Path::new(output).canonicalize().map_err(error)?;
    if !output.starts_with(target.canonicalize().map_err(error)?)
        || !output.is_file()
        || output.metadata().map_err(error)?.len() > 32 * 1024 * 1024
    {
        return Err(error(
            "Cargo archive is outside the private build directory or exceeds 32 MiB",
        ));
    }
    fs::copy(output, archive).map_err(error)?;
    if cfg!(windows) {
        let libraries = messages
            .iter()
            .filter(|message| {
                message["reason"] == "compiler-message" && message["package_id"] == root
            })
            .filter_map(|message| message["message"]["message"].as_str())
            .find_map(|message| message.strip_prefix("native-static-libs:"))
            .unwrap_or_default();
        windows_link_args(libraries, cfg!(target_env = "msvc"))
    } else {
        Ok(Vec::new())
    }
}

fn windows_link_args(libraries: &str, msvc: bool) -> KuResult<Vec<String>> {
    let mut args = Vec::new();
    for argument in libraries.split_ascii_whitespace() {
        let name = if msvc {
            // Rustc may name an import library either as a library file or
            // with the MSVC linker's /DEFAULTLIB shorthand.
            const DEFAULT_LIB: &str = "/defaultlib:";
            let default_library = argument
                .get(..DEFAULT_LIB.len())
                .filter(|prefix| prefix.eq_ignore_ascii_case(DEFAULT_LIB))
                .map(|_| &argument[DEFAULT_LIB.len()..]);
            default_library
                .unwrap_or(argument)
                .rsplit_once('.')
                .filter(|(_, suffix)| suffix.eq_ignore_ascii_case("lib"))
                .map(|(stem, _)| stem)
                .or(default_library)
        } else {
            argument
                .strip_prefix("-l")
                .map(|value| value.strip_prefix(':').unwrap_or(value))
        };
        let name = name
            .filter(|name| {
                !name.is_empty()
                    && name.as_bytes()[0].is_ascii_alphanumeric()
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
            })
            .ok_or_else(|| {
                error(format!(
                    "unsupported Windows static library linker argument {argument:?}"
                ))
            })?;
        // Clang maps -lname to name.lib for its MSVC linker driver.
        if msvc {
            args.push(format!("-l{name}"));
        } else {
            args.push(argument.to_owned());
        }
    }
    if msvc && args.iter().any(|arg| arg.eq_ignore_ascii_case("-lmsvcrt")) {
        // Rust uses the DLL CRT by default. The Clang driver adds libcmt
        // for a C translation unit unless its automatic CRT selection is
        // disabled. Keep the shim and Rust archive on the same CRT.
        args.extend(["-nostartfiles", "-fms-runtime-lib=dll", "-loldnames"].map(str::to_owned));
    }
    Ok(args)
}

fn go_command(go: &OsString) -> Command {
    let mut command = Command::new(go);
    for (key, _) in env::vars_os() {
        if key
            .to_str()
            .is_some_and(|name| name.starts_with("GO") || name.starts_with("CGO_"))
        {
            command.env_remove(key);
        }
    }
    command.envs([
        ("GOENV", "off"),
        ("GOWORK", "off"),
        ("GOTOOLCHAIN", "local"),
        ("GOPROXY", "off"),
        ("GOSUMDB", "off"),
        ("GOVCS", "*:off"),
        ("CGO_ENABLED", "1"),
    ]);
    command
}

fn build_go(manifest: &Path, scratch: &Path, archive: &Path, compiler: &OsString) -> KuResult<()> {
    let path = scratch.join(ARCHIVE);
    let mut command = go_command(&tool("KU_INTEROP_GO", "go"));
    command.current_dir(manifest.parent().expect("manifest has a parent"));
    let compiler = compiler
        .to_str()
        .ok_or_else(|| error("Go C compiler path must be UTF-8"))?;
    if compiler.contains(['\'', '"']) {
        return Err(error("Go C compiler path cannot contain quotes"));
    }
    if cfg!(windows) {
        command
            .env("TMP", scratch)
            .env("TEMP", scratch)
            .env("GOTMPDIR", scratch);
    }
    command
        .env("CC", format!("\"{compiler}\""))
        .env("GOCACHE", scratch.join("go-cache"))
        .args([
            "build",
            "-p",
            "1",
            "-mod=vendor",
            "-trimpath",
            "-buildmode=c-archive",
            "-o",
        ])
        .arg(&path)
        .arg(".");
    let status = run_build_process_bounded(&mut command, COMMAND_LIMIT).map_err(error)?;
    if !status.success() {
        return Err(error("Go build failed. Use a cgo package main with //export and include vendored dependencies"));
    }
    let metadata = fs::symlink_metadata(&path).map_err(error)?;
    if !metadata.is_file() || metadata.len() > 32 * 1024 * 1024 {
        return Err(error("Go archive is not a regular file or exceeds 32 MiB"));
    }
    fs::rename(path, archive).map_err(error)
}
