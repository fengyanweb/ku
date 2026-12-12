//! Executes the actual emitted lookup statement, not a handwritten validator.
//! This is a generated-block unit test; the sibling map-concat test exercises
//! complete Task ownership, budget refusal and allocation-failure lifecycles.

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

fn function(id: usize, generic: bool) -> TaskFunction {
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
        operations.push(TaskOp::Read { slot: SlotId(3) });
    }
    operations.extend([
        TaskOp::StringConcat {
            dst: SlotId(4),
            left: SlotId(1),
            right: SlotId(3),
        },
        TaskOp::Drop { slot: SlotId(2) },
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
        name: format!("Headers{id}"),
        slots: [
            IrType::Named("__ku_http_request".into()),
            IrType::Str,
            IrType::Str,
            IrType::Str,
            IrType::Str,
            IrType::Result(Box::new(IrType::Str)),
        ]
        .into_iter()
        .map(|ty| TaskSlot {
            ty: TaskSlotType::Value {
                ty,
                borrowed: false,
            },
        })
        .collect(),
        parameters: vec![SlotId(0)],
        entry: StateId(0),
        result: IrType::Result(Box::new(IrType::Str)),
        states: vec![TaskState {
            operations,
            terminator: TaskTerminator::Complete { value: SlotId(5) },
        }],
    }
}

// The emitted block contains nested compound literals and error branches.
// Preserve the entire balanced statement, including its original validation.
fn statement(source: &str) -> &str {
    assert!(source.starts_with('{'));
    let (mut depth, mut quote, mut escaped) = (0usize, None, false);
    for (index, byte) in source.bytes().enumerate() {
        if let Some(delimiter) = quote {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == delimiter {
                quote = None;
            }
            continue;
        }
        match byte {
            b'"' | b'\'' => quote = Some(byte),
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return &source[..=index];
                }
            }
            _ => {}
        }
    }
    panic!("unterminated emitted statement")
}

fn wrapper(generated: &str, id: usize) -> String {
    let prefix = format!("static uint32_t ku_task_frame_{id}_drive(");
    let drive = &generated[generated.find(&prefix).unwrap()..];
    // Hosted drives may emit a reservation gate even when this state is not
    // pure. Copy only their preceding declarations, never execute that gate
    // with the intentionally inert block-test ticket/control.
    let dispatch = drive.find("  goto ku_task_dispatch;").unwrap();
    let declarations_end = drive.find("  if (").map_or(dispatch, |at| at.min(dispatch));
    let declarations = &drive[..declarations_end];
    assert!(!declarations.contains("ku_task_driver_compute_reserve_begin"));
    let start = drive.find("{ KuValue* field_value=ku_object_get(").unwrap();
    let block = statement(&drive[start..]);
    assert_eq!(block.matches("ku_object_get(").count(), 1);
    let arguments = block
        .split_once("ku_object_get(")
        .unwrap()
        .1
        .split_once(");")
        .unwrap()
        .0;
    let (map, key) = arguments.split_once(',').unwrap();
    let request = map.strip_suffix(".query").unwrap();
    let output = if id == 1 {
        assert!(block.contains("__ku_map_concat_view="));
        "__ku_map_concat_view"
    } else {
        assert!(!block.contains("__ku_map_concat_view="));
        block
            .split_once("field_string,&")
            .unwrap()
            .1
            .split_once(");")
            .unwrap()
            .0
    };
    format!("{}\n  {request}=header_request;\n  {key}=header_key;\n{}\n  header_output={output};\n  return KU_TASK_FRAME_READY;\nku_task_terminated:;\nku_task_protected_failure:;\n  return KU_TASK_FRAME_INVALID_STATE;\n}}\n",
        declarations.replacen(&format!("ku_task_frame_{id}_drive"), &format!("header_block_{id}"), 1),
        block.replacen("ku_object_get(", "header_lookup(", 1))
}

#[test]
fn native_task_map_concat_generated_lookup_rejects_invalid_metadata_without_allocating() {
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
    native.tasks.functions.push(function(1, false));
    native.tasks.functions.push(function(2, true));
    let generated = c::generate_native_task_c_source(&native, &Default::default()).unwrap();
    let wrappers = format!("{}\n{}", wrapper(&generated, 1), wrapper(&generated, 2));
    assert_eq!(generated.matches("typedef struct KuString {").count(), 1);
    assert_eq!(generated.matches("int main(void) {").count(), 1);
    let hooks = format!(
        "{NATIVE_THREAD_LIFECYCLE_HARNESS}\n{}\n{}\n{}\n",
        native_task_ledger::LEDGER_LOCK,
        native_allocation_harness::ALLOCATION_HOOK,
        native_task_ledger::LOCKED_ALLOCATIONS
    );
    let mut generated = generated
        .replacen(
            "typedef struct KuString {",
            &format!("{hooks}typedef struct KuString {{"),
            1,
        )
        .replacen(
            "int main(void) {",
            "static int fixture_original_main(void) {",
            1,
        );
    generated.push_str(C_SUPPORT);
    generated.push_str(&wrappers);
    generated.push_str(C_MAIN);
    let directory = TempDir::new("native-task-map-headers");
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
    .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().replace('\r', ""),
        "map-header-blocks-ok\n"
    );
    assert!(output.stderr.is_empty());
}

