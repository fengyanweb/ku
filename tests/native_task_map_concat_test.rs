//! Real generated-C allocation/ownership regression for the private map view.
//! The generic control differs only by an IR Read of the projection temporary.
//! Invalid-header rejection is not covered here: adapter start may reject it
//! before the new emission site, which would be misleading coverage.

#[path = "support/native_allocation_harness.rs"]
mod native_allocation_harness;
#[allow(dead_code)]
#[path = "support/native_pg_harness.rs"]
mod native_harness;
#[path = "support/native_task_ledger.rs"]
mod native_task_ledger;

use ku::{
    backend::c,
    checker::Checker,
    ir::{self, task::*, IrType},
    lexer::Lexer,
    parser::Parser,
};
use native_harness::{
    compile_harness, run_bounded, TempDir, NATIVE_THREAD_LIFECYCLE_HARNESS, RUN_LIMITS, RUN_TIMEOUT,
};
use std::{fs, process::Command};

fn slot(ty: IrType) -> TaskSlot {
    TaskSlot {
        ty: TaskSlotType::Value {
            ty,
            borrowed: false,
        },
    }
}

fn projection_function(id: usize, generic: bool) -> TaskFunction {
    let mut operations = vec![
        TaskOp::Init {
            dst: SlotId(1),
            value: TaskConstant::Str("pre:".into()),
        },
        TaskOp::Init {
            dst: SlotId(2),
            value: TaskConstant::Str("rid".into()),
        },
        TaskOp::HttpMapGet {
            dst: SlotId(3),
            request: SlotId(0),
            key: SlotId(2),
            map: "query".into(),
        },
    ];
    if generic {
        // Read emits no C side effect but makes the projection observed, so
        // the private one-consumer proof must retain the owned snapshot.
        operations.push(TaskOp::Read { slot: SlotId(3) });
    }
    operations.extend([
        TaskOp::Drop { slot: SlotId(2) },
        TaskOp::StringConcat {
            dst: SlotId(4),
            left: SlotId(1),
            right: SlotId(3),
        },
        TaskOp::Drop { slot: SlotId(1) },
        TaskOp::Drop { slot: SlotId(3) },
        TaskOp::Drop { slot: SlotId(0) },
        TaskOp::WrapOk {
            dst: SlotId(5),
            src: SlotId(4),
        },
    ]);
    TaskFunction {
        id: TaskFunctionId(id),
        name: if generic { "Generic" } else { "PrivateView" }.into(),
        slots: vec![
            slot(IrType::Named("__ku_http_request".into())),
            slot(IrType::Str),
            slot(IrType::Str),
            slot(IrType::Str),
            slot(IrType::Str),
            slot(IrType::Result(Box::new(IrType::Str))),
        ],
        parameters: vec![SlotId(0)],
        entry: StateId(0),
        result: IrType::Result(Box::new(IrType::Str)),
        states: vec![TaskState {
            operations,
            terminator: TaskTerminator::Complete { value: SlotId(5) },
        }],
    }
}

fn replace_once(text: String, before: &str, after: &str) -> String {
    assert_eq!(text.matches(before).count(), 1, "fixture anchor: {before}");
    text.replacen(before, after, 1)
}

