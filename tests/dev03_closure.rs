//! A synchronous closure factory may escape into a Task without exposing
//! addresses into a synchronous stack frame. Exercise the actual C host.
#[allow(dead_code)]
#[path = "support/native_pg_harness.rs"]
mod harness;
#[path = "support/native_allocation_harness.rs"]
mod native_allocation_harness;
#[path = "support/native_task_ledger.rs"]
mod native_task_ledger;

use harness::{
    compile_harness, run_bounded, TempDir, NATIVE_THREAD_LIFECYCLE_HARNESS, RUN_LIMITS, RUN_TIMEOUT,
};
use ku::{backend::c, checker::Checker, ir::task_lower, lexer::Lexer, parser::Parser};
use native_allocation_harness::ALLOCATION_HOOK;
use native_task_ledger::{LEDGER_LOCK, LOCKED_ALLOCATIONS};
use std::{fs, process::Command};

fn task_c(source: &str) -> String {
    let ast = Parser::new(Lexer::new(source).lex().unwrap())
        .parse_program()
        .unwrap();
    Checker::new().check(&ast).unwrap();
    let native = task_lower::lower_program(&ast).unwrap();
    c::generate_native_task_c_source(&native, &Default::default()).unwrap()
}

fn once(s: String, from: &str, to: &str) -> String {
    assert_eq!(s.matches(from).count(), 1, "fixture anchor {from}");
    s.replacen(from, to, 1)
}

