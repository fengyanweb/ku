//! GNU string.h and POSIX libgen.h reserve path helper names. Keep a
//! collision detectable even on hosts where those headers are not included.
#[path = "support/native_pg_harness.rs"]
#[allow(dead_code)]
mod harness;
use harness::{compile_harness, emit_c, run_bounded, TempDir, RUN_LIMITS, RUN_TIMEOUT};

#[test]
fn posix_path_helpers_and_their_escaped_spellings_are_distinct() {
    let temp = TempDir::new("path-symbols");
    let dir = temp.path();
    let code = emit_c(
        dir,
        r#"
fn basename(n: int): int { return n + 1 }
fn dirname(n: int): int { return basename(n) + 2 }
fn ku_c_name_basename(n: int): int { return n + 3 }
fn main() { println(dirname(4) + ku_c_name_basename(5)) }
"#,
    );
    for symbol in ["basename", "dirname", "ku_c_name_basename"] {
        assert!(code.contains(&format!(" ku_c_name_{symbol}(")));
    }
    if let Some(exe) = compile_harness(dir, &dir.join("main.c"), "path-test") {
        let output = run_bounded(
            std::process::Command::new(exe).current_dir(dir),
            RUN_TIMEOUT,
            RUN_LIMITS,
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "15");
    }
}

#[test]
fn posix_select_and_escaped_spellings_remain_distinct() {
    let temp = TempDir::new("select-symbols");
    let dir = temp.path();
    let code = emit_c(
        dir,
        r#"
fn select(n: int): int { return n + 1 }
fn pselect(n: int): int { return select(n) * 2 }
fn ku_c_name_select(n: int): int { return n + 3 }
fn main() { println(pselect(4) + ku_c_name_select(5)) }
"#,
    );
    for symbol in ["select", "pselect", "ku_c_name_select"] {
        assert!(code.contains(&format!(" ku_c_name_{symbol}(")));
    }
    if let Some(exe) = compile_harness(dir, &dir.join("main.c"), "select-test") {
        let output = run_bounded(
            std::process::Command::new(exe).current_dir(dir),
            RUN_TIMEOUT,
            RUN_LIMITS,
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "18");
    }
}
