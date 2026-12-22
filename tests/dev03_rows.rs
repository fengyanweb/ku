//! DEV-03 nested array boundaries. The host-level harness also checks that
//! valid inputs move, rejected inputs stay owned, and cleanup refunds scratch.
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
use std::{fs, process::Command};

fn generate(source: &str) -> String {
    let ast = Parser::new(Lexer::new(source).lex().unwrap())
        .parse_program()
        .unwrap();
    Checker::new().check(&ast).unwrap();
    let native = task_lower::lower_program(&ast).unwrap();
    c::generate_native_task_c_source(&native, &Default::default()).unwrap()
}

fn execute(c: &str, expected: &str) {
    let dir = TempDir::new("dev03-rows");
    let src = dir.path().join("program.c");
    fs::write(&src, c).unwrap();
    let path = compile_harness(dir.path(), &src, "program").expect("C compiler required");
    let result = run_bounded(
        Command::new(path).current_dir(dir.path()),
        RUN_TIMEOUT,
        RUN_LIMITS,
    )
    .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(result.stderr.is_empty());
    assert_eq!(
        String::from_utf8(result.stdout)
            .unwrap()
            .replace("\r\n", "\n"),
        expected
    );
}

#[test]
fn empty_context_does_not_hide_wrong_shape_wrong_leaf_or_repeat_move() {
    for argument in [
        "[[],[1]]",
        "[[],[[true]]]",
        "[[[],[1], [false]]]",
        "[row,row]",
    ] {
        let source=format!("async fn Sink(xs:[[[int]]]):int! {{ return ok(xs.len()) }} async fn main():null! {{ row=[[1]] println((await Sink({argument}))?) return ok(null) }}");
        let ast = Parser::new(Lexer::new(&source).lex().unwrap())
            .parse_program()
            .unwrap();
        assert!(Checker::new().check(&ast).is_err(), "accepted {argument}");
    }
}

#[test]
fn only_deep_transport_emits_layer_guard() {
    for source in [
        "async fn main():null! { return ok(null) }",
        "async fn main():null! { v=[[[1]]] println(v.len()) return ok(null) }",
        "async fn Send(x:[[str]]):[[str]]! { return ok(x) } async fn main():null! { return ok(null) }",
    ]{
        assert!(!generate(source).contains("ku_task_layers_check"));
    }
}

#[test]
fn ragged_owners_survive_await_result_and_indirect_call() {
    let source = r#"
async fn Tick():int! { return ok(9) }
async fn Carry(xs:[[[[str]]]]):[[[[str]]]]! {
    println((await Tick())?)
    return ok(xs)
}
async fn Forward(xs:[[[[str]]]]!):[[[[str]]]]! { return xs }
async fn main():null! {
    saved:[[[[str]]]] = [[],[[],[[],["海"+"浪","b"]]]]
    send:async fn([[[[str]]]]):[[[[str]]]]! = Carry
    transferred=(await send(saved.clone()))?
    println(saved.len())
    for layer in (await Forward(ok(transferred)))? { println(layer) }
    return ok(null)
}
"#;
    let c = generate(source);
    assert!(c.contains("ku_task_layers_check"));
    execute(&c, "9\n2\n[]\n[[], [[], [海浪, b]]]\n");
}

#[test]
fn mixed_arrays_fail_and_recover() {
    let source = r#"
async fn Mix(flags:[[[bool]]], rows:[[str]], texts:[str], nums:[[[[int]]]]):[[[bool]]]! {
    if (flags.is_empty()) { fail "empty" }
    println(rows.len()+texts.len()+nums.len())
    return ok(flags)
}
async fn main():null! {
    try {
        missing=(await Mix([], [["a"+"b"]], ["err"], [[[[1]]]]))?
        println(missing)
    } catch (e) { println(e.message) }
    moved=(await Mix([[],[[],[false,true]]],[["a"+"b"]],["hello"],[[[[1]]]]))?
    println(moved)
    return ok(null)
}
"#;
    execute(&generate(source), "empty\n3\n[[], [[], [false, true]]]\n");
}

#[test]
fn deep_transfer_alias_refusal_budget_cancellation_and_partial_clone() {
    let source = r#"
async fn Pass(xs:[[[str]]]):[[[str]]]! { print("gate") return ok(xs) }
async fn Copy(xs:[[[str]]]):[[[str]]]! { print("gate") return ok(xs.clone()) }
async fn main():null! { return ok(null) }
"#;
    let hooks = format!(
        "{NATIVE_THREAD_LIFECYCLE_HARNESS}\n{}\n{}\n{}\n{PRELUDE}\n",
        native_task_ledger::LEDGER_LOCK,
        native_allocation_harness::ALLOCATION_HOOK,
        native_task_ledger::LOCKED_ALLOCATIONS
    );
    let c = generate(source)
        .replacen(
            "typedef struct KuString {",
            &format!("{hooks}typedef struct KuString {{"),
            1,
        )
        .replacen("int main(void) {", "static int fixture_main(void) {", 1);
    execute(&(c + DRIVER), "layers-ok\n");
}

