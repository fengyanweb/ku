//! Local receipt for a verified, already installed native output. Never load
//! executable content from a project cache. No receipt is needed for correctness.
//! Scope: Apple CLT with no overrides. Other tools and opaque pack inputs
//! retain the checked compile/link path until their input closure is available.
use super::{
    native_output_path_digest, CCompilerCandidate, CSourceFeatures, LinkUse, StagedLinkLibrary,
    TempBuildDir, VerifiedLinkOutput,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::{
    env, fs,
    io::{Read, Seek},
    path::{Component, Path, PathBuf},
    process::Command,
    time::SystemTime,
};

const CLT: &str = "/Library/Developer/CommandLineTools";
const MAX_RECORD: u64 = 256 * 1024;
const MAX_INPUTS: usize = 2048;
const MAX_OUTPUT: u64 = 64 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    generated_inputs: [u8; 32],
    inputs: BTreeSet<String>,
    fingerprint: [u8; 32],
}

pub(super) struct Attempt<'a> {
    slot: PathBuf,
    source: &'a Path,
    output: &'a Path,
    pg: Option<&'a Path>,
    tracking: TempBuildDir,
    started: SystemTime,
    generated: fs::Metadata,
    base: Sha256,
}

pub(super) struct Publication {
    slot: PathBuf,
    record: Vec<u8>,
}

fn field(hash: &mut Sha256, value: &[u8]) {
    hash.update((value.len() as u64).to_le_bytes());
    hash.update(value);
}

fn metadata(hash: &mut Sha256, meta: &fs::Metadata) {
    for x in [
        meta.dev(),
        meta.ino(),
        meta.len(),
        u64::from(meta.mode()),
        meta.mtime() as u64,
        meta.mtime_nsec() as u64,
        meta.ctime() as u64,
        meta.ctime_nsec() as u64,
    ] {
        hash.update(x.to_le_bytes());
    }
}

fn small(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 == meta.len()).then_some(bytes)
}

fn manifest(hash: &mut Sha256, path: &Path) -> Option<()> {
    field(hash, path.as_os_str().as_bytes());
    if path.try_exists().ok()? {
        hash.update([1]);
        field(hash, &small(path, 4 * 1024 * 1024)?);
    } else {
        hash.update([0]);
    }
    Some(())
}

// Only the OS-selected per-user directory. TMPDIR, HOME and the source
// tree are not authorities for deciding whether a binary was built by Ku.
fn slot(output: &Path, cwd: &Path) -> Option<PathBuf> {
    let mut buf = [0u8; 4096];
    // SAFETY: confstr receives the extent of this writable byte array.
    let n = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if n <= 1 || n > buf.len() {
        return None;
    }
    let root = Path::new(std::ffi::OsStr::from_bytes(&buf[..n - 1]));
    let private = |p: &Path| {
        // SAFETY: geteuid has no parameters or preconditions.
        let uid = unsafe { libc::geteuid() };
        fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
    };
    if !root.is_absolute() || !private(root) {
        return None;
    }
    let dir = root.join("ku-native-reuse-v1");
    if !dir.try_exists().ok()? {
        fs::DirBuilder::new().mode(0o700).create(&dir).ok()?;
    }
    // 256 bounded slots per user. Collisions lose a hit, never select an
    // output: the full path and file digest must still match the record.
    let id = native_output_path_digest(output, cwd);
    let index = Sha256::digest(id.as_bytes())[0];
    private(&dir).then(|| dir.join(format!("{index:02x}.json")))
}

