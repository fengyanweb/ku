//! Additional cases covering mutable object paths, independent of the 33-case corpus.
#[path = "support/bounded_process.rs"]
#[allow(dead_code)]
mod bounded_process;
use bounded_process::{run_bounded, BoundedOutput, OutputLimits};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Case(PathBuf);
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(source: &str, stdout: &str, failure: Option<&str>) {
    let fails = failure.is_some();
    static SERIAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "ku-object-{}-{}-{}",
        std::process::id(),
        SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&path).unwrap();
    let dir = Case(path);
    fs::write(dir.0.join("main.ku"), source).unwrap();
    let exec = |cmd: &mut Command| -> BoundedOutput {
        run_bounded(
            cmd.current_dir(&dir.0),
            Duration::from_secs(100),
            OutputLimits::new(1 << 20, 2 << 20),
        )
        .unwrap()
    };
    let installed = std::env::var_os("KU_DEV02_INSTALLED");
    let cli = installed
        .clone()
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_ku").into());
    let ku = || Command::new(&cli);
    let reference = exec(ku().args(["run", "main.ku"]));
    let target = format!("run{}", std::env::consts::EXE_SUFFIX);
    let build = exec(ku().args([
        "build",
        "--release",
        "--offline",
        "--emit-ir",
        "main.ku",
        "-o",
        &target,
    ]));
    assert!(
        build.status.success(),
        "{}",
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(String::from_utf8_lossy(&build.stdout).contains("native c ok:"));
    let runner = format!("runner{}", std::env::consts::EXE_SUFFIX);
    if installed.is_some() {
        let build = exec(ku().args([
            "build",
            "--release",
            "--offline",
            "--backend",
            "runner",
            "main.ku",
            "-o",
            &runner,
        ]));
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
    }
    fs::remove_file(dir.0.join("main.ku")).unwrap();
    if installed.is_some() {
        let out = exec(&mut Command::new(dir.0.join(runner)));
        assert_eq!(out.status.code(), reference.status.code());
        assert_eq!(out.stdout, reference.stdout);
        assert_eq!(out.stderr.is_empty(), !fails);
        if fails {
            assert!(String::from_utf8_lossy(&out.stderr).contains("type error"));
        }
    }
    let native = exec(&mut Command::new(dir.0.join(target)));
    for out in [&reference, &native] {
        assert_eq!(out.status.code(), Some(i32::from(fails)), "{out:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
            stdout,
            "{out:?}"
        );
        assert_eq!(out.stderr.is_empty(), !fails, "{out:?}");
    }
    if let Some(message) = failure {
        assert!(String::from_utf8_lossy(&reference.stderr).contains("type error"));
        assert!(String::from_utf8_lossy(&native.stderr).contains(message));
    }
}

#[test]
fn live_nested_paths_update_in_place_and_preserve_snapshots() {
    run(
        r#"
        fn key():str { println(11) return "n" }
        fn rhs():int { println(12) return 22 }
        fn main() {
            o = {p:{n:7}}
            read = fn():int {return o.p.n + 1}
            saved = o.p.clone()
            o.p[key()] = rhs()
            o.p.n += 5
            println(saved.n)
            println(read())
            child = "p"
            println(o[child].n)
            o = {p:{n:33}}
            println(read())
            o["p"] = {n:"new"}
            actual = o.p.n
            println(actual)
        }
    "#,
        "12\n11\n7\n28\n27\n34\nnew\n",
        None,
    );
}

#[test]
fn typed_projection_consumers_and_debug_ir_agree() {
    run(
        r#"
        fn main() {
            o = {p:{a:[1,2], s:"a"}}
            o.p.a = [8,7,6]
            o.p.s = "汉" + "字"
            s = o.p.s
            println(s.len())
            println(o.p.a.len())
            println(o.p.get_or("s", "empty"))
            v:int|str = "w" + "s"
            object = {name:v}
            println(object.name)
        }
    "#,
        "2\n3\n汉字\nws\n",
        None,
    );
}

#[test]
fn invalid_receiver_checks_the_index_once_and_stops_the_program() {
    run(
        r#"
        fn key():str { println(99) return "n" }
        fn main() {
            o = {p:{n:7}}
            o["p"] = 3
            o.p[key()] = 49
            println(1)
        }
    "#,
        "99\n",
        Some("invalid field receiver"),
    );
}

#[test]
fn declared_return_tags_follow_closures_and_survive_nested_scopes() {
    run(
        r#"
        fn main() {
            o = {p: {n:7, s:"ok"}}
            f = fn():int {
                text = ():str => o.p.s
                println(text())
                if (true) { return o.p.n }
                return 0
            }
            println(f())
            o["p"] = {n:"changed", s:"still ok"}
            println(f())
            println(42)
        }
    "#,
        "ok\n7\nstill ok\n",
        Some("object field does not match its checked type"),
    );
}

#[test]
fn implicit_arrow_return_rejects_a_retagged_index() {
    run(
        r#"
        fn main() {
            o = {n:7}
            f = ():int => o["n"]
            println(f())
            o["n"] = "wrong"
            println(f())
        }
    "#,
        "7\n",
        Some("object field does not match its checked type"),
    );
}

#[test]
fn generic_structural_objects_preserve_nested_projection_types() {
    run(
        r#"
        fn id<T>(x:T):T { return x }
        fn relay<T>(x:T):T { y:T = id(x) return y }
        fn main() {
            println(id({n:7}).n)
            o={p:{n:7}}
            r=id(o)
            println(r.p.n)
            s=relay({p:{n:"a"+"bc"}})
            println(s.p.n.len())
        }
    "#,
        "7\n7\n3\n",
        None,
    );
}

#[test]
fn generic_object_moves_keep_live_tags_and_explicit_clone_is_independent() {
    run(
        r#"
        fn id<T>(x:T):T { return x }
        fn copy<T>(&x:T):T { return x.clone() }
        fn main():null! {
            a={p:{n:7}}
            saved=copy(a)
            a["p"]={n:"changed"}
            b=id(a)
            println(b.p.n)
            println(saved.p.n+1)
            tagged=id(b["p"]?)
            println(tagged["n"]?.as_str()?)
            rows=id([{p:{n:7}},{p:{n:9}}])
            println(rows[1].p.n)
            return ok(null)
        }
    "#,
        "changed\n8\nchanged\n9\n",
        None,
    );
}
