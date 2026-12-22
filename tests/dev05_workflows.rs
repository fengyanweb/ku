//! Public CLI tests for developer-facing behavior. The installed SDK can
//! additionally be tested by supplying its absolute CLI in KU_DEV05_INSTALLED.
#[allow(dead_code)]
#[path = "support/bounded_process.rs"]
mod bounded_process;
use bounded_process::{run_bounded, OutputLimits};
use std::{fs, path::PathBuf, process::Command, time::Duration};

struct Case(PathBuf);
impl Case {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("ku 中文 05-{name}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn file(&self, path: &str, content: &str) {
        fs::write(self.0.join(path), content).unwrap();
    }
    fn execute(&self, args: &[&str], success: bool) -> String {
        let ku = std::env::var_os("KU_DEV05_INSTALLED")
            .map(PathBuf::from)
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_ku").into());
        let (exe, args) = if args[0] == "exec" {
            (self.0.join(args[1]), &args[2..])
        } else {
            (ku, args)
        };
        let output = run_bounded(
            Command::new(exe).args(args).current_dir(&self.0),
            Duration::from_secs(90),
            OutputLimits::new(1 << 20, 1 << 20),
        )
        .unwrap();
        let out = String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n");
        let err = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.success(), success, "{args:?} {out} {err}");
        if success {
            assert!(err.is_empty(), "{args:?} {err}");
            out
        } else {
            out + &err
        }
    }
    fn compare(&self, expected: &str) {
        assert_eq!(self.execute(&["run", "main.ku"], true), expected);
        for backend in ["native", "runner"] {
            if backend == "runner" && std::env::var_os("KU_DEV05_INSTALLED").is_none() {
                continue;
            }
            let target = format!("{backend}{}", std::env::consts::EXE_SUFFIX);
            let mut cmd = vec!["build", "--release", "--offline", "main.ku", "-o", &target];
            if backend == "runner" {
                cmd.extend(["--backend", "runner"]);
            }
            let report = self.execute(&cmd, true);
            if backend == "native" {
                let path = report
                    .lines()
                    .find_map(|s| s.strip_prefix("native c ok: "))
                    .unwrap();
                fs::copy(path, self.0.join("observed.c")).unwrap();
            }
            assert_eq!(self.execute(&["exec", &target], true), expected);
        }
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn borrowed_unicode_and_decimal_boundaries() {
    let c = Case::new("text");
    c.file(
        "main.ku",
        r#"
fn parts(&s: str): [str] { return s.split("::") }
fn glue(&xs: [str]): str { return xs.join("/") }
fn main(): null! {
    s = "中🙂::é::::"
    println(glue(parts(s)))
    println(s.index_of("e"))
    println(s.index_of("?"))
    println("中🙂".split("").join("|"))
    println("".split("").len())
    println("".lines().len())
    println("a\r\nb\n\nc\n".lines().join("|"))
    println("a\r".lines()[0].byte_len())
    println("-9223372036854775808".parse_int()?)
    println("+9223372036854775807".parse_int()?)
    bad = ["", "+", "1 ", "0.0", "9223372036854775808", "-9223372036854775809", "２"]
    seen = 0
    for i in bad.len() {
        try { v = bad[i].parse_int()? } catch (e) { seen += 1 }
    }
    println(seen)
    println(s)
    return ok(null)
}"#,
    );
    c.compare("中🙂/é//\n4\n-1\n|中|🙂|\n2\n0\na|b||c\n2\n-9223372036854775808\n9223372036854775807\n7\n中🙂::é::::\n");
    c.file(
        "wrong.ku",
        r#"fn main() { nums = [1,2] println(nums.join(" ")) }"#,
    );
    assert!(c.execute(&["check", "wrong.ku"], false).contains("str"));
}

#[test]
fn finite_text_and_math() {
    let c = Case::new("math");
    c.file(
        "main.ku",
        r#"
import {math} from "std"
fn value(&s: str): float! { return s.parse_float() }
fn main(): null! {
    println(math.hypot(3.0, 4.0))
    println(math.round(-2.5))
    println(math.is_nan(math.sqrt(-1.0)))
    println(math.is_finite(math.ln(0.0)))
    println(math.pow(2.0, 3.0))
    println(math.round(math.sin(math.pi() / 2.0)))
    println(math.sqrt(value("1.44e2")?))
    println(value(".5")? == 0.5)
    bad = ["", " 1", "1 ", "1.2.3", "NaN", "1e999", "0x123", "1e-", "inf"]
    seen = 0
    for i in bad.len() {
        try { v = bad[i].parse_float()? } catch (e) { seen += 1 }
    }
    println(seen)
    return ok(null)
}"#,
    );
    c.compare("5\n-3\ntrue\nfalse\n8\n1\n12\ntrue\n9\n");
}

#[test]
fn file_metadata_through_borrowed_field() {
    let c = Case::new("fs");
    c.file("a 中.txt", "a中🙂");
    c.file("empty", "");
    c.file(
        "main.ku",
        r#"
import {fs} from "std"
struct Record { path: str }
fn inspect(&record: Record): int! {
    if (!fs.is_file(record.path) || !fs.exists(record.path)) fail "missing"
    if (fs.modified_unix(record.path)? < 1) fail "time"
    return fs.size(record.path)
}
fn main(): null! {
    f = Record { path: "a 中.txt" }
    println(inspect(f)?)
    println(f.path)
    println(fs.size("empty")?)
    try { n = fs.size(".")? } catch (e) { println("dir") }
    try { n = fs.size("missing")? } catch (e) { println("missing") }
    return ok(null)
}"#,
    );
    c.compare("8\na 中.txt\n0\ndir\nmissing\n");
}
#[test]
fn imported_field_points_only_at_spelling() {
    let c = Case::new("field");
    c.file(
        "model.ku",
        r#"struct Report { due_date: str }
fn Make(): Report { return Report { due_date: "today" } }"#,
    );
    c.file(
        "main.ku",
        r#"import { Make } from "./model.ku"
fn main() {
    r = Make()
    println("中🙂" + r.due_data)
}"#,
    );
    let json = c.execute(&["check", "--json", "main.ku"], false);
    let d: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(d["code"], "E0303");
    assert_eq!(d["line"], 4);
    assert_eq!(d["column"], "    println(\"中🙂\" + r.".chars().count() + 1);
    assert_eq!(
        d["endColumn"].as_u64().unwrap() - d["column"].as_u64().unwrap(),
        8
    );
    assert!(json.contains("due_date") && !json.contains("__ku_import"));
}
#[test]
fn nested_self_append_still_observes_the_original_receiver() {
    let c = Case::new("rows");
    c.file(
        "main.ku",
        r#"
struct Row { fields: [str] }
fn main() {
    rows: [Row] = []
    for i in 150 {
        fields = [str(i), "a"]
        rows = rows.push(Row { fields: fields })
    }
    rows = rows.push(Row { fields: rows[0].fields.clone() })
    println(rows.len())
    println(rows[149].fields[0])
    println(rows[150].fields[0])
}"#,
    );
    c.compare("151\n149\n0\n");
    let generated = fs::read_to_string(c.0.join("observed.c")).unwrap();
    assert_eq!(
        generated
            .lines()
            .filter(|l| l.contains("= ku_array_push_reuse_struct_") && l.contains("(&rows,"))
            .count(),
        1
    );
}

#[test]
fn copy_scalars_and_reentrant_index_expressions() {
    let c = Case::new("copy");
    c.file(
        "main.ku",
        r#"
fn Copy<T>(&x:T):T { return x.clone() }
fn Change(v:[int]):int {
    idx=() => { v[1]+=1 return 0 }
    v[idx()]=7
    v[idx()]+=3
    return v[1]*100+v[0]
}
fn main() {
    println(Copy(42))
    println(Copy(1.25))
    println(Copy(true))
    println(Change([1,2]))
}"#,
    );
    c.compare("42\n1.25\ntrue\n410\n");
}

#[test]
fn cli_inputs_require_synchronous_setup() {
    let c = Case::new("cli-context");
    for (name, call) in [
        ("cli.args", "cli.args()?"),
        ("cli.env", r#"cli.env("KU_MODE")?"#),
    ] {
        c.file(
            "main.ku",
            &format!(
                "import {{cli}} from \"std\"\nasync fn main(): null! {{ println({call}) return ok(null) }}\n"
            ),
        );
        let message = c.execute(&["check", "main.ku"], false);
        assert!(message.contains(name), "{message}");
        assert!(
            message.contains("requires synchronous CLI setup"),
            "{message}"
        );
    }
    c.file(
        "main.ku",
        r#"import {cli} from "std"
fn main(): null! { items=cli.args()? println(items.len()) return ok(null) }
"#,
    );
    assert_eq!(
        c.execute(&["run", "main.ku", "--", "字幕 中文"], true),
        "1\n"
    );
}