#[test]
fn native_task_map_concat_preserves_owners_charge_and_failures_without_projection_copy() {
    let ast = Parser::new(
        Lexer::new("async fn main(): null! { return ok(null) }")
            .lex()
            .unwrap(),
    )
    .parse_program()
    .unwrap();
    Checker::new().check(&ast).unwrap();
    let mut native = ir::task_lower::lower_program(&ast).unwrap();
    assert_eq!(native.tasks.functions.len(), 1);
    native.tasks.functions.push(projection_function(1, false));
    native.tasks.functions.push(projection_function(2, true));
    let mut staged = projection_function(3, false);
    staged.states[0].terminator = TaskTerminator::Exit { value: SlotId(5) };
    native.tasks.functions.push(staged);
    let generated = c::generate_native_task_c_source(&native, &Default::default()).unwrap();
    let hooks = format!(
        "{NATIVE_THREAD_LIFECYCLE_HARNESS}\n{}\n{}\n{}\n{}\n",
        native_task_ledger::LEDGER_LOCK,
        native_allocation_harness::ALLOCATION_HOOK,
        native_task_ledger::LOCKED_ALLOCATIONS,
        HOOK_DECLARATIONS
    );
    let generated = replace_once(
        generated,
        "typedef struct KuString {",
        &format!("{hooks}typedef struct KuString {{"),
    );
    // Count only the actual clone/concat allocation, copy and charge sites.
    // Every wrapper below calls the original implementation; only the selected
    // concat malloc failure is injected. No driver accounting is stubbed.
    let begin = generated
        .find("static uint32_t ku_task_host_clone_string(")
        .unwrap();
    let end = begin
        + generated[begin..]
            .find("/* Flat local arrays share")
            .unwrap();
    let original = &generated[begin..end];
    let mut observed = replace_once(
        original.to_owned(),
        "KuString source, KuString* output) {",
        "KuString source, KuString* output) {\n  map_phase=1u; map_calls[1]++;",
    );
    observed = replace_once(
        observed,
        "KuString left, KuString right, KuString* output) {",
        "KuString left, KuString right, KuString* output) {\n  map_phase=2u; map_calls[2]++;",
    );
    for (before, after, count) in [
        (
            "host->reconcile_charge(host->allocation_context)",
            "map_reconcile(host)",
            4,
        ),
        (
            "ku_task_driver_grow_charge(host->ticket,capacity)",
            "map_grow(host->ticket,capacity)",
            2,
        ),
        ("malloc(capacity)", "map_allocate(capacity)", 2),
        (
            "memcpy(bytes,source.ptr,source.len)",
            "map_copy(bytes,source.ptr,source.len)",
            1,
        ),
        (
            "memcpy(bytes,left.ptr,left.len)",
            "map_copy(bytes,left.ptr,left.len)",
            1,
        ),
        (
            "memcpy(bytes+left.len,right.ptr,right.len)",
            "map_copy(bytes+left.len,right.ptr,right.len)",
            1,
        ),
    ] {
        assert_eq!(observed.matches(before).count(), count, "{before}");
        observed = observed.replace(before, after);
    }
    let mut generated = format!("{}{}{}", &generated[..begin], observed, &generated[end..]);
    let resume = "static uint32_t ku_task_3_resume(void* raw) {";
    generated = replace_once(
        generated,
        resume,
        &format!("{resume}\n  uint32_t held=map_hold_start(raw); if(held!=UINT32_MAX)return held;"),
    );
    let staged = "status = ku_task_frame_3_resume(&instance->frame, sizeof(instance->frame), KU_TASK_FRAME_ABI_VERSION, &clock);";
    generated = replace_once(
        generated,
        staged,
        &format!(
            "{staged}\n    if(map_hold_staged(instance,status))return KU_TASK_CONTROL_PENDING;"
        ),
    );
    generated = replace_once(
        generated,
        "int main(void) {",
        "static int fixture_original_main(void) {",
    );
    generated.push_str(C_MAIN);
    let directory = TempDir::new("native-task-map-concat");
    let path = directory.path().join("program.c");
    fs::write(&path, generated).unwrap();
    let Some(executable) = compile_harness(directory.path(), &path, "program") else {
        assert!(
            std::env::var_os("GITHUB_ACTIONS").is_none(),
            "CI requires a C compiler"
        );
        return;
    };
    let output = run_bounded(
        Command::new(executable).current_dir(directory.path()),
        RUN_TIMEOUT,
        RUN_LIMITS,
    )
    .expect("map-concat host regression must finish within the existing bound");
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().replace('\r', ""),
        "map-concat-owners-ok\n"
    );
    assert!(output.stderr.is_empty());
}

const HOOK_DECLARATIONS: &str = r#"
static unsigned map_phase,map_fail_concat;
static size_t map_calls[3],map_allocations[3],map_copy_calls[3],map_copy_bytes[3],map_reconciles[3],map_grows[3];
static uintptr_t map_owner,map_projection,map_output;
static size_t map_owner_frees,map_projection_frees,map_output_frees,map_prepaid;
static void* map_runtime;
static void* map_allocate(size_t);
static void* map_copy(void*,const void*,size_t);
static uint32_t map_grow(const void*,size_t);
static uint32_t map_reconcile(void*);
static void map_free(void*);
static uint32_t map_hold_start(void*);
static int map_hold_staged(void*,uint32_t);
#undef free
#define free map_free
"#;