const C_SUPPORT: &str = r#"
static KuStruct___ku_http_request header_request;
static KuString header_key,header_output;
static KuValue header_copy;
static unsigned header_missing,header_lookups,header_reconciles;
static KuValue* header_lookup(KuObject* object,KuString key) {
  CHECK(object==header_request.query&&key.ptr==header_key.ptr&&key.len==header_key.len);
  header_lookups++; return header_missing ? NULL : &header_copy;
}
static uint32_t header_reconcile(void* context) {
  CHECK(context==&header_reconciles);header_reconciles++;return KU_TASK_DRIVER_OK;
}
"#;

const C_MAIN: &str = r#"
int main(void) {
  uint8_t* owner=(uint8_t*)malloc(9u);CHECK(owner);memcpy(owner,"orig\0inal",9u);
  header_key=ku_string_static((const uint8_t*)"rid",3u);
  header_request.query=ku_object_new(8u);CHECK(header_request.query);
  ku_object_set(header_request.query,header_key,ku_v_str((KuString){owner,9u,9u,KU_STRING_OWNED}));
  KuStruct___ku_http_request before_request=header_request;
  KuValue* original=ku_object_get(header_request.query,header_key);CHECK(original&&original->tag==KU_STR);
  KuValue before_value=*original;
  KuTaskDriverTicketV1 ticket={0};KuTaskControlV1 control={0};KuTaskAdapterHostV1 host={0};
  host.ticket=&ticket;host.control=&control;host.allocation_host_bytes=sizeof(host);
  host.allocation_host_abi=KU_TASK_ALLOCATION_HOST_ABI_VERSION;
  host.allocation_context=&header_reconciles;host.reconcile_charge=header_reconcile;
  KuTaskFrameClockV1 clock={0};clock.host=&host;
  for(unsigned generic=0;generic<2u;generic++) for(unsigned mode=0;mode<8u;mode++) {
    header_copy=*original;header_missing=0;header_lookups=header_reconciles=0;
    switch(mode) {
      case 0:header_copy.as.s.storage=KU_STRING_STATIC;break; /* nonzero static capacity */
      case 1:header_copy.as.s=(KuString){NULL,1u,0u,KU_STRING_STATIC};break;
      case 2:header_copy.as.s.len=10u;break;
      case 3:header_copy.as.s=(KuString){NULL,0u,1u,KU_STRING_OWNED};break;
      case 4:header_copy.as.s.storage=99u;break;
      case 5:header_missing=1;break;
      case 6:header_copy=ku_v_int(42);break;
      case 7:header_copy.as.s=(KuString){0};break;
    }
    KuValue copy_before=header_copy;FixtureLedger before=fixture_ledger();header_output=(KuString){0};
    KuTaskFrame_1 private_frame={0};KuTaskFrame_2 generic_frame={0};
    private_frame.header.running=generic_frame.header.running=1u;
    uint32_t status=generic ? header_block_2(&generic_frame,&clock,0) : header_block_1(&private_frame,&clock,0);
    uint32_t running=generic ? generic_frame.header.running : private_frame.header.running;
    CHECK(status==(mode<5u ? KU_TASK_FRAME_INVALID_STATE : KU_TASK_FRAME_READY));
    CHECK(running==(mode<5u ? 0u : 1u));
    CHECK(header_lookups==1u&&!header_reconciles);
    CHECK(fixture_ledger().calls==before.calls&&fixture_ledger().allocations==before.allocations&&fixture_ledger().bytes==before.bytes);
    CHECK(!memcmp(&header_copy,&copy_before,sizeof(header_copy)));
    CHECK(!memcmp(&header_request,&before_request,sizeof(header_request)));
    CHECK(ku_object_get(header_request.query,header_key)==original&&!memcmp(original,&before_value,sizeof(*original)));
    CHECK(!memcmp(owner,"orig\0inal",9u));
    CHECK(!header_output.ptr&&!header_output.len&&!header_output.capacity&&header_output.storage==KU_STRING_STATIC);
  }
  ku_drop_struct___ku_http_request(&header_request);
  CHECK(!fixture_ledger().allocations&&!fixture_ledger().bytes&&!fixture_ledger().overflow);
  puts("map-header-blocks-ok");return 0;
}
"#;
