//! The original 33 DEV-02 differentials. No rewriting or source-dependent skips.
//! Set KU_DEV02_INSTALLED to an absolute release-bundle CLI for Runner as well.
#[path = "support/bounded_process.rs"]
#[allow(dead_code)]
mod bounded_process;
use bounded_process::{run_bounded, OutputLimits};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Workspace(PathBuf);
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn execute(c: &mut Command, name: &str) -> Vec<u8> {
    let result = run_bounded(
        c,
        Duration::from_secs(100),
        OutputLimits::new(1 << 20, 2 << 20),
    )
    .unwrap();
    assert!(
        result.status.success(),
        "{name} {c:?}: {} {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        result.stderr.is_empty(),
        "{name} {c:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}
fn case(root: &Path, cli: &Path, runner: bool, name: &str, expected: &str, source: &str) {
    let dir = root.join(name);
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("main.ku"), source).unwrap();
    let cmd = |args: &[&str]| {
        let mut c = Command::new(cli);
        c.current_dir(&dir).args(args);
        c
    };
    let text = String::from_utf8(execute(&mut cmd(&["run", "main.ku"]), name))
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(
        text,
        format!("{}\n", expected.replace("\\n", "\n")),
        "{name} run"
    );
    for backend in ["native", "runner"]
        .into_iter()
        .take(1 + usize::from(runner))
    {
        let target = format!("{backend}{}", std::env::consts::EXE_SUFFIX);
        let mut build = cmd(&["build", "--release", "--offline"]);
        if backend == "runner" {
            build.args(["--backend", "runner"]);
        }
        let log = execute(build.args(["main.ku", "-o", &target]), name);
        if backend == "native" {
            assert!(
                String::from_utf8_lossy(&log).contains("native c ok:"),
                "{name} did not select C"
            );
        }
        fs::rename(dir.join("main.ku"), dir.join("detached.txt")).unwrap();
        let out = execute(Command::new(dir.join(&target)).current_dir(&dir), name);
        fs::rename(dir.join("detached.txt"), dir.join("main.ku")).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap().replace("\r\n", "\n"),
            text,
            "{name} {backend}"
        );
    }
    eprintln!("PASS {name}");
}
fn matrix(rows: &str, count: usize) {
    let installed = std::env::var_os("KU_DEV02_INSTALLED").map(PathBuf::from);
    let cli = installed
        .as_deref()
        .unwrap_or(Path::new(env!("CARGO_BIN_EXE_ku")));
    assert!(cli.is_absolute());
    let root = Workspace(std::env::temp_dir().join(format!(
            "ku-boundaries-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    fs::create_dir(&root.0).unwrap();
    assert_eq!(rows.lines().count(), count);
    let mut failures = vec![];
    for row in rows.lines() {
        let mut parts = row.splitn(3, '\t');
        let (name, expected, source) = (
            parts.next().unwrap(),
            parts.next().unwrap(),
            parts.next().unwrap(),
        );
        if std::panic::catch_unwind(|| {
            case(&root.0, cli, installed.is_some(), name, expected, source)
        })
        .is_err()
        {
            failures.push(name)
        }
    }
    assert!(failures.is_empty(), "failed {failures:?}");
}
#[test]
fn original_boundaries() {
    matrix(include_str!("fixtures/dev02/boundaries.tsv"), 33)
}

#[test]
fn composition_boundaries() {
    matrix(include_str!("fixtures/dev02/combinations.tsv"), 120)
}

#[test]
fn task_transfer_boundaries() {
    let installed = std::env::var_os("KU_DEV02_INSTALLED").map(PathBuf::from);
    let cli = installed
        .as_deref()
        .unwrap_or(Path::new(env!("CARGO_BIN_EXE_ku")));
    let dir = Workspace(std::env::temp_dir().join(format!(
        "ku-task-transfers-{}-{}", std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos())));
    fs::create_dir(&dir.0).unwrap();
    for (name, expected, source) in [
        (
            "escaping",
            "19",
            include_str!("fixtures/dev03/escaping_boundary.ku"),
        ),
        (
            "float",
            "3",
            include_str!("fixtures/dev03/float_boundary.ku"),
        ),
        ("rows", "2", include_str!("fixtures/dev03/rows_boundary.ku")),
    ] {
        case(&dir.0, cli, installed.is_some(), name, expected, source);
    }
}

#[test]
fn widened_float_negation_preserves_runtime_tag_and_zero_sign() {
    matrix(
        concat!(
            "tagged_negation\t-3\\n-3.5\\n-0\\n0\t",
            "fn neg(x:int|float):float{y:float=x*1 return -y} ",
            "fn main(){println(neg(7)/2) println(neg(7.0)/2) println(neg(0.0)) println(neg(-0.0))}"
        ),
        1,
    );
}

#[test]
fn synchronous_float_output_and_checked_division() {
    matrix(
        concat!(
            "canonical_float\t0.1\\n0.3333333333333333\\n0.000001\\n-0\t",
            "fn main(){println(0.1) println(1.0/3.0) println(0.000001) println(-0.0)}\n",
            "nullable_float\t0.000000001\\n3\t",
            "fn ku_task_print_float(n:int):int{return n+1} ",
            "fn main(){v:float|null=0.000000001 println(v) println(ku_task_print_float(2))}\n",
            "mixed_float\t0.5\\n1.5\\n-0.5\t",
            "fn quotient(x:float,n:int):float{return x/n} ",
            "fn take(divisor:float):float{return 3/divisor} ",
            "fn main(){println(quotient(1.0,2)) println(take(2.0)) println(quotient(1.0,-2))}"
        ),
        3,
    );
}

#[test]
fn float_helpers_do_not_shadow_legal_identifiers() {
    matrix(
        concat!(
            "float_names\t0.1\\n2\\n3\\n4\\n5\t",
            "fn ku_dtoa_big_u64(x:int):int{return x+1} ",
            "fn ku_c_name_ku_dtoa_big_u64(x:int):int{return x+2} ",
            "fn KuDtoaBig(x:int):int{return x+3} ",
            "fn KU_DTOA_TEXT_CAP(x:int):int{return x+4} ",
            "fn main(){println(0.1) println(ku_dtoa_big_u64(1)) ",
            "println(ku_c_name_ku_dtoa_big_u64(1)) println(KuDtoaBig(1)) println(KU_DTOA_TEXT_CAP(1))}"
        ),
        1,
    );
}

#[test]
fn checked_sum_arithmetic_preserves_fatal_exit() {
    fatal_arithmetic(
        "int|float",
        "int|float",
        &[
            ("a + 1", "9223372036854775807", "integer overflow"),
            ("3 / a", "0", "division by zero"),
            ("3.5 / a", "0.0", "division by zero"),
            ("a * 4", "4611686018427387904", "integer overflow"),
            ("-(a + 0)", "-9223372036854775807-1", "integer overflow"),
        ],
    );
}

#[test]
fn scalar_float_zero_exits_before_the_next_statement() {
    fatal_arithmetic(
        "float",
        "float",
        &[
            ("1.0 / a", "-0.0", "division by zero"),
            ("1 / a", "0.0", "division by zero"),
            ("a / -0.0", "1.0", "division by zero"),
        ],
    );
    fatal_arithmetic("int", "float", &[("1.0 / a", "0", "division by zero")]);
}

fn fatal_arithmetic(argument_type: &str, result_type: &str, cases: &[(&str, &str, &str)]) {
    let installed = std::env::var_os("KU_DEV02_INSTALLED").map(PathBuf::from);
    let cli = installed
        .as_deref()
        .unwrap_or(Path::new(env!("CARGO_BIN_EXE_ku")));
    let root = Workspace(std::env::temp_dir().join(format!(
            "ku-union-errors-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )));
    fs::create_dir(&root.0).unwrap();
    for (index, &(expression, argument, message)) in cases.iter().enumerate() {
        let dir = root.0.join(index.to_string());
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("main.ku"),format!("fn value(a:{argument_type}):{result_type} {{return {expression}}} fn main(){{println(value({argument})) println(849)}}")).unwrap();
        for backend in ["run", "native", "runner"]
            .into_iter()
            .take(2 + usize::from(installed.is_some()))
        {
            let mut cmd = if backend == "run" {
                let mut cmd = Command::new(cli);
                cmd.args(["run", "main.ku"]);
                cmd
            } else {
                let name = format!("{backend}{}", std::env::consts::EXE_SUFFIX);
                let mut cmd = Command::new(cli);
                cmd.current_dir(&dir)
                    .args(["build", "--offline", "--release"]);
                if backend == "runner" {
                    cmd.args(["--backend", "runner"]);
                }
                execute(cmd.args(["main.ku", "-o", &name]), backend);
                Command::new(dir.join(&name))
            };
            let result = run_bounded(
                cmd.current_dir(&dir),
                Duration::from_secs(15),
                OutputLimits::new(1 << 16, 1 << 16),
            )
            .unwrap();
            let err = String::from_utf8_lossy(&result.stderr);
            assert_eq!(
                result.status.code(),
                Some(1),
                "{backend} {expression}: {err}"
            );
            assert!(
                err.contains(message) && result.stdout.is_empty(),
                "{backend} {expression}: {err} {:?}",
                result.stdout
            );
        }
    }
}

#[test]
fn procedure_value_keeps_effect_and_forward_inference() {
    matrix(
        concat!(
            "procedure_result\tnull\\n1.5\\nnull\t",
            "fn report(x:float){if(x<0.0){return} println(x)} ",
            "fn main(){println(report(-1.5)) println(report(1.5))}\n",
            "procedure_value\t1\\nnull\\n2\\ntrue\\n3\\nnull\\n4\\nnull\\n5\\nnull\t",
            "fn emit(i:int){println(i)} fn take(x:null){println(x)} ",
            "fn main(){v=emit(1) println(v) println(emit(2)==null) take(emit(3)) ",
            "x:int|null=emit(4) println(x) print(emit(5)) println(\"\")}\n",
            "procedure_borrow\tab\\nnull\\nok\\nnull\t",
            "fn show(&x:str){println(x)} fn word():str{return \"ok\"} ",
            "fn main(){println(show(\"a\"+\"b\")) println(show(word()))}\n",
            "procedure_forward\t513\\n513\\n514\\nend\\nnull\t",
            "fn outer(){return mid()} fn mid(){return value()} fn read(){v=value() return v} ",
            "fn plus(){return 1+value()} fn stop(){return inner()} ",
            "fn value(){return 513} fn inner(){println(\"end\")} ",
            "fn main(){println(outer()) println(read()) println(plus()) println(stop())}"
        ),
        4,
    );
}

#[test]
fn forward_signatures_preserve_payloads_and_cleanup() {
    matrix(
        concat!(
            "forward_payloads\t513\\n513\\n513\\n513\t",
            "fn list(){return [answer()]} fn payload(){return ok(answer())} ",
            "fn later(){return ()=>answer()} fn alias(){call=answer return call()} ",
            "fn answer(){return 513} fn main():null!{xs=list() println(xs[0]) ",
            "println(payload()?) f=later() println(f()) println(alias()) return ok(null)}\n",
            "recursive_text\tabc\\n2\\n42\t",
            "fn a(n:int){if(n==0) return \"abc\" return b(n-1)} ",
            "fn b(n:int){return a(n-1)} fn last(){try{return 42}finally{println(2)}} ",
            "fn main(){println(a(2)) println(last())}"
        ),
        2,
    );
}

#[test]
fn forward_cycles_refresh_return_abi() {
    matrix(
        concat!(
            "cycle_array\t513\tfn a(n:int){if(n==0) return [513] return b(n-1)} ",
            "fn b(n:int){return a(n-1)} fn main(){xs=a(2) println(xs[0])}\n",
            "cycle_seed\t513\\n513\tfn a(n:int){if(n==0) return seed() return b(n-1)} ",
            "fn b(n:int){return a(n-1)} fn seed(){return 513} fn main(){println(a(2)) println(b(1))}\n",
            "cycle_struct\t513\tstruct X{n:int} fn a(n:int){if(n==0) return X{n:513} return b(n-1)} ",
            "fn b(n:int){return a(n-1)} fn main(){println(a(2).n)}\n",
            "cycle_result\t513\tfn a(n:int){if(n==0) return ok(513) return b(n-1)} ",
            "fn b(n:int){return a(n-1)} fn main():null!{println(a(2)?) return ok(null)}\n",
            "cycle_closure\t513\tfn a(n:int){if(n==0) return ():int=>513 return b(n-1)} ",
            "fn b(n:int){return a(n-1)} fn main(){f=a(2) println(f())}"
        ),
        5,
    );
}

#[test]
fn forward_procedures_as_functions_keep_abi() {
    matrix(
        concat!(
            "procedure_alias\t6\\nnull\tfn say(v:int){println(v)} fn main(){f=say println(f(6))}\n",
            "procedure_closure\t1\\nnull\tfn say(v:int){println(v)} fn main(){f=()=>say(1) println(f())}\n",
            "bare_null\tnull\tfn x():null{return} fn main(){println(x())}"
        ),
        3,
    );
}