#[test]
fn owned_captures_remain_live_through_suspend_and_release_on_all_exits() {
    let source = r#"
fn Make(prefix:str, suffix:str, unused:str):fn(int):int {
    return (n:int) => prefix.len() + suffix.byte_len() + n
}
async fn Tick(n:int):int! { return ok(n) }
async fn main():null! {
    prefix = "shadow"
    f = Make("小"+"猫", "aa"+"bb", "unused"+"!")
    g:fn(int):int = f.clone()
    println(g((await Tick(5))?))
    println(f(-1))
    println(prefix)
    return ok(null)
}
"#;
    let c = task_c(source);
    // Refuse only the second heap string after a prior capture has acquired
    // its own storage. The real charge reconciliation code stays unchanged.
    let allocation = once(
        LOCKED_ALLOCATIONS.into(),
        "void* p=ku_perf_malloc(size);",
        r#"
        void* p;
        if (size==6u) seen_prefix=1;
        if (oom && size==4u) {
            CHECK(seen_prefix && !denied);
            denied=1;
            p=NULL;
        } else p=ku_perf_malloc(size);
    "#,
    );
    let c = once(
        c,
        "typedef struct KuString {",
        &format!(
            "{NATIVE_THREAD_LIFECYCLE_HARNESS}\n{LEDGER_LOCK}\n{ALLOCATION_HOOK}\n
        static int cancel, oom, denied, seen_prefix;
        {allocation}
        static KuTestEvent reached, release_child;
        typedef struct KuString {{"
        ),
    );
    let c = once(
        c,
        "ku_task_root_worker_count(), startup_deadline);",
        "1u, startup_deadline);",
    );
    // A single worker can only enter the child after the parent has
    // handed back its poll. Cancel the real owner while the child is held.
    let resume = "static uint32_t ku_task_0_resume(void* raw) {";
    let c = once(
        c,
        resume,
        &format!(
            "{resume}
        if (cancel) {{
            CHECK(ku_test_event_set(&reached));
            CHECK(ku_test_event_wait(&release_child, 2000u));
        }}"
        ),
    );
    let start = "status = ku_task_1_start_value(&ku_task_root_driver, &root);";
    let c = once(
        c,
        start,
        &format!(
            "{start}
        if (cancel) {{
            CHECK(ku_test_event_wait(&reached, 2000u));
            CHECK(ku_task_driver_request_cancel(&root.ticket, &root.owner.lease,
                KU_TASK_CONTROL_CANCELLED, ku_task_driver_now_ms()+2000u)==KU_TASK_CONTROL_OK);
            CHECK(ku_test_event_set(&release_child));
        }}"
        ),
    );
    let mut c = once(c, "int main(void) {", "static int run_root(void) {");
    c.push_str(
        r#"
int main(int argc, char** argv) {
    CHECK(argc==2);
    cancel = strcmp(argv[1],"cancel")==0;
    oom = strcmp(argv[1],"oom")==0;
    CHECK(ku_test_event_init(&reached) && ku_test_event_init(&release_child));
    int rc=run_root();
    CHECK(ku_test_event_destroy(&reached) && ku_test_event_destroy(&release_child));
    FixtureLedger ledger=fixture_ledger();
    CHECK(denied==oom && ledger.calls && !ledger.allocations && !ledger.bytes && !ledger.overflow);
    return rc;
}
"#,
    );
    let dir = TempDir::new("factory-capture");
    let path = dir.path().join("factory.c");
    fs::write(&path, c).unwrap();
    let exe =
        compile_harness(dir.path(), &path, "factory").expect("C compiler for Task regression");
    for (mode, status, stdout) in [
        ("success", 0, "11\n5\nshadow\n"),
        ("oom", 1, ""),
        ("cancel", 1, ""),
    ] {
        let output = run_bounded(
            Command::new(&exe).arg(mode).current_dir(dir.path()),
            RUN_TIMEOUT,
            RUN_LIMITS,
        )
        .unwrap();
        assert_eq!(
            output.status.code(),
            Some(status),
            "{mode}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).replace('\r', ""),
            stdout
        );
        if mode == "cancel" {
            assert!(String::from_utf8_lossy(&output.stderr).contains("task cancelled"));
        }
    }
}

#[test]
fn factory_inputs_snapshot_before_await_and_each_loop_has_distinct_captures() {
    let source = r#"
fn Make(xs:[int], add:int):fn(int):int {
    return (n:int)=>xs.len()+add+n
}
async fn Tick(n:int):int!{println(n) return ok(n)}
async fn main():null! {
    for i in 3 {
        f = Make([i,i+1], (await Tick(i))?)
        g = Make([i], i+10)
        println(f((await Tick(4))?) + g(1))
    }
    println(Make([], 4)((await Tick(7))?))
    return ok(null)
}
"#;
    compare_native(source, "0\n4\n18\n1\n4\n20\n2\n4\n22\n7\n11\n");
}

#[test]
fn factory_clone_shares_private_cells_but_not_other_factory_or_caller_locals() {
    compare_native(
        r#"
fn counter(base:int):fn(int):int {
    n = base*2
    return (amount:int)=>{ n=n+amount return n }
}
async fn Tick(n:int):int!{return ok(n)}
async fn main():null!{
    n=200
    f=counter(3)
    g=f.clone()
    h=counter(10)
    println(f(1))
    println(g((await Tick(3))?))
    println(f(2))
    println(h(2))
    println(n)
    return ok(null)
}
"#,
        "7\n10\n12\n22\n200\n",
    );
}

#[test]
fn factory_cannot_resolve_absent_capture_in_caller() {
    let source = r#"
fn bad():fn(int):int {return (n:int)=>n+caller}
async fn main():null!{caller=42 f=bad() println(f(4)) return ok(null)}
"#;
    let ast = Parser::new(Lexer::new(source).lex().unwrap())
        .parse_program()
        .unwrap();
    assert!(Checker::new().check(&ast).is_err());
    // Lowering also fails closed when called directly on unchecked syntax.
    let error = task_lower::lower_program(&ast).unwrap_err();
    assert!(error.to_string().contains("capture of caller"), "{error}");
}

fn compare_native(source: &str, expected: &str) {
    let dir = TempDir::new("factory-loop");
    let path = dir.path().join("factory.ku");
    fs::write(&path, source).unwrap();
    let exe = dir.path().join(if cfg!(windows) {
        "program.exe"
    } else {
        "program"
    });
    let ku = env!("CARGO_BIN_EXE_ku");
    let interpreted = run_bounded(
        Command::new(ku)
            .arg("run")
            .arg(&path)
            .current_dir(dir.path()),
        RUN_TIMEOUT,
        RUN_LIMITS,
    )
    .unwrap();
    assert!(
        interpreted.status.success(),
        "{}",
        String::from_utf8_lossy(&interpreted.stderr)
    );
    let built = run_bounded(
        Command::new(ku)
            .arg("build")
            .arg(&path)
            .arg("-o")
            .arg(&exe)
            .current_dir(dir.path()),
        RUN_TIMEOUT,
        RUN_LIMITS,
    )
    .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let native = run_bounded(
        Command::new(&exe).current_dir(dir.path()),
        RUN_TIMEOUT,
        RUN_LIMITS,
    )
    .unwrap();
    assert!(
        native.status.success(),
        "{}",
        String::from_utf8_lossy(&native.stderr)
    );
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace('\r', "");
    assert_eq!(text(&native.stdout), text(&interpreted.stdout));
    assert_eq!(text(&native.stdout), expected);
    assert_eq!(native.stderr, interpreted.stderr);
}