const C_MAIN: &str = r#"
typedef struct MapRuntime { KuTaskDriverV1 driver; KuTaskDriverSlotV1 slots[2]; size_t ring[2]; } MapRuntime;
static const uint8_t map_text[12]={0xe4,0xb8,0xad,0xe6,0x96,0x87,0xf0,0x9f,0x99,0x82,0,0x41};
static uint64_t map_deadline(void) { return ku_task_driver_now_ms()+2000u; }
static KuTaskDriverSnapshotV1 map_snapshot(MapRuntime* runtime) {
  KuTaskDriverSnapshotV1 out={0}; CHECK(ku_task_driver_snapshot(&runtime->driver,&out)==KU_TASK_DRIVER_OK); return out;
}
static void map_free(void* pointer) {
  fixture_alloc_lock();
  if(pointer&&(uintptr_t)pointer==map_owner) map_owner_frees++;
  if(pointer&&(uintptr_t)pointer==map_projection) map_projection_frees++;
  if(pointer&&(uintptr_t)pointer==map_output) map_output_frees++;
  fixture_alloc_unlock(); fixture_free(pointer);
}
static void* map_allocate(size_t capacity) {
  CHECK(map_phase==1u||map_phase==2u); map_allocations[map_phase]++;
  KuTaskDriverSnapshotV1 charged=map_snapshot((MapRuntime*)map_runtime);
  if(map_phase==2u) map_prepaid=charged.reserved_bytes;
  void* out=map_phase==2u&&map_fail_concat ? NULL : fixture_malloc(capacity);
  if(map_phase==1u) map_projection=(uintptr_t)out; else map_output=(uintptr_t)out;
  CHECK(!out||(uintptr_t)out!=map_owner); return out;
}
static void* map_copy(void* to,const void* from,size_t size) {
  CHECK(map_phase==1u||map_phase==2u); map_copy_calls[map_phase]++;map_copy_bytes[map_phase]+=size;
  return memcpy(to,from,size);
}
static uint32_t map_grow(const void* raw,size_t bytes) {
  CHECK(map_phase==1u||map_phase==2u);map_grows[map_phase]++;
  return ku_task_driver_grow_charge((const KuTaskDriverTicketV1*)raw,bytes);
}
static uint32_t map_reconcile(void* raw) {
  CHECK(map_phase==1u||map_phase==2u);map_reconciles[map_phase]++;
  KuTaskAdapterHostV1* host=(KuTaskAdapterHostV1*)raw;
  return host->reconcile_charge(host->allocation_context);
}
static void map_reset(void) {
  CHECK(!fixture_ledger().allocations&&!fixture_ledger().bytes);
  map_phase=map_fail_concat=0;map_owner=map_projection=map_output=0;
  map_owner_frees=map_projection_frees=map_output_frees=map_prepaid=0;
  memset(map_calls,0,sizeof(map_calls));memset(map_allocations,0,sizeof(map_allocations));
  memset(map_copy_calls,0,sizeof(map_copy_calls));memset(map_copy_bytes,0,sizeof(map_copy_bytes));
  memset(map_reconciles,0,sizeof(map_reconciles));memset(map_grows,0,sizeof(map_grows));
}
static void map_finish(MapRuntime* runtime) {
  CHECK(ku_task_driver_wait_idle(&runtime->driver,map_deadline())==KU_TASK_DRIVER_OK);
  KuTaskDriverSnapshotV1 empty=map_snapshot(runtime);
  CHECK(!empty.resident&&!empty.reserved_bytes&&!empty.queued&&!empty.running&&!empty.fault);
  CHECK(ku_task_driver_shutdown(&runtime->driver,map_deadline())==KU_TASK_DRIVER_OK);
  uint64_t deadline=runtime->driver.shutdown_deadline;
  CHECK(ku_task_driver_join(&runtime->driver,deadline)==KU_TASK_DRIVER_OK);
  CHECK(runtime->driver.workers_created==1u&&runtime->driver.workers_exited==1u&&runtime->driver.workers_joined==1u);
  CHECK(ku_task_driver_destroy(&runtime->driver)==KU_TASK_DRIVER_OK);
  CHECK(!fixture_ledger().allocations&&!fixture_ledger().bytes&&!fixture_ledger().overflow);
}
static unsigned map_cancel_mode,map_cancel_seen;
static KuTestEvent map_cancel_event;
static uint32_t map_hold_start(void* raw) {
  if(map_cancel_mode!=1u||map_cancel_seen)return UINT32_MAX;
  KuTaskInstance_3* instance=(KuTaskInstance_3*)raw;
  CHECK(!instance->frame.header.result_initialized&&!instance->frame.header.running);
  CHECK(ku_task_driver_set_intent(&instance->ticket,KU_TASK_DRIVER_WAIT)==KU_TASK_DRIVER_OK);
  map_cancel_seen=1u;CHECK(ku_test_event_set(&map_cancel_event));
  return KU_TASK_CONTROL_PENDING;
}
static int map_hold_staged(void* raw,uint32_t status) {
  if(map_cancel_mode!=2u||status!=KU_TASK_FRAME_EXIT_STAGED||map_cancel_seen)return 0;
  KuTaskInstance_3* instance=(KuTaskInstance_3*)raw;
  CHECK(instance->frame.header.result_initialized&&!instance->frame.header.running);
  CHECK(instance->frame.result.ok&&(uintptr_t)instance->frame.result.value.ptr==map_output);
  CHECK(!(instance->frame.header.initialized&(UINT64_C(1)<<3)));
  CHECK(!instance->frame.s_3.ptr&&!instance->frame.s_3.len&&!instance->frame.s_3.capacity);
  CHECK(ku_task_driver_set_intent(&instance->ticket,KU_TASK_DRIVER_WAIT)==KU_TASK_DRIVER_OK);
  map_cancel_seen=1u;CHECK(ku_test_event_set(&map_cancel_event));
  return 1;
}
static void map_cancel_case(unsigned mode) {
  map_reset();MapRuntime runtime={0};map_runtime=&runtime;
  map_cancel_mode=mode;map_cancel_seen=0;CHECK(ku_test_event_init(&map_cancel_event));
  uint8_t* bytes=(uint8_t*)malloc(31u);CHECK(bytes);memcpy(bytes,map_text,sizeof(map_text));
  map_owner=(uintptr_t)bytes;
  KuStruct___ku_http_request request={0};request.query=ku_object_new(8u);CHECK(request.query);
  ku_object_set(request.query,ku_string_static((const uint8_t*)"rid",3u),
      ku_v_str((KuString){bytes,sizeof(map_text),31u,KU_STRING_OWNED}));
  size_t inputs=0;CHECK(ku_task_3_inputs(NULL,NULL,0,1,&request,&inputs)==KU_TASK_DRIVER_OK);
  size_t fixed=ku_task_driver_fixed_storage_bytes(2u);
  CHECK(ku_task_driver_init(&runtime.driver,sizeof(runtime.driver),KU_TASK_DRIVER_ABI_VERSION,
      runtime.slots,2u,runtime.ring,2u,fixed+sizeof(KuTaskInstance_3)+inputs+16u,1u,map_deadline())==KU_TASK_DRIVER_OK);
  KuTaskValueV1 task={0};CHECK(ku_task_3_start_value(&runtime.driver,&request,&task)==KU_TASK_DRIVER_OK);
  CHECK(!request.query&&ku_test_event_wait(&map_cancel_event,2000));
  CHECK(ku_task_driver_wait_idle(&runtime.driver,map_deadline())==KU_TASK_DRIVER_OK);
  CHECK(map_cancel_seen==1u&&!map_calls[1]&&!map_projection_frees&&!map_output_frees);
  CHECK(map_calls[2]==(mode==2u ? 1u : 0u));
  CHECK(map_owner_frees==(mode==2u ? 1u : 0u));
  CHECK(ku_task_driver_request_cancel(&task.ticket,&task.owner.lease,KU_TASK_CONTROL_CANCELLED,map_deadline())==KU_TASK_CONTROL_OK);
  CHECK(ku_task_driver_wait_idle(&runtime.driver,map_deadline())==KU_TASK_DRIVER_OK);
  KuTaskAdapterOutcomeV1 cancelled={0};
  CHECK(ku_task_value_take(&task,NULL,&cancelled)==KU_TASK_CONTROL_CANCELLED);
  CHECK(ku_task_outcome_empty(&cancelled,4u));
  CHECK(ku_task_value_drop(&task,map_deadline())==KU_TASK_DRIVER_OK);
  CHECK(map_owner_frees==1u&&map_output_frees==(mode==2u ? 1u : 0u));
  CHECK(!map_projection_frees&&map_cancel_seen==1u);
  CHECK(ku_test_event_destroy(&map_cancel_event));map_cancel_mode=0;
  map_finish(&runtime);
}
static void map_case(unsigned generic,unsigned failure,unsigned empty) {
  map_reset(); MapRuntime runtime={0};map_runtime=&runtime;
  const size_t length=empty ? 0u : sizeof(map_text),capacity=empty ? 1u : 31u;
  uint8_t* bytes=(uint8_t*)malloc(capacity);CHECK(bytes);memcpy(bytes,map_text,length);map_owner=(uintptr_t)bytes;
  KuStruct___ku_http_request request={0};request.query=ku_object_new(8u);CHECK(request.query);
  ku_object_set(request.query,ku_string_static((const uint8_t*)"rid",3u),ku_v_str((KuString){bytes,length,empty ? 0u : capacity,KU_STRING_OWNED}));
  size_t inputs=0;
  CHECK(ku_task_1_inputs(NULL,NULL,0,1,&request,&inputs)==KU_TASK_DRIVER_OK);
  const size_t frame=generic ? sizeof(KuTaskInstance_2) : sizeof(KuTaskInstance_1);
  const size_t output_bytes=4u+length,clone_bytes=generic ? (length ? length : 1u) : 0u;
  size_t fixed=ku_task_driver_fixed_storage_bytes(2u);
  CHECK(ku_task_driver_init(&runtime.driver,sizeof(runtime.driver),KU_TASK_DRIVER_ABI_VERSION,
      runtime.slots,2u,runtime.ring,2u,fixed+frame+inputs+clone_bytes+output_bytes-(failure==1u ? 1u : 0u),1u,map_deadline())==KU_TASK_DRIVER_OK);
  map_fail_concat=failure==2u;
  KuTaskValueV1 task={0};
  uint32_t started=generic ? ku_task_2_start_value(&runtime.driver,&request,&task)
      : ku_task_1_start_value(&runtime.driver,&request,&task);
  CHECK(started==KU_TASK_DRIVER_OK&&!request.query);
  CHECK(ku_task_driver_wait_result(&task.ticket,&task.owner.lease,map_deadline())==KU_TASK_DRIVER_WAIT_READY);
  CHECK(ku_task_driver_wait_idle(&runtime.driver,map_deadline())==KU_TASK_DRIVER_OK);
  CHECK(map_calls[1]==generic&&map_calls[2]==1u);
  CHECK(map_allocations[1]==generic&&map_projection_frees==generic&&map_owner_frees==1u);
  CHECK(map_grows[1]==generic&&map_reconciles[1]==generic);
  CHECK(map_grows[2]==1u&&map_reconciles[2]==(failure==2u ? 2u : 1u));
  CHECK(map_allocations[2]==(failure==1u ? 0u : 1u));
  CHECK(map_copy_bytes[1]==(generic ? length : 0u)&&map_copy_calls[1]==(generic&&!empty ? 1u : 0u));
  CHECK(map_copy_bytes[2]==(failure ? 0u : output_bytes));
  CHECK(map_copy_calls[2]==(failure ? 0u : empty ? 1u : 2u));
  if(failure!=1u) CHECK(map_prepaid==frame+inputs+clone_bytes+output_bytes);
  KuTaskAdapterOutcomeV1 output={0};CHECK(ku_task_value_take(&task,NULL,&output)==KU_TASK_CONTROL_OK);
  CHECK(output.result_kind==4u);
  if(!failure) {
    KuString joined=output.value.string.value;
    CHECK(output.exit_class==KU_TASK_EXIT_USER_RESULT&&output.value.string.ok);
    CHECK(joined.storage==KU_STRING_OWNED&&joined.len==output_bytes&&joined.capacity==output_bytes);
    CHECK((uintptr_t)joined.ptr==map_output&&(uintptr_t)joined.ptr!=map_owner&&(uintptr_t)joined.ptr!=map_projection);
    CHECK(!memcmp(joined.ptr,"pre:",4u)&&!memcmp(joined.ptr+4u,map_text,length));
    CHECK(!map_output_frees);
  } else {
    const char* code=failure==1u ? "memory_limit" : "out_of_memory";
    CHECK(output.exit_class==KU_TASK_EXIT_RUNTIME_FAILURE&&!output.value.string.ok);
    CHECK(output.value.string.error.code.len==strlen(code)&&!memcmp(output.value.string.error.code.ptr,code,strlen(code)));
  }
  CHECK(map_snapshot(&runtime).reserved_bytes==frame);
  ku_task_outcome_drop(&output);CHECK(map_output_frees==(!failure ? 1u : 0u));
  CHECK(ku_task_value_drop(&task,map_deadline())==KU_TASK_DRIVER_OK);
  map_finish(&runtime);
}
int main(void) {
  for(unsigned generic=0;generic<2u;generic++) {
    for(unsigned failure=0;failure<3u;failure++) map_case(generic,failure,0u);
    map_case(generic,0u,1u);
  }
  map_cancel_case(1u);map_cancel_case(2u);
  puts("map-concat-owners-ok");return 0;
}
"#;
