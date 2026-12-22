//! Ordinary object reads must not silently produce a discarded Result.
#[path = "support/bounded_process.rs"]
#[allow(dead_code)]
mod bounded_process;

use bounded_process::{run_bounded, BoundedOutput, OutputLimits};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove only this fixture");
    }
}

impl Fixture {
    fn new(source: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("ku-object-read-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let fixture = Self(root);
        fs::write(fixture.0.join("main.ku"), source).unwrap();
        fixture
    }

    fn call(&self, path: &Path, args: &[&str]) -> BoundedOutput {
        run_bounded(
            Command::new(path).current_dir(&self.0).args(args),
            Duration::from_secs(60),
            OutputLimits::new(1 << 20, 2 << 20),
        )
        .expect("bounded child execution")
    }

    fn ku(&self, args: &[&str]) -> BoundedOutput {
        self.call(Path::new(env!("CARGO_BIN_EXE_ku")), args)
    }

    fn native(&self) -> BoundedOutput {
        let exe = format!("program{}", std::env::consts::EXE_SUFFIX);
        let built = self.ku(&["build", "--release", "main.ku", "-o", &exe]);
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        assert!(String::from_utf8_lossy(&built.stdout).contains("native c ok:"));
        fs::remove_file(self.0.join("main.ku")).unwrap();
        self.call(&self.0.join(&exe), &[])
    }
}

#[test]
fn owned_rest_constant_tables_and_plain_reads_match_the_interpreter() {
    let fixture = Fixture::new(
        r#"
import "std.http"
fn main(): null! {
    { code: api, status } = http
    println(api.SUCCESS)
    println(status.ok)
    original = { name:"Ku", city:"杭州", left:23 }
    { name, missing="fallback", ...rest } = original.clone()
    println(name)
    println(missing)
    println(rest.city)
    println(rest.left + 1)
    { item: _, ...direct } = { item:1, value:42 }
    println(direct.value)
    data = { score:9, label:"独" + "立" }
    { score, ...text } = data
    println(score)
    println(text.label)
    println(text.label)
    key = "na" + "me"
    old = original[key]
    original[key] = "changed"
    println(old)
    if (original[key] == "changed") println("OK")
    try { m=original["missing"]? println(m) } catch (err) { println(err.code) }
    return ok(null)
}
"#,
    );
    for output in [fixture.ku(&["run", "main.ku"]), fixture.native()] {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().replace('\r', ""),
            "200\n200\nKu\nfallback\n杭州\n24\n42\n9\n独立\n独立\nKu\nOK\nmissing_key\n"
        );
    }
}

#[test]
fn checked_values_in_object_fields_remain_owned_dynamic_reads() {
    let fixture = Fixture::new(
        r#"
fn main():null! {
    source={seed:0}
    source["added"]=7
    obj={n:source["added"]?}
    println(obj.n.as_int()?)
    obj["n"]="中文"
    println(obj.n.as_str()?)
    try { number=obj.n.as_int()? println(number) } catch (err) { println(err.code) }
    obj["n"]={child:9}
    value=obj.n.take("child")?
    println(value.as_int()?)
    again=obj.n.take("child")?
    println(again.as_int()?)
    return ok(null)
}
"#,
    );
    for output in [fixture.ku(&["run", "main.ku"]), fixture.native()] {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().replace('\r', ""),
            "7\n中文\ntype_mismatch\n9\n9\n"
        );
    }
}

#[test]
fn plain_missing_key_is_fatal_even_when_the_value_is_unused() {
    let fixture =
        Fixture::new(r#"fn main() { obj={name:"Ku"} x=obj["missing"] println("not reached") }"#);
    for output in [fixture.ku(&["run", "main.ku"]), fixture.native()] {
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("object has no key"));
    }
}

#[test]
fn object_pattern_does_not_resurrect_consumed_fields_or_http_functions() {
    for source in [
        r#"fn main() { o={a:1,b:2} {a,...rest}=o println(o.b) }"#,
        r#"fn main() { o={a:1,b:2} {a,...rest}=o println(rest.a) }"#,
        "import \"std.http\"\nfn main() { {server} = http }",
    ] {
        let fixture = Fixture::new(source);
        let checked = fixture.ku(&["check", "--json", "main.ku"]);
        assert!(!checked.status.success(), "{source}");
        let diagnostic = [checked.stdout, checked.stderr].concat();
        assert!(String::from_utf8_lossy(&diagnostic).contains("main.ku"));
    }
}