fn toolchain(hash: &mut Sha256, candidate: &CCompilerCandidate) -> Option<()> {
    if candidate.program != "clang"
        || candidate.explicitly_configured
        || !candidate.args.is_empty()
        || env::var_os("KU_NATIVE_REUSE").is_some_and(|v| v != "1")
    {
        return None;
    }
    let path = env::var_os("PATH")?;
    let driver = env::split_paths(&path)
        .map(|d| d.join("clang"))
        .find(|p| p.exists())?;
    if driver != Path::new("/usr/bin/clang")
        || fs::canonicalize("/var/db/xcode_select_link").ok()? != Path::new(CLT)
    {
        return None;
    }
    field(hash, path.as_bytes());
    // Apple launcher tools export these default roots even for children
    // such as Python-based build drivers. Other roots need independent
    // header/config search tracking and therefore cannot opt in.
    for (name, expected) in [
        (
            "SDKROOT",
            "/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk",
        ),
        ("CPATH", "/usr/local/include"),
        ("LIBRARY_PATH", "/usr/local/lib"),
    ] {
        let value = env::var_os(name);
        if value.as_ref().is_some_and(|v| v != expected) {
            return None;
        }
        hash.update([value.is_some() as u8]);
    }
    // Decline custom include/search roots and tools, don't guess at their dependencies.
    for name in [
        "DEVELOPER_DIR",
        "TOOLCHAINS",
        "C_INCLUDE_PATH",
        "CPLUS_INCLUDE_PATH",
        "OBJC_INCLUDE_PATH",
        "COMPILER_PATH",
        "GCC_EXEC_PREFIX",
        "MACOSX_DEPLOYMENT_TARGET",
        "SOURCE_DATE_EPOCH",
        "LD",
        "CCC_OVERRIDE_OPTIONS",
        "CCC_PRINT_OPTIONS",
        "ARCHFLAGS",
        "XCRUN_TOOLCHAIN",
        "XCRUN_SDK",
        "RC_ARCHS",
        "RC_CFLAGS",
        "XDG_CONFIG_HOME",
    ] {
        if env::var_os(name).is_some() {
            return None;
        }
    }
    if env::vars_os().any(|(k, _)| {
        ["DYLD_", "CLANG_", "LD_", "CC_PRINT_", "__XCODE_"]
            .iter()
            .any(|prefix| k.as_bytes().starts_with(prefix.as_bytes()))
    }) {
        return None;
    }
    if Path::new(&env::var_os("HOME")?)
        .join(".config/clang")
        .try_exists()
        .ok()?
        || Path::new("/etc/clang").try_exists().ok()?
    {
        return None;
    }
    for path in [
        "/usr/bin/clang",
        "/usr/bin/ld",
        "/usr/bin/xcrun",
        "/Library/Developer/CommandLineTools/usr/bin/clang",
        "/Library/Developer/CommandLineTools/usr/bin/ld",
        "/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/SDKSettings.json",
    ] {
        let info = fs::metadata(path).ok()?;
        if !info.is_file() || info.uid() != 0 || info.mode() & 0o022 != 0 {
            return None;
        }
        metadata(hash, &info);
    }
    Some(())
}

fn digest(hash: &mut Sha256, file: &mut fs::File) -> Option<()> {
    file.rewind().ok()?;
    let len = file.metadata().ok()?.len();
    if len > MAX_OUTPUT {
        return None;
    }
    hash.update(len.to_le_bytes());
    let mut limited = file.take(len + 1);
    let mut buf = [0; 32768];
    let mut total = 0;
    loop {
        let n = limited.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        total += n as u64;
    }
    (total == len).then_some(())
}

impl<'a> Attempt<'a> {
    pub(super) fn begin(
        invocation: &LinkUse<'a>,
        candidate: &CCompilerCandidate,
        features: CSourceFeatures,
        pg: Option<&'a StagedLinkLibrary>,
    ) -> Option<Self> {
        let LinkUse::Build(plan, options) = *invocation else {
            return None;
        };
        if options.clean
            || options.static_link
            || options.target.is_some()
            || features.native_calendar
            || features.native_http_client
            || features.native_tls
            || features.libmysql
            || features.interop
            || features.zstd
            || features.zlib
        {
            return None;
        }
        let started = SystemTime::now();
        let mut base = Sha256::new();
        field(&mut base, b"Ku native reuse macOS CLT v1");
        toolchain(&mut base, candidate)?;
        let cwd = env::current_dir().ok()?;
        let source = plan.native_c_output.as_path();
        let output = plan.output.as_path();
        let exe = env::current_exe().ok()?;
        field(&mut base, env!("KU_BUILD_IDENTITY_SHA256").as_bytes());
        field(&mut base, env!("KU_BUILD_SOURCE_COMMIT").as_bytes());
        metadata(&mut base, &fs::metadata(&exe).ok()?);
        field(&mut base, options.profile.as_str().as_bytes());
        field(
            &mut base,
            format!("{:?}", options.dependency_mode).as_bytes(),
        );
        base.update([
            options.lto as u8,
            options.strip as u8,
            features.math as u8,
            features.pthreads as u8,
        ]);
        for p in [&cwd, &exe, &plan.entry, source, output] {
            field(&mut base, p.as_os_str().as_bytes());
        }
        field(&mut base, plan.source.as_bytes());
        let sdk = exe.parent()?;
        for name in ["ku-runtime.json", "ku-runtime-deps.json"] {
            manifest(&mut base, &sdk.join(name))?;
        }
        if let Some(p) = plan
            .entry
            .ancestors()
            .skip(1)
            .find(|p| p.join("ku.mod").is_file())
        {
            for name in ["ku.mod", "ku.lock"] {
                manifest(&mut base, &p.join(name))?;
            }
        }
        if let Some(library) = pg {
            base.update(library.sha256);
            field(&mut base, env::var_os("KU_PG_LIB")?.as_bytes());
        }
        let generated = fs::symlink_metadata(source).ok()?;
        if !generated.is_file() || generated.nlink() != 1 {
            return None;
        }
        digest(&mut base, &mut fs::File::open(source).ok()?)?;
        let slot = slot(output, &cwd)?;
        let tracking = TempBuildDir::create_private_in(slot.parent()?, "native-deps").ok()?;
        Some(Self {
            slot,
            source,
            output,
            pg: pg.map(StagedLinkLibrary::path),
            tracking,
            started,
            generated,
            base,
        })
    }

