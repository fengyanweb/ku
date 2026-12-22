//! Optional bridge for trusted local tools. Only imported applications link it.
use serde_json::{Value, json};
use std::ffi::{CStr, CString, c_char};

type Reply = Result<Value, &'static str>;

// The Ku bridge hands us call-scoped, NUL-terminated C strings. Never retain them.
unsafe fn input<'a>(raw: *const c_char) -> Result<&'a str, &'static str> {
    if raw.is_null() {
        return Err("missing adapter input");
    }
    unsafe { CStr::from_ptr(raw) }
        .to_str()
        .map_err(|_| "expected UTF-8 input")
}

fn send(op: impl FnOnce() -> Reply + std::panic::UnwindSafe) -> *mut c_char {
    std::panic::catch_unwind(|| {
        let value = op().unwrap_or_else(|reason| json!({"error": reason}));
        CString::new(value.to_string()).map_or(std::ptr::null_mut(), CString::into_raw)
    })
    .unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn devtools_release(text: *mut c_char) {
    // Bound as owned_cstr, so the bridge returns this allocation exactly once.
    if !text.is_null() {
        drop(unsafe { CString::from_raw(text) });
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn devtools_env(name: *const c_char) -> *mut c_char {
    send(|| {
        let key = unsafe { input(name)? };
        if key.is_empty() || key.len() > 255 || key.contains('=') {
            return Err("invalid environment variable name");
        }
        let value = std::env::var(key).map_err(|e| match e {
            std::env::VarError::NotPresent => "environment variable is not set",
            std::env::VarError::NotUnicode(_) => "environment variable is not UTF-8",
        })?;
        if value.len() > 65536 {
            return Err("environment value exceeds 65536 UTF-8 bytes");
        }
        Ok(json!({"error":"", "value":value}))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn devtools_run(
    program: *const c_char,
    arguments: *const c_char,
    timeout_ms: i64,
) -> *mut c_char {
    send(|| unsafe { run(input(program)?, input(arguments)?, None, timeout_ms) })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn devtools_run_input(
    program: *const c_char,
    arguments: *const c_char,
    stdin: *const c_char,
    timeout_ms: i64,
) -> *mut c_char {
    send(|| unsafe {
        let text = input(stdin)?;
        if text.len() > 65536 {
            return Err("stdin exceeds 65536 UTF-8 bytes");
        }
        run(input(program)?, input(arguments)?, Some(text), timeout_ms)
    })
}

fn run(path: &str, arguments: &str, stdin: Option<&str>, timeout_ms: i64) -> Reply {
    if !std::path::Path::new(path).is_absolute() {
        return Err("use an absolute executable path");
    }
    if !(1..=30000).contains(&timeout_ms) {
        return Err("timeout must be 1 to 30000 milliseconds");
    }
    let args: Vec<String> =
        serde_json::from_str(arguments).map_err(|_| "expected an argument list")?;
    if args.len() > 128
        || args.iter().map(String::len).sum::<usize>() > 65536
        || args.iter().any(|s| s.contains('\0'))
    {
        return Err("invalid or oversized argument list");
    }
    #[cfg(unix)]
    return unix::run(
        path,
        args,
        stdin,
        std::time::Duration::from_millis(timeout_ms as u64),
    );
    #[cfg(not(unix))]
    {
        let _ = stdin;
        Err("this adapter needs Unix process groups")
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::io::{ErrorKind, Read};
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, ExitStatus, Stdio};
    use std::time::{Duration, Instant};

    struct Group {
        child: Child,
        owned: bool,
    }

    impl Group {
        fn exited(&mut self) -> Result<bool, &'static str> {
            // WNOWAIT keeps the group leader reserved until cleanup; a reused
            // PID must never be targeted by a delayed kill on timeout.
            let mut status: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let result = unsafe {
                libc::waitid(
                    libc::P_PID,
                    self.child.id(),
                    &mut status,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            };
            if result < 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::ECHILD) {
                    self.owned = false;
                }
                if error.kind() == ErrorKind::Interrupted {
                    return Ok(false);
                }
                return Err("child state unavailable");
            }
            Ok(unsafe { status.si_pid() } != 0)
        }

        fn reap(&mut self) -> Result<ExitStatus, &'static str> {
            // Only our child group, never the caller's process group.
            if unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) } != 0 {
                let _ = self.child.kill();
            }
            self.owned = false;
            self.child.wait().map_err(|_| "child wait failed")
        }
    }

    impl Drop for Group {
        fn drop(&mut self) {
            if self.owned {
                let _ = self.reap();
            }
        }
    }

    fn nonblocking(pipe: &impl AsRawFd) -> Result<(), &'static str> {
        let fd = pipe.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err("could not monitor child pipe");
        }
        Ok(())
    }

    fn drain(
        pipe: &mut impl Read,
        out: &mut Vec<u8>,
        left: &mut usize,
    ) -> Result<(), &'static str> {
        let mut buf = [0; 4096];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) => return Ok(()),
                Ok(n) => {
                    *left = left
                        .checked_sub(n)
                        .ok_or("combined child output exceeds 65536 bytes")?;
                    out.extend_from_slice(&buf[..n]);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    return Ok(());
                }
                Err(_) => return Err("child output read failed"),
            }
        }
    }

    // A blocking write_all can deadlock with a child that fills stdout before
    // reading stdin. Send once per drain cycle, never changing SIGPIPE handling
    // for the Ku host. A child may deliberately exit before reading all input.
    fn pump_input(writer: &mut Option<UnixStream>, bytes: &mut &[u8]) -> Result<(), &'static str> {
        let Some(stream) = writer else { return Ok(()) };
        if !bytes.is_empty() {
            // SAFETY: the socket stays open and the byte slice is valid for the call.
            let n = unsafe {
                libc::send(
                    stream.as_raw_fd(),
                    bytes.as_ptr().cast(),
                    bytes.len(),
                    libc::MSG_NOSIGNAL,
                )
            };
            if n < 0 {
                match std::io::Error::last_os_error().kind() {
                    ErrorKind::WouldBlock | ErrorKind::Interrupted => return Ok(()),
                    ErrorKind::BrokenPipe | ErrorKind::ConnectionReset => (),
                    _ => return Err("child stdin write failed"),
                }
            } else if n == 0 {
                return Err("child stdin write stalled");
            } else {
                *bytes = &bytes[n as usize..];
                if !bytes.is_empty() {
                    return Ok(());
                }
            }
        }
        *writer = None; // EOF, including the empty-input case.
        Ok(())
    }

    pub(super) fn run(
        program: &str,
        args: Vec<String>,
        stdin: Option<&str>,
        timeout: Duration,
    ) -> Reply {
        let deadline = Instant::now() + timeout;
        let (input, mut writer) = if stdin.is_some() {
            let (writer, reader) = UnixStream::pair().map_err(|_| "could not open child stdin")?;
            nonblocking(&writer)?;
            (Stdio::from(OwnedFd::from(reader)), Some(writer))
        } else {
            (Stdio::null(), None)
        };
        let mut pending = stdin.unwrap_or_default().as_bytes();
        let child = Command::new(program)
            .args(args)
            .env_clear()
            .stdin(input)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|_| "could not start executable")?;
        let mut child = Group { child, owned: true };
        let mut out = child
            .child
            .stdout
            .take()
            .ok_or("child stdout unavailable")?;
        let mut err = child
            .child
            .stderr
            .take()
            .ok_or("child stderr unavailable")?;
        nonblocking(&out)?;
        nonblocking(&err)?;
        let (mut stdout, mut stderr, mut left) = (Vec::new(), Vec::new(), 65536);
        loop {
            drain(&mut out, &mut stdout, &mut left)?;
            drain(&mut err, &mut stderr, &mut left)?;
            if Instant::now() >= deadline {
                return Err("child timeout");
            }
            if child.exited()? {
                break;
            }
            pump_input(&mut writer, &mut pending)?;
            std::thread::sleep(
                Duration::from_millis(2).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
        let status = child.reap()?.code().ok_or("child terminated by signal")?;
        drain(&mut out, &mut stdout, &mut left)?;
        drain(&mut err, &mut stderr, &mut left)?;
        let stdout = String::from_utf8(stdout).map_err(|_| "child stdout is not UTF-8")?;
        let stderr = String::from_utf8(stderr).map_err(|_| "child stderr is not UTF-8")?;
        Ok(json!({"status":status, "stdout":stdout, "stderr":stderr, "error":""}))
    }
}
