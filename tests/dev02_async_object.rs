//! Bare structural reads and recoverable dynamic lookups must stay distinct.
#[allow(dead_code)]
#[path = "support/native_pg_harness.rs"]
mod harness;

use harness::{run_bounded, TempDir, BUILD_LIMITS, BUILD_TIMEOUT, RUN_LIMITS, RUN_TIMEOUT};
use std::{fs, process::Command};

fn compare(source: &str, expected: &str, error: Option<&str>) {
    let dir = TempDir::new("async-object");
    let cli =
        std::env::var_os("KU_DEV02_INSTALLED").unwrap_or_else(|| env!("CARGO_BIN_EXE_ku").into());
    let file = dir.path().join("main.ku");
    let program = dir
        .path()
        .join(format!("test{}", std::env::consts::EXE_SUFFIX));
    fs::write(&file, source).unwrap();
    let before = run_bounded(
        Command::new(&cli)
            .current_dir(dir.path())
            .args(["run", "--offline", "main.ku"]),
        RUN_TIMEOUT,
        RUN_LIMITS,
    )
    .unwrap();
    let build = run_bounded(
        Command::new(&cli)
            .current_dir(dir.path())
            .args([
                "build",
                "--offline",
                "--release",
                "--emit-c",
                "main.ku",
                "-o",
            ])
            .arg(&program),
        BUILD_TIMEOUT,
        BUILD_LIMITS,
    )
    .unwrap();
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(String::from_utf8_lossy(&build.stdout).contains("native c ok:"));
    fs::remove_file(file).unwrap();
    let native = run_bounded(
        Command::new(&program).current_dir(dir.path()),
        RUN_TIMEOUT,
        RUN_LIMITS,
    )
    .unwrap();
    for output in [before, native] {
        assert_eq!(
            output.status.code(),
            Some(i32::from(error.is_some())),
            "{output:?}"
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
            expected,
            "{output:?}"
        );
        if let Some(message) = error {
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(message),
                "{output:?}"
            );
        } else {
            assert!(output.stderr.is_empty(), "{output:?}");
        }
    }
}

#[test]
fn structural_task_fields_are_values_and_question_mark_still_returns_errors() {
    compare(
        r#"
        async fn key():str! {println(1) return ok("name")}
        async fn main():null!{
            item={name:"计"+"算",n:3,active:true,empty:null}
            k="n"
            println(item[k])
            first=item[(await key())?]
            n=item.n
            println(n+4)
            println(item["active"])
            println(item["empty"])
            println(item["n"]?.as_int()?)
            try {bad=item["absent"]?} catch(e){println(e.code)}
            println(first)
            println(item.name)
            return ok(null)
        }
    "#,
        "3\n1\n7\ntrue\nnull\n3\nmissing_key\n计算\n计算\n",
        None,
    );
}

#[test]
fn missing_bare_index_in_task_is_a_hard_error() {
    compare(
        r#"
        async fn main():null!{
            item={name:"计"+"算",n:3}
            key="不存在"
            try {bad=item[key] println(bad)} catch(e){println("caught")}
            println("continued")
            return ok(null)
        }
    "#,
        "",
        Some("object has no key '不存在'"),
    );
}