    pub(super) fn collect_dependencies(&self, command: &mut Command) {
        let root = self.tracking.path();
        command
            .args(["-MD", "-MT", "ku", "-MF"])
            .arg(root.join("cc.d"))
            .args(["-Xlinker", "-dependency_info", "-Xlinker"])
            .arg(root.join("ld.dep"));
    }

    fn dependencies(&self) -> Option<BTreeSet<String>> {
        let root = self.tracking.path();
        let data = String::from_utf8(small(&root.join("cc.d"), MAX_RECORD)?).ok()?;
        let flat = data
            .strip_prefix("ku:")?
            .replace("\\\n", " ")
            .replace("\\ ", "\u{1}");
        let mut parts = flat.split_ascii_whitespace();
        let input = parts.next()?.replace('\u{1}', " ");
        if Path::new(&input) != self.source {
            return None;
        }
        let mut files = BTreeSet::new();
        for file in parts {
            if !Path::new(file).starts_with(CLT) || file.contains(['\\', '\u{1}']) {
                return None;
            }
            files.insert(file.to_owned());
        }
        if files.is_empty() {
            return None;
        }
        let data = small(&root.join("ld.dep"), MAX_RECORD)?;
        let mut fields = data.strip_prefix(&[0u8])?.splitn(2, |b| *b == 0);
        fields.next()?;
        let records = fields.next()?;
        let mut object = false;
        let mut system = false;
        for entry in records.split(|b| *b == 0).filter(|s| !s.is_empty()) {
            let name = std::str::from_utf8(&entry[1..]).ok()?;
            let path = Path::new(name);
            match entry[0] {
                0x10 if self.pg == Some(path) => continue,
                0x10 if path.starts_with(CLT) => {
                    system |= path.ends_with("libSystem.tbd");
                    files.insert(name.to_owned());
                }
                0x10 if !object
                    && path.extension()?.to_str()? == "o"
                    && !path.try_exists().ok()? =>
                {
                    object = true
                }
                0x11 if path.starts_with(CLT) || path.starts_with("/usr/local/lib") => {
                    files.insert(name.to_owned());
                }
                0x40 => (),
                _ => return None,
            }
        }
        (system && object && files.len() <= MAX_INPUTS).then_some(files)
    }

