//! Display conversions use the same output as the interpreter. Programs
//! without conversions must not acquire new runtime sections.
#[path = "support/native_pg_harness.rs"]
#[allow(dead_code)]
mod harness;
use harness::{compile_harness, emit_c, run_bounded, TempDir, RUN_LIMITS, RUN_TIMEOUT};
use std::process::Command;

fn check(label: &str, source: &str, expected: &str) -> String {
    let root = TempDir::new(label);
    let dir = root.path();
    let generated = emit_c(dir, source);
    let verify = |cmd: &mut Command| {
        let output = run_bounded(cmd.current_dir(dir), RUN_TIMEOUT, RUN_LIMITS).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            expected
        );
    };
    verify(Command::new(env!("CARGO_BIN_EXE_ku")).args(["run", "main.ku"]));
    if let Some(exe) = compile_harness(dir, &dir.join("main.c"), label) {
        verify(&mut Command::new(exe));
    }
    generated
}

#[test]
fn float_and_unit_enums_only_emit_what_the_program_displays() {
    let t = check(
        "display-types",
        include_str!("../examples/types.ku"),
        "Ku 0 9.9 true null\n",
    );
    assert_eq!(t.matches("static bool ku_dtoa_format_finite(").count(), 1);
    assert!(!t.contains("ku_json_buffer_append"));
    let e = check(
        "display-tag",
        r#"
enum Token { Id Number }
fn get(): Token { print("once:") return Token.Number }
fn main() {
    x = Token.Id
    println(x)
    print(get())
    println(`/{x}`)
}
"#,
        "Token.Id\nonce:Token.Number/Token.Id\n",
    );
    assert!(!e.contains("ku_dtoa_format_finite"));
    let plain = check(
        "display-unused",
        "enum Carry { One Two(text:str) } fn main(){ x=Carry.One println(1) }",
        "1\n",
    );
    assert!(!plain.contains("__ku_display_"));
}

#[test]
fn dynamic_display_keeps_the_borrow_and_uses_runner_spacing_and_key_order() {
    let c = check(
        "display-dynamic",
        r#"
fn twice(v:int): int { return v*2 }
fn main(): null! {
    data = { f:twice }
    println(str(data.get_or("absent", null)))
    println(str(data.get_or("f", null)))
    doc = json.parse("{\"z\":[null,true,false,9.9,{\"字\":\"值\"}],\"b\":[],\"a\":{}}")?
    before = str(doc)
    println(str(doc))
    println(before)
    println(str(-0.0))
    println(str(0.1 + 0.2))
    return ok(null)
}
"#,
        concat!(
            "null\n<function>\n",
            "{ a: {  }, b: [], z: [null, true, false, 9.9, { 字: 值 }] }\n",
            "{ a: {  }, b: [], z: [null, true, false, 9.9, { 字: 值 }] }\n",
            "-0\n0.30000000000000004\n"
        ),
    );
    assert_eq!(c.matches("static bool ku_dtoa_format_finite(").count(), 1);
}

#[test]
fn dynamic_display_unwinds_denied_allocations_without_moving_the_argument() {
    let root = TempDir::new("display-allocation");
    let dir = root.path();
    let c = emit_c(
        dir,
        r#"fn main() { table = { key:1 } println(str(table.get_or("key", null))) }"#,
    );
    // Exercise the existing synchronous reservation hook, including grow
    // failure. This is a test-only C harness, not a production Task rewrite.
    let marker = "typedef enum { KU_NULL=";
    let (header, body) = c.split_once(marker).expect("object ABI");
    let alloc = include_str!("../src/backend/c_task_sync_alloc.c");
    let probe = r#"
#undef main
#include <assert.h>
static unsigned denied, attempts;
static uint32_t check_reserve(const void* context, size_t size) {
  (void)context;
  assert(size > 0);
  return (++attempts == denied) ? 9u : 0u;
}
int main(void) {
  const char *source="{\"world\":[1,2,3,4.4,true,{\"z\":null}],\"a\":{\"nested\":\"the length here makes realloc necessary\"}}";
  KuResult_kuvalue result = ku_json_parse(ku_string_static((const uint8_t*)source, strlen(source)));
  assert(result.ok);
  __ku_task_sync_allocation.reserve = check_reserve;
  KuString expected = __ku_display_value(result.value);
  assert(expected.ptr && expected.len > 64 && !__ku_task_sync_allocation.status);
  unsigned count = attempts;
  assert(count > 1);
  for (denied = 1; denied <= count; denied++) {
    attempts = 0;
    KuString got = __ku_display_value(result.value);
    assert(!got.ptr && !got.len && __ku_task_sync_allocation.status == 9 && attempts == denied);
    ku_string_drop(&got);
    __ku_task_sync_allocation.status = 0;
    got = __ku_display_value(result.value);
    assert(got.ptr && got.len == expected.len && !memcmp(got.ptr, expected.ptr, got.len));
    ku_string_drop(&got);
  }
  ku_string_drop(&expected);
  ku_result_drop_kuvalue(&result);
  return 0;
}
"#;
    let path = dir.join("allocation.c");
    std::fs::write(
        &path,
        format!("{header}\n{alloc}\n#define main unused_entry\n{marker}{body}\n{probe}"),
    )
    .unwrap();
    if let Some(exe) = compile_harness(dir, &path, "display-oom") {
        let output =
            run_bounded(Command::new(exe).current_dir(dir), RUN_TIMEOUT, RUN_LIMITS).unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