const PRELUDE: &str = r#"
#undef malloc
static unsigned countdown;
static void* gated_allocate(size_t size) {
  fixture_alloc_lock();
  int fail=countdown && !--countdown;
  fixture_alloc_unlock();
  return fail?NULL:fixture_malloc(size);
}
#define malloc gated_allocate
static size_t pause_write(const void*,size_t,size_t,FILE*);
#define fwrite pause_write
"#;

const DRIVER: &str = r#"
#undef fwrite
static KuTestEvent entered,proceed;
static size_t pause_write(const void* text,size_t size,size_t n,FILE* stream) {
  CHECK(stream==stdout && size==1u && n==4u && !memcmp(text,"gate",4u));
  CHECK(ku_test_event_set(&entered));
  CHECK(ku_test_event_wait(&proceed,3000));
  return n;
}
static void exercise(int clone,unsigned fail,int limited,uint32_t cancellation) {
  CHECK(ku_test_event_init(&entered) && ku_test_event_init(&proceed));
  KuTaskDriverV1 driver={0}; KuTaskDriverSlotV1 slots[2]={0}; size_t ring[2]={0};
  uint64_t deadline=ku_task_driver_now_ms()+5000u;
  KuArray_array_str* outer=malloc(2u*sizeof(*outer));
  KuArray_str* middle=malloc(2u*sizeof(*middle));
  KuString* left=malloc(sizeof(*left));
  KuString* right=malloc(sizeof(*right));
  uint8_t* letters=malloc(3u);
  CHECK(outer && middle && left && right && letters);
  memcpy(letters,"abc",3u);
  *left=(KuString){letters,3u,3u,KU_STRING_OWNED};
  *right=(KuString){0};
  middle[0]=(KuArray_str){1u,left,1u}; middle[1]=(KuArray_str){1u,right,1u};
  outer[0]=(KuArray_array_str){2u,middle,2u}; outer[1]=(KuArray_array_str){0};
  KuArray_array_array_str input={2u,outer,2u};
  size_t charge=2u*sizeof(*outer)+2u*sizeof(*middle)+2u*sizeof(*left)+3u;
  size_t instance=clone?sizeof(KuTaskInstance_1):sizeof(KuTaskInstance_0);
  size_t budget=ku_task_driver_fixed_storage_bytes(2u)+instance+(limited?2u*charge-1u:16384u);
  CHECK(ku_task_driver_init(&driver,sizeof(driver),KU_TASK_DRIVER_ABI_VERSION,slots,2u,ring,2u,budget,1u,deadline)==KU_TASK_DRIVER_OK);
  KuTaskValueV1 task={0};
  KuTaskDriverSnapshotV1 snapshot={0};
  if(!clone && !cancellation) {
    outer[1]=outer[0];
    CHECK(ku_task_0_start_value(&driver,&input,&task)==KU_TASK_DRIVER_INVALID_ARGUMENT);
    outer[1]=(KuArray_array_str){0};
    middle[1].len=2u;
    CHECK(ku_task_0_start_value(&driver,&input,&task)==KU_TASK_DRIVER_INVALID_ARGUMENT);
    middle[1].len=1u;
    middle[1].data=left;
    CHECK(ku_task_0_start_value(&driver,&input,&task)==KU_TASK_DRIVER_INVALID_ARGUMENT);
    middle[1].data=right;
    *right=*left;
    CHECK(ku_task_0_start_value(&driver,&input,&task)==KU_TASK_DRIVER_INVALID_ARGUMENT);
    *right=(KuString){(uint8_t*)middle,1u,1u,KU_STRING_OWNED};
    CHECK(ku_task_0_start_value(&driver,&input,&task)==KU_TASK_DRIVER_INVALID_ARGUMENT);
    *right=(KuString){0};
    CHECK(input.data==outer && outer[0].data==middle && middle[0].data==left && left->ptr==letters && !task.tag);
    KuString strings[65]={{0}};
    KuArray_str wide={65u,strings,65u};
    KuArray_array_str rows={1u,&wide,1u};
    KuArray_array_array_str many={1u,&rows,1u};
    size_t bytes=123u;
    fixture_alloc_lock(); countdown=1; fixture_alloc_unlock();
    CHECK(ku_task_0_inputs(&driver,NULL,0,1,&many,&bytes)==KU_TASK_ADAPTER_OUT_OF_MEMORY);
    CHECK(bytes==123u && many.data==&rows);
    CHECK(ku_task_0_inputs(&driver,NULL,0,1,&many,&bytes)==KU_TASK_DRIVER_OK);
    CHECK(bytes==sizeof(rows)+sizeof(wide)+sizeof(strings));
    CHECK(ku_task_driver_snapshot(&driver,&snapshot)==KU_TASK_DRIVER_OK);
    CHECK(!snapshot.resident && !snapshot.reserved_bytes && !snapshot.fault);
  }
  uint32_t start=clone?ku_task_1_start_value(&driver,&input,&task):ku_task_0_start_value(&driver,&input,&task);
  CHECK(start==KU_TASK_DRIVER_OK && task.tag==KU_TASK_VALUE_LIVE);
  CHECK(!input.data && !input.len && !input.capacity);
  CHECK(ku_test_event_wait(&entered,3000));
  CHECK(ku_task_driver_snapshot(&driver,&snapshot)==KU_TASK_DRIVER_OK);
  CHECK(snapshot.reserved_bytes==instance+charge);
  if(cancellation) CHECK(ku_task_driver_request_cancel(&task.ticket,&task.owner.lease,cancellation,deadline)==KU_TASK_CONTROL_OK);
  fixture_alloc_lock(); countdown=fail; fixture_alloc_unlock();
  CHECK(ku_test_event_set(&proceed));
  CHECK(ku_task_driver_wait_result(&task.ticket,&task.owner.lease,deadline)==KU_TASK_DRIVER_WAIT_READY);
  CHECK(ku_task_driver_wait_idle(&driver,deadline)==KU_TASK_DRIVER_OK);
  KuTaskAdapterOutcomeV1 outcome={0};
  uint32_t status=ku_task_value_take(&task,NULL,&outcome);
  if(cancellation) CHECK(status==cancellation && ku_task_outcome_empty(&outcome,KU_TASK_OUTCOME_KIND_array_array_array_str));
  else {
    CHECK(status==KU_TASK_CONTROL_OK && outcome.result_kind==KU_TASK_OUTCOME_KIND_array_array_array_str);
    KuResult_array_array_array_str* result=&outcome.value.array_array_array_str;
    if(fail || limited) {
      CHECK(!result->ok && outcome.exit_class==KU_TASK_EXIT_RUNTIME_FAILURE);
      KuString code=result->error.code;
      const char* expected=limited?"memory_limit":"out_of_memory";
      CHECK(code.len==strlen(expected) && !memcmp(code.ptr,expected,code.len));
    } else {
      CHECK(result->ok && result->value.len==2u);
      KuString* str=result->value.data[0].data[0].data;
      CHECK(str->len==3u && !memcmp(str->ptr,"abc",3u));
      if(!clone) CHECK(result->value.data==outer && outer[0].data==middle && str==left && str->ptr==letters);
      KuTaskAdapterOutcomeV1 second={0};
      CHECK(ku_task_value_take(&task,NULL,&second)!=KU_TASK_CONTROL_OK);
      CHECK(ku_task_outcome_empty(&second,KU_TASK_OUTCOME_KIND_array_array_array_str));
    }
  }
  ku_task_outcome_drop(&outcome);
  CHECK(ku_task_value_drop(&task,deadline)==KU_TASK_DRIVER_OK);
  CHECK(ku_task_driver_wait_idle(&driver,deadline)==KU_TASK_DRIVER_OK);
  CHECK(ku_task_driver_snapshot(&driver,&snapshot)==KU_TASK_DRIVER_OK);
  CHECK(!snapshot.resident && !snapshot.reserved_bytes && !snapshot.fault);
  CHECK(ku_task_driver_shutdown(&driver,deadline)==KU_TASK_DRIVER_OK);
  CHECK(ku_task_driver_join(&driver,deadline)==KU_TASK_DRIVER_OK);
  CHECK(ku_task_driver_destroy(&driver)==KU_TASK_DRIVER_OK);
  CHECK(ku_test_event_destroy(&entered) && ku_test_event_destroy(&proceed));
  CHECK(!fixture_ledger().allocations && !fixture_ledger().bytes && !fixture_ledger().overflow);
}
int main(void) {
  exercise(0,0,0,0); exercise(1,0,0,0);
  exercise(0,0,0,KU_TASK_CONTROL_CANCELLED);
  exercise(0,0,0,KU_TASK_CONTROL_TIMED_OUT);
  exercise(1,0,1,0);
  /* outer allocation, middle, left row, string, right row. */
  for(unsigned fail=1;fail<=5;fail++) exercise(1,fail,0,0);
  puts("layers-ok");
  return 0;
}
"#;