    fn fingerprint(
        &self,
        inputs: &BTreeSet<String>,
        output: &mut VerifiedLinkOutput,
    ) -> Option<[u8; 32]> {
        if inputs.len() > MAX_INPUTS || inputs.is_empty() {
            return None;
        }
        let mut hash = self.base.clone();
        let mut dirs = BTreeSet::new();
        for p in inputs {
            let path = Path::new(p);
            if !(path.starts_with(CLT) || path.starts_with("/usr/local/lib"))
                || path.components().any(|x| matches!(x, Component::ParentDir))
            {
                return None;
            }
            field(&mut hash, p.as_bytes());
            // Include failed library lookups and parent directories so a new
            // higher-priority SDK candidate also invalidates a previous hit.
            match fs::metadata(path) {
                Ok(m)
                    if m.is_file()
                        && m.uid() == 0
                        && m.mode() & 0o022 == 0
                        && m.modified().ok()? <= self.started =>
                {
                    metadata(&mut hash, &m)
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => hash.update([0]),
                _ => return None,
            }
            if let Some(parent) = path.parent() {
                dirs.insert(parent.to_owned());
                // A newly installed local header may shadow a system one.
                // Watch nested include roots too (e.g. sys/socket.h).
                if let Some((_, sub)) = p.split_once("/include/") {
                    let mut local = PathBuf::from("/usr/local/include");
                    for part in Path::new(sub).parent()?.components() {
                        let Component::Normal(name) = part else {
                            return None;
                        };
                        local.push(name);
                        dirs.insert(local.clone());
                    }
                }
            }
        }
        for dir in dirs.iter().map(PathBuf::as_path).chain([
            Path::new("/usr/local/include"),
            Path::new("/usr/local/lib"),
            Path::new("/Library/Developer/CommandLineTools/usr/bin"),
            Path::new("/Library/Developer/CommandLineTools/usr/lib/clang"),
            Path::new("/Library/Developer/CommandLineTools/SDKs"),
            Path::new("/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk/usr/local/include"),
        ]) {
            field(&mut hash, dir.as_os_str().as_bytes());
            match fs::metadata(dir) {
                Ok(m) => metadata(&mut hash, &m),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => hash.update([0]),
                Err(_) => return None,
            }
        }
        let m = fs::symlink_metadata(self.source).ok()?;
        let mut before = Sha256::new();
        let mut after = Sha256::new();
        metadata(&mut before, &self.generated);
        metadata(&mut after, &m);
        if before.finalize() != after.finalize() {
            return None;
        }
        let meta = output.file.metadata().ok()?;
        if meta.mode() & 0o100 == 0 || meta.nlink() != 1 || meta.mode() & 0o6022 != 0 {
            return None;
        }
        digest(&mut hash, &mut output.file)?;
        output.verify_current_path().ok()?;
        Some(hash.finalize().into())
    }

    fn matches_checked(&self) -> Option<bool> {
        let record: Record = serde_json::from_slice(&small(&self.slot, MAX_RECORD)?).ok()?;
        // A changed translation unit or build configuration cannot hit. Avoid
        // opening the old binary and walking its system dependencies on a miss.
        // A matching prefix is only a filter; still verify the full fingerprint.
        let generated_inputs: [u8; 32] = self.base.clone().finalize().into();
        if record.generated_inputs != generated_inputs {
            return Some(false);
        }
        let mut current = VerifiedLinkOutput::open(self.output).ok()?;
        Some(self.fingerprint(&record.inputs, &mut current)? == record.fingerprint)
    }
    pub(super) fn matches(&self) -> bool {
        self.matches_checked() == Some(true)
    }
    pub(super) fn finish(self, verified: &mut VerifiedLinkOutput) -> Option<Publication> {
        let inputs = self.dependencies()?;
        let fingerprint = self.fingerprint(&inputs, verified)?;
        let record = serde_json::to_vec(&Record {
            generated_inputs: self.base.clone().finalize().into(),
            inputs,
            fingerprint,
        })
        .ok()?;
        (record.len() as u64 <= MAX_RECORD).then_some(Publication {
            slot: self.slot,
            record,
        })
    }
}

impl Publication {
    pub(super) fn publish(self) {
        // No partially written file is ever a receipt. Cache I/O failure
        // cannot turn a completed build into a failed build.
        let Some(parent) = self.slot.parent() else {
            return;
        };
        let Ok(tmp) = TempBuildDir::create_private_in(parent, "publish") else {
            return;
        };
        let file = tmp.path().join("record");
        if fs::write(&file, self.record).is_ok() {
            let _ = fs::rename(file, self.slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn private_receipt_rejects_partial_records_and_changed_outputs() {
        let dir = TempBuildDir::create_private("reuse-test").unwrap();
        let source = dir.path().join("unit.c");
        let output = dir.path().join("app");
        fs::write(&source, "int main(void) { return 0; }").unwrap();
        fs::write(&output, b"fixture").unwrap();
        fs::set_permissions(&output, fs::Permissions::from_mode(0o700)).unwrap();
        let mut attempt = Attempt {
            slot: dir.path().join("receipt"),
            source: &source,
            output: &output,
            pg: None,
            tracking: TempBuildDir::create_private_in(dir.path(), "deps").unwrap(),
            started: SystemTime::now(),
            generated: fs::metadata(&source).unwrap(),
            base: Sha256::new(),
        };
        // A failed system lookup is an input too. The test needs no actual SDK.
        let inputs = BTreeSet::from([format!("{CLT}/ku-absent-fixture.tbd")]);
        let mut opened = VerifiedLinkOutput::open(&output).unwrap();
        let fingerprint = attempt.fingerprint(&inputs, &mut opened).unwrap();
        let record = serde_json::to_vec(&Record {
            generated_inputs: attempt.base.clone().finalize().into(),
            inputs,
            fingerprint,
        })
        .unwrap();
        let publish = || {
            Publication {
                slot: attempt.slot.clone(),
                record: record.clone(),
            }
            .publish()
        };
        assert!(!attempt.matches());
        publish();
        assert!(attempt.matches());
        // Without an output file, only the input mismatch can reject early.
        let moved = dir.path().join("aside");
        fs::rename(&output, &moved).unwrap();
        attempt.base.update(b"edited source");
        assert_eq!(attempt.matches_checked(), Some(false));
        attempt.base = Sha256::new();
        assert_eq!(attempt.matches_checked(), None);
        fs::rename(&moved, &output).unwrap();
        fs::write(&attempt.slot, &record[..record.len() / 2]).unwrap();
        assert!(!attempt.matches());
        fs::write(&attempt.slot, vec![0u8; MAX_RECORD as usize + 1]).unwrap();
        assert!(!attempt.matches());
        publish();
        assert!(attempt.matches());
        fs::write(&output, b"changed").unwrap();
        assert!(!attempt.matches());
    }
}
