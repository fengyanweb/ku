//! Fixed, generated source Task values and callback-only host operations.

use std::borrow::Cow;

use super::super::output::COutput;
use super::super::{c_ident, c_type, unsupported};
use crate::error::KuResult;
use crate::ir::task::TaskProgram;
use crate::ir::{IrLayoutTable, IrType};

fn record_name(ty: &IrType) -> Option<&str> {
    match ty {
        IrType::Result(inner) => record_name(inner),
        IrType::Named(name) if name.starts_with("__ku_task_record_") => Some(name),
        _ => None,
    }
}

fn record_field(name: &str) -> String {
    format!("record_{}", c_ident(name))
}

fn enum_name(ty: &IrType) -> Option<&str> {
    crate::ir::task::enum_name(match ty {
        IrType::Result(inner) => inner,
        ty => ty,
    })
}

// Register a distinct tagged payload only when a Task actually returns
// an optional leaf. Its value and error are moved by the existing typed
// Result operations, including active string ownership.
fn nullable_name(ty: &IrType) -> Option<&'static str> {
    let inner = match ty {
        IrType::Result(inner) => inner.as_ref(),
        ty => ty,
    };
    let IrType::Nullable(leaf) = inner else {
        return None;
    };
    match leaf.as_ref() {
        IrType::Int => Some("optional_int"),
        IrType::Str => Some("optional_str"),
        IrType::Bool => Some("optional_bool"),
        IrType::Null => Some("optional_null"),
        _ => None,
    }
}

fn row_name(ty: &IrType) -> Option<Cow<'static, str>> {
    let ty = match ty {
        IrType::Result(inner) => inner.as_ref(),
        _ => ty,
    };
    if crate::ir::task::local_layers(ty) || crate::ir::task::float_array(ty) {
        return super::super::c_type_suffix(ty).ok().map(Cow::Owned);
    }
    let IrType::Array(row) = ty else {
        return None;
    };
    let IrType::Array(leaf) = row.as_ref() else {
        return None;
    };
    match leaf.as_ref() {
        IrType::Int => Some(Cow::Borrowed("rows_int")),
        IrType::Bool => Some(Cow::Borrowed("rows_bool")),
        IrType::Str => Some(Cow::Borrowed("rows_str")),
        _ => None,
    }
}

// No fixed ABI addition: the double lives in the existing result union only
// when the program has a producer. Its kind follows all prior outcome kinds.
fn floating(ty: &IrType) -> bool {
    matches!(ty, IrType::Result(t) if **t == IrType::Float) || *ty == IrType::Float
}

pub(super) fn nominal_kind_symbol(ty: &IrType) -> Option<String> {
    if floating(ty) {
        return Some("KU_TASK_OUTCOME_KIND_FLOAT".into());
    }
    if let Some(name) = record_name(ty) {
        return Some(format!("KU_TASK_OUTCOME_KIND_{}", c_ident(name)));
    }
    if let Some(name) = nullable_name(ty)
        .map(Cow::Borrowed)
        .or_else(|| row_name(ty))
    {
        return Some(format!("KU_TASK_OUTCOME_KIND_{name}"));
    }
    enum_name(ty).map(|name| format!("KU_TASK_OUTCOME_KIND_ENUM_{}", c_ident(name)))
}

pub(super) fn field(ty: &IrType) -> KuResult<Cow<'static, str>> {
    if let Some(name) = record_name(ty) {
        return Ok(Cow::Owned(record_field(name)));
    }
    if let Some(name) = enum_name(ty) {
        return Ok(Cow::Owned(format!("enum_{}", c_ident(name))));
    }
    if let Some(name) = nullable_name(ty)
        .map(Cow::Borrowed)
        .or_else(|| row_name(ty))
    {
        return Ok(name);
    }
    let primitive = match ty {
        IrType::Result(inner) => return field(inner),
        IrType::Float => "floating",
        IrType::Int => "integer",
        IrType::Bool => "boolean",
        IrType::Null => "null_value",
        IrType::Str => "string",
        ty if crate::ir::task::http_response_type(ty) => "http_response",
        IrType::Array(inner) => match inner.as_ref() {
            IrType::Int => "integer_array",
            IrType::Bool => "boolean_array",
            IrType::Str => "string_array",
            _ => return Err(unsupported("unsupported Task array outcome type")),
        },
        _ => return Err(unsupported("unsupported Task outcome type")),
    };
    Ok(Cow::Borrowed(primitive))
}

pub(super) struct OutcomeKinds<'a> {
    results: Vec<&'a IrType>,
}

impl<'a> OutcomeKinds<'a> {
    pub(super) fn new(tasks: &'a TaskProgram) -> Self {
        let mut results = Vec::new();
        // Keep existing custom record kind numbers even when an enum-returning
        // function precedes a record-returning function.
        let declarations = tasks.functions.iter().map(|function| &function.result);
        let records = declarations.clone().filter(|ty| record_name(ty).is_some());
        let enums = declarations.clone().filter(|ty| enum_name(ty).is_some());
        let optionals = declarations
            .clone()
            .filter(|ty| nullable_name(ty).is_some());
        let doubles = declarations.clone().filter(|ty| floating(ty));
        let rows = declarations.filter(|ty| row_name(ty).is_some());
        for result in records
            .chain(enums)
            .chain(optionals)
            .chain(rows)
            .chain(doubles)
        {
            if !results.contains(&result) {
                results.push(result);
            }
        }
        Self { results }
    }

    pub(super) fn max_kind(&self) -> usize {
        8 + self.results.len()
    }

    pub(super) fn kind(&self, ty: &IrType) -> KuResult<u32> {
        if floating(ty)
            || record_name(ty).is_some()
            || enum_name(ty).is_some()
            || nullable_name(ty).is_some()
            || row_name(ty).is_some()
        {
            let index = self
                .results
                .iter()
                .position(|result| *result == ty)
                .ok_or_else(|| unsupported("Task nominal outcome has no registered kind"))?;
            return u32::try_from(index + 9)
                .map_err(|_| unsupported("too many Task nominal outcome kinds"));
        }
        primitive_kind(ty)
    }

    fn emit(&self, out: &mut COutput, layouts: &IrLayoutTable) -> KuResult<()> {
        if self.results.is_empty() {
            out.push_str(
                &HOST_ABI
                    .replace("@RECORD_OUTCOME_UNION@", "")
                    .replace("@RECORD_OUTCOME_EMPTY@", "")
                    .replace("@RECORD_OUTCOME_DROP@", "")
                    .replace("@RECORD_OUTCOME_FAILURE@", "")
                    .replace("@RECORD_OUTCOME_LAYOUT@", ""),
            );
            return out.check();
        }
        let mut members = String::new();
        let mut empty = String::new();
        let mut drop = String::new();
        let mut failure = String::new();
        // Option<str> may also exceed the fixed scalar outcome size.
        let has_records = self
            .results
            .iter()
            .any(|ty| record_name(ty).is_some() || nullable_name(ty).is_some());
        if has_records {
            out.push_str("#define KU_TASK_RECORD_OUTCOMES 1\n");
        }
        if self
            .results
            .iter()
            .any(|ty| crate::ir::task::string_enum_value(layouts, ty))
        {
            out.push_str(STRING_ENUM_OUTCOME);
        }
        for result in &self.results {
            out.check()?;
            let IrType::Result(inner) = result else {
                return Err(unsupported("Task nominal outcome must be a Result"));
            };
            let field = field(result)?;
            let c_ty = c_type(result)?;
            let suffix = super::super::c_type_suffix(inner)?;
            let kind = self.kind(result)?;
            let kind_symbol = nominal_kind_symbol(result)
                .ok_or_else(|| unsupported("Task nominal outcome has no kind symbol"))?;
            out.push_str(&format!("enum {{ {kind_symbol}={kind}u }};\n"));
            if let Some(variant) = crate::ir::task::enum_str_layout(layouts, inner) {
                emit_string_enum_moves(out, variant, &c_ty, &suffix);
                let place = format!("output->value.{field}");
                let empty_value = string_enum_empty_value(variant, &place)?;
                members.push_str(&format!("          KuTaskStringEnumOutcomeV1 {field};\n"));
                empty.push_str(&format!("    case {kind_symbol}: if ({place}.ok || !({empty_value})) return 0; error=&{place}.error; break;\n"));
                drop.push_str(&format!("    case {kind_symbol}: if ({place}.ok) {{ if ({place}.tag=={}) ku_string_drop(&{place}.value); }} else ku_error_drop(&{place}.error); break;\n", variant.tag));
                failure.push_str(&format!("      case {kind_symbol}: {place}=(KuTaskStringEnumOutcomeV1){{.error=error}}; break;\n"));
                continue;
            }
            if enum_name(result).is_some() {
                out.push_str(&format!(
                    "typedef char KuTaskEnumOutcomeFits_{suffix}[\n  sizeof({c_ty}) <= sizeof(KuResult_str)\n  && KU_TASK_FRAME_ALIGNOF({c_ty}) <= KU_TASK_FRAME_ALIGNOF(KuResult_str) ? 1 : -1];\n"
                ));
            }
            members.push_str(&format!("          {c_ty} {field};\n"));
            let payload_empty =
                empty_expr(layouts, inner, &format!("output->value.{field}.value"))?;
            empty.push_str(&format!("    case {kind_symbol}: if (output->value.{field}.ok || !({payload_empty})) return 0; error=&output->value.{field}.error; break;\n"));
            drop.push_str(&format!(
                "    case {kind_symbol}: ku_result_drop_{suffix}(&output->value.{field}); break;\n"
            ));
            failure.push_str(&format!(
                "      case {kind_symbol}: output->value.{field}.error=error; break;\n"
            ));
        }
        out.push_str(
            &HOST_ABI
                .replace("@RECORD_OUTCOME_UNION@", &members)
                .replace("@RECORD_OUTCOME_EMPTY@", &empty)
                .replace("@RECORD_OUTCOME_DROP@", &drop)
                .replace("@RECORD_OUTCOME_FAILURE@", &failure)
                .replace(
                    "@RECORD_OUTCOME_LAYOUT@",
                    if has_records {
                        " && !defined(KU_TASK_RECORD_OUTCOMES)"
                    } else {
                        ""
                    },
                ),
        );
        out.check()
    }
}

const STRING_ENUM_OUTCOME: &str = r#"
/* Use the string outcome offsets without accessing the padding of another type. */
typedef struct KuTaskStringEnumOutcomeV1 {
  bool ok;
  int32_t tag;
  KuString value;
  KuError error;
} KuTaskStringEnumOutcomeV1;
typedef char KuTaskStringEnumOutcomeLayoutV1[
  sizeof(KuTaskStringEnumOutcomeV1)==sizeof(KuResult_str)
  && KU_TASK_FRAME_ALIGNOF(KuTaskStringEnumOutcomeV1)==KU_TASK_FRAME_ALIGNOF(KuResult_str)
  && offsetof(KuTaskStringEnumOutcomeV1,ok)==offsetof(KuResult_str,ok)
  && offsetof(KuTaskStringEnumOutcomeV1,value)==offsetof(KuResult_str,value)
  && offsetof(KuTaskStringEnumOutcomeV1,error)==offsetof(KuResult_str,error) ? 1 : -1];
static uint32_t ku_task_adapter_string_charge(KuString value, size_t* charge);
static int ku_task_adapter_string_overlaps(KuString value, const void* pointer, size_t bytes);
"#;

fn emit_string_enum_moves(
    out: &mut COutput,
    variant: &crate::ir::IrVariantLayout,
    result: &str,
    suffix: &str,
) {
    let tag = variant.tag;
    let field = format!(
        "value.payload.{}.{}",
        c_ident(&variant.name),
        c_ident(&variant.fields[0].name)
    );
    out.push_str(&format!(
        r#"
static KuTaskStringEnumOutcomeV1 ku_task_pack_{suffix}({result}* source) {{
  KuTaskStringEnumOutcomeV1 packed={{0}};
  if (source->ok) {{
    packed.ok=true; packed.tag=source->value.tag;
    if (packed.tag=={tag}) packed.value=ku_string_move(&source->{field});
  }} else packed.error=ku_error_move(&source->error);
  *source=({result}){{0}};
  return packed;
}}
static {result} ku_task_unpack_{suffix}(KuTaskStringEnumOutcomeV1* source) {{
  {result} unpacked={{0}};
  if (source->ok) {{
    unpacked.ok=true; unpacked.value.tag=source->tag;
    if (source->tag=={tag}) unpacked.{field}=ku_string_move(&source->value);
  }} else unpacked.error=ku_error_move(&source->error);
  *source=(KuTaskStringEnumOutcomeV1){{0}};
  return unpacked;
}}
"#
    ));
}

fn string_enum_empty_value(variant: &crate::ir::IrVariantLayout, place: &str) -> KuResult<String> {
    if variant.tag == 0 {
        let field =
            super::super::task::empty_value_expr(&IrType::Str, &format!("({place}).value"))?;
        return Ok(format!("({place}).tag == 0 && ({field})"));
    }
    Ok(format!("({place}).tag == 0"))
}

pub(super) fn compact_enum_empty_result(
    variant: &crate::ir::IrVariantLayout,
    place: &str,
) -> KuResult<String> {
    let field = string_enum_empty_value(variant, place)?;
    let error = super::super::task::empty_value_expr(
        &IrType::Named("__ku_error_type".into()),
        &format!("({place}).error"),
    )?;
    Ok(format!("!({place}).ok && ({field}) && ({error})"))
}

pub(super) fn empty_expr(layouts: &IrLayoutTable, ty: &IrType, place: &str) -> KuResult<String> {
    let payload = match ty {
        IrType::Result(inner) => inner,
        ty => ty,
    };
    if record_name(ty).is_some()
        || nullable_name(ty).is_some()
        || crate::ir::task::enum_int_layout(layouts, payload).is_some()
        || crate::ir::task::enum_str_layout(layouts, payload).is_some()
    {
        return typed_empty_expr(layouts, ty, place, 0, &mut 64);
    }
    super::super::task::empty_value_expr(ty, place)
}

// Test fields rather than padding. A nullable field may use its null form or
// the all-zero form emitted for a vacant typed output object.
fn typed_empty_expr(
    layouts: &IrLayoutTable,
    ty: &IrType,
    place: &str,
    depth: usize,
    remaining_fields: &mut usize,
) -> KuResult<String> {
    if depth > 24 {
        return Err(unsupported("Task record outcome layout is too deep"));
    }
    if let Some(variant) = crate::ir::task::enum_str_layout(layouts, ty) {
        if variant.tag != 0 {
            return Ok(format!("({place}).tag == 0"));
        }
        let member = format!(
            "({place}).payload.{}.{}",
            c_ident(&variant.name),
            c_ident(&variant.fields[0].name)
        );
        let field = super::super::task::empty_value_expr(&IrType::Str, &member)?;
        return Ok(format!("({place}).tag == 0 && ({field})"));
    }
    if let Some(variant) = crate::ir::task::enum_int_layout(layouts, ty) {
        // The zero tag chooses the only active storage in a vacant enum.
        // A unit alternative has no field that needs inspection.
        if variant.tag != 0 {
            return Ok(format!("({place}).tag == 0"));
        }
        return Ok(format!(
            "({place}).tag == 0 && ({place}).payload.{}.{} == 0",
            c_ident(&variant.name),
            c_ident(&variant.fields[0].name),
        ));
    }
    let mut child = |ty: &IrType, field: &str| {
        typed_empty_expr(
            layouts,
            ty,
            &format!("({place}).{field}"),
            depth + 1,
            remaining_fields,
        )
    };
    match ty {
        IrType::Result(inner) => {
            let error = IrType::Named("__ku_error_type".into());
            Ok(format!(
                "!({place}).ok && ({}) && ({})",
                child(inner, "value")?,
                child(&error, "error")?
            ))
        }
        IrType::Nullable(inner) => Ok(format!("({place}).is_null || ({})", child(inner, "value")?)),
        IrType::Named(name) if record_name(ty).is_some() => {
            let layout = layouts
                .structs
                .iter()
                .find(|layout| layout.name == *name)
                .ok_or_else(|| unsupported("Task record outcome layout is missing"))?;
            let mut fields = Vec::new();
            for field in &layout.fields {
                *remaining_fields = remaining_fields.checked_sub(1).ok_or_else(|| {
                    unsupported("Task record outcome has too many transitive fields")
                })?;
                let expr = typed_empty_expr(
                    layouts,
                    &field.ty,
                    &format!("({place}).{}", c_ident(&field.name)),
                    depth + 1,
                    remaining_fields,
                )?;
                fields.push(format!("({expr})"));
            }
            Ok(if fields.is_empty() {
                "1".into()
            } else {
                fields.join(" && ")
            })
        }
        _ => super::super::task::empty_value_expr(ty, place),
    }
}

fn primitive_kind(ty: &IrType) -> KuResult<u32> {
    match ty {
        IrType::Result(inner) => primitive_kind(inner),
        IrType::Int => Ok(1),
        IrType::Bool => Ok(2),
        IrType::Null => Ok(3),
        IrType::Str => Ok(4),
        ty if crate::ir::task::http_response_type(ty) => Ok(8),
        IrType::Array(inner) => match inner.as_ref() {
            IrType::Int => Ok(5),
            IrType::Bool => Ok(6),
            IrType::Str => Ok(7),
            _ => Err(unsupported("unsupported Task array outcome type")),
        },
        _ => Err(unsupported("unsupported Task outcome type")),
    }
}
pub(super) fn emit(
    out: &mut COutput,
    tasks: &TaskProgram,
    layouts: &IrLayoutTable,
) -> KuResult<()> {
    out.check()?;
    if tasks.functions.iter().any(|function| function.slots.iter().any(|slot| matches!(&slot.ty,crate::ir::task::TaskSlotType::Value {ty,..} if crate::ir::task::pg_capture_type(ty)))) {
        out.push_str(PG_CAPTURE);
    }
    if tasks.functions.iter().any(|function|crate::ir::task::http_type(&function.result)
        || function.slots.iter().any(|slot|matches!(&slot.ty,crate::ir::task::TaskSlotType::Value{ty,..} if crate::ir::task::http_type(ty)))) {
        out.push_str("#define KU_TASK_HTTP_TYPES 1\n");
    }
    OutcomeKinds::new(tasks).emit(out, layouts)?;
    if tasks.functions.iter().any(|function|crate::ir::task::http_type(&function.result)
        || function.slots.iter().any(|slot|matches!(&slot.ty,crate::ir::task::TaskSlotType::Value{ty,..} if crate::ir::task::http_type(ty)))) {
        out.push_str(include_str!("c_task_http_headers.c"));
    }
    if super::super::task::uses_blocking_io(tasks) {
        out.push_str(BLOCKING_HOST);
    }
    if tasks.functions.iter().any(|function| function.slots.iter().any(|slot| matches!(&slot.ty, crate::ir::task::TaskSlotType::Value { ty, .. } if crate::ir::task::local_bytes_type(ty)))) {
        out.push_str(BYTES_HOST);
    }
    if super::super::task::uses_blocking_net(tasks) {
        out.push_str(NET_HOST);
    }
    if super::super::task::uses_postgres(tasks) {
        out.push_str(PG_HOST);
    }
    if super::super::task::uses_json(tasks) {
        out.push_str(JSON_HOST);
        out.push_str(include_str!("c_task_json.c"));
    }
    for function in &tasks.functions {
        out.check()?;
        for (entry, context) in [
            ("start_value", "KuTaskDriverV1* driver"),
            ("start_hosted", "const KuTaskAdapterHostV1* host"),
        ] {
            out.push_str(&format!(
                "static uint32_t ku_task_{}_{entry}({context}",
                function.id.0
            ));
            for (index, parameter) in function.parameters.iter().enumerate() {
                out.push_str(&format!(
                    ", {}* arg_{index}",
                    super::parameter_c_type(&function.slots[parameter.0].ty)?
                ));
            }
            out.push_str(", KuTaskValueV1* output);\n");
        }
    }
    out.check()
}

const HOST_ABI: &str = r#"
/* Source Task headers are unique owners; no copied live raw headers. Outcome
 * metadata is moved under the same payload claim as the Result itself. */
enum { KU_TASK_VALUE_EMPTY=0u, KU_TASK_VALUE_LIVE=1u, KU_TASK_VALUE_INLINE_FAILED=2u,
       KU_TASK_EXIT_USER_RESULT=1u, KU_TASK_EXIT_RUNTIME_FAILURE=2u };
typedef struct KuTaskValueV1 {
  uint32_t tag, result_kind;
  uint64_t function_id;
  KuTaskControlOwnerV1 owner;
  KuTaskDriverTicketV1 ticket;
  uint32_t rejection_code;
} KuTaskValueV1;
typedef struct KuTaskAdapterOutcomeV1 {
  uint32_t result_kind, exit_class, has_cleanup_deadline;
  uint64_t cleanup_deadline;
  union { KuResult_int integer; KuResult_bool boolean;
          KuResult_null null_value; KuResult_str string;
          KuResult_array_int integer_array; KuResult_array_bool boolean_array;
          KuResult_array_str string_array;
#if defined(KU_TASK_HTTP_TYPES)
          KuResult_struct___ku_http_response http_response;
#endif
@RECORD_OUTCOME_UNION@          } value;
} KuTaskAdapterOutcomeV1;
/* Appended kind 5--7 members must preserve the original kind 1--4 layout.
 * These compile-time assertions apply to the C target's actual ABI. */
typedef struct KuTaskAdapterOutcomeLegacyV1 {
  uint32_t result_kind, exit_class, has_cleanup_deadline;
  uint64_t cleanup_deadline;
  union { KuResult_int integer; KuResult_bool boolean;
          KuResult_null null_value; KuResult_str string; } value;
} KuTaskAdapterOutcomeLegacyV1;
#if !defined(KU_TASK_HTTP_TYPES)@RECORD_OUTCOME_LAYOUT@
typedef char KuTaskOutcomeSizeUnchangedV1[
  sizeof(KuTaskAdapterOutcomeV1)==sizeof(KuTaskAdapterOutcomeLegacyV1) ? 1 : -1];
typedef char KuTaskOutcomeAlignmentUnchangedV1[
  KU_TASK_FRAME_ALIGNOF(KuTaskAdapterOutcomeV1)==KU_TASK_FRAME_ALIGNOF(KuTaskAdapterOutcomeLegacyV1) ? 1 : -1];
#endif
typedef char KuTaskOutcomeOffsetsUnchangedV1[
  offsetof(KuTaskAdapterOutcomeV1,result_kind)==offsetof(KuTaskAdapterOutcomeLegacyV1,result_kind)
  && offsetof(KuTaskAdapterOutcomeV1,exit_class)==offsetof(KuTaskAdapterOutcomeLegacyV1,exit_class)
  && offsetof(KuTaskAdapterOutcomeV1,has_cleanup_deadline)==offsetof(KuTaskAdapterOutcomeLegacyV1,has_cleanup_deadline)
  && offsetof(KuTaskAdapterOutcomeV1,cleanup_deadline)==offsetof(KuTaskAdapterOutcomeLegacyV1,cleanup_deadline)
  && offsetof(KuTaskAdapterOutcomeV1,value)==offsetof(KuTaskAdapterOutcomeLegacyV1,value) ? 1 : -1];
typedef struct KuTaskAdapterTakeRequestV1 {
  KuTaskAdapterOutcomeV1* outcome;
  const KuTaskDriverTicketV1* parent;
  /* Internal HTTP bridge retains payload bytes as a driver scratch receipt
   * until response ownership returns to its HTTP buffer ledger. */
  size_t retained_bytes;
  uint32_t retain_payload_charge;
} KuTaskAdapterTakeRequestV1;
typedef struct KuTaskAdapterHostV1 {
  const KuTaskDriverTicketV1* ticket;
  KuTaskControlV1* control;
  KuTaskDriverWaitTokenV1* wait;
  size_t minimum_charge; /* Generated sizeof(parent instance), not user input. */
  KuTaskDriverTimerTokenV1* timer;
  /* Private generated-host extension. All code is emitted together; a caller
   * using only older operations may leave these tail fields zero. Allocation
   * operations require the current extension size and version explicitly. */
  size_t allocation_host_bytes;
  uint32_t allocation_host_abi;
  void* allocation_context;
  uint32_t (*reconcile_charge)(void*);
  KuTaskBlockingTokenV1* blocking;
#if defined(KU_TASK_OUTBOUND_HTTP)
  uint64_t request_deadline; /* Immutable inherited HTTP D, never a slice quantum. */
#endif
} KuTaskAdapterHostV1;
#if defined(KU_TASK_OUTBOUND_HTTP)
static KU_THREAD_LOCAL uint64_t ku_task_http_entry_deadline;
#define KU_TASK_HTTP_HOST_INIT(instance) , (instance)->request_deadline
#else
#define KU_TASK_HTTP_HOST_INIT(instance)
#endif
#define KU_TASK_ALLOCATION_HOST_ABI_VERSION 1u
enum { KU_TASK_HOST_ALLOCATION_FAILED = 98u };
/* Zero is a valid function ID. Initialization lives in the owner's bitmap. */
static uint32_t ku_task_callable_move(uint32_t* source) {
  uint32_t moved=*source; *source=0; return moved;
}
static uint32_t ku_task_host_clone_string(KuTaskAdapterHostV1* host,
    KuString source, KuString* output) {
  if (!host || !output || host->allocation_host_bytes!=sizeof(*host)
      || host->allocation_host_abi!=KU_TASK_ALLOCATION_HOST_ABI_VERSION
      || !host->allocation_context || !host->reconcile_charge
      || !host->ticket || !host->control) return KU_TASK_DRIVER_INVALID_ARGUMENT;
  if (source.storage==KU_STRING_STATIC) {
    if (source.capacity || (source.len && !source.ptr)) return KU_TASK_DRIVER_INVALID_ARGUMENT;
    *output=source; return KU_TASK_DRIVER_OK;
  }
  if (source.storage!=KU_STRING_OWNED || source.len>source.capacity
      || (!source.ptr && (source.len || source.capacity))) return KU_TASK_DRIVER_INVALID_ARGUMENT;
  if (!source.ptr) { *output=(KuString){0}; return KU_TASK_DRIVER_OK; }
  uint32_t status=host->reconcile_charge(host->allocation_context);
  if (status!=KU_TASK_DRIVER_OK) return status;
  size_t capacity=source.len ? source.len : 1;
  status=ku_task_driver_grow_charge(host->ticket,capacity);
  if (status!=KU_TASK_DRIVER_OK) return status;
  uint8_t* bytes=(uint8_t*)malloc(capacity);
  if (!bytes) {
    status=host->reconcile_charge(host->allocation_context);
    return status==KU_TASK_DRIVER_OK ? KU_TASK_HOST_ALLOCATION_FAILED : status;
  }
  if (source.len) memcpy(bytes,source.ptr,source.len);
  *output=(KuString){bytes,source.len,capacity,KU_STRING_OWNED};
  return KU_TASK_DRIVER_OK;
}
/* Both operands are already completed stable frame owners. Do not consume
 * either header or publish the result before its allocation is complete. */
static uint32_t ku_task_host_concat_string(KuTaskAdapterHostV1* host,
    KuString left, KuString right, KuString* output) {
  if (!host || !output || host->allocation_host_bytes!=sizeof(*host)
      || host->allocation_host_abi!=KU_TASK_ALLOCATION_HOST_ABI_VERSION
      || !host->allocation_context || !host->reconcile_charge
      || !host->ticket || !host->control) return KU_TASK_DRIVER_INVALID_ARGUMENT;
  KuString inputs[2]={left,right};
  for (size_t i=0;i<2u;i++) {
    KuString source=inputs[i];
    if (source.storage==KU_STRING_STATIC) {
      if (source.capacity || (source.len && !source.ptr)) return KU_TASK_DRIVER_INVALID_ARGUMENT;
    } else if (source.storage!=KU_STRING_OWNED || source.len>source.capacity
        || (!source.ptr && (source.len || source.capacity))) return KU_TASK_DRIVER_INVALID_ARGUMENT;
  }
  if (right.len>SIZE_MAX-left.len) return KU_TASK_DRIVER_LIMIT;
  size_t length=left.len+right.len,capacity=length ? length : 1u;
  uint32_t status=host->reconcile_charge(host->allocation_context);
  if (status!=KU_TASK_DRIVER_OK) return status;
  status=ku_task_driver_grow_charge(host->ticket,capacity);
  if (status!=KU_TASK_DRIVER_OK) return status;
  uint8_t* bytes=(uint8_t*)malloc(capacity);
  if (!bytes) {
    status=host->reconcile_charge(host->allocation_context);
    return status==KU_TASK_DRIVER_OK ? KU_TASK_HOST_ALLOCATION_FAILED : status;
  }
  if (left.len) memcpy(bytes,left.ptr,left.len);
  if (right.len) memcpy(bytes+left.len,right.ptr,right.len);
  *output=(KuString){bytes,length,capacity,KU_STRING_OWNED};
  return KU_TASK_DRIVER_OK;
}
/* Flat local arrays share the existing typed vector ABI. The caller registers
 * the returned vector in its persistent slot before cloning any string leaf. */
static uint32_t ku_task_host_allocate_array(KuTaskAdapterHostV1* host,
    size_t count, size_t element_bytes, void** output) {
  if (!host || !output || !element_bytes || count>10000u
      || host->allocation_host_bytes!=sizeof(*host)
      || host->allocation_host_abi!=KU_TASK_ALLOCATION_HOST_ABI_VERSION
      || !host->allocation_context || !host->reconcile_charge
      || !host->ticket || !host->control) return KU_TASK_DRIVER_INVALID_ARGUMENT;
  *output=NULL;
  if (!count) return KU_TASK_DRIVER_OK;
  if (count>SIZE_MAX/element_bytes) return KU_TASK_DRIVER_LIMIT;
  uint32_t status=host->reconcile_charge(host->allocation_context);
  if (status!=KU_TASK_DRIVER_OK) return status;
  size_t bytes=count*element_bytes;
  status=ku_task_driver_grow_charge(host->ticket,bytes);
  if (status!=KU_TASK_DRIVER_OK) return status;
  void* data=malloc(bytes);
  if (!data) {
    status=host->reconcile_charge(host->allocation_context);
    return status==KU_TASK_DRIVER_OK ? KU_TASK_HOST_ALLOCATION_FAILED : status;
  }
  memset(data,0,bytes); *output=data; return KU_TASK_DRIVER_OK;
}
static void ku_task_adapter_fault(KuTaskDriverV1* driver, int clock_fault);
enum { KU_TASK_HOST_TIMER_OVERFLOW = 97u };
/* One fixed registration is owned by the executing instance. A pending poll
 * reads its token, so neither the argument nor absolute deadline is renewed. */
static uint32_t ku_task_host_timer(KuTaskAdapterHostV1* host, int64_t millis,
    KuResult_null* output) {
  if (!host || !host->ticket || !host->control || !host->timer || !output)
    return KU_TASK_CONTROL_INVALID_ARGUMENT;
  if (ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE)
    return KU_TASK_CONTROL_PENDING;
  uint32_t status;
  if (host->timer->driver) {
    status=ku_task_driver_timer_read(host->timer);
  } else {
    if (millis<0) {
      *output=(KuResult_null){false,0,ku_error_make(
        ku_string_static((const uint8_t*)"time",4),
        ku_string_static((const uint8_t*)"invalid_duration",16),
        ku_string_static((const uint8_t*)"duration must be >= 0",21))};
      return KU_TASK_CONTROL_OK;
    }
    uint64_t now=ku_task_driver_now_ms();
    if (now==UINT64_MAX) {
      ku_task_adapter_fault(host->ticket->driver,1);
      return KU_TASK_CONTROL_INVALID_STATE;
    }
    if ((uint64_t)millis>=UINT64_MAX-now) return KU_TASK_HOST_TIMER_OVERFLOW;
    status=ku_task_driver_timer_arm(host->ticket,now+(uint64_t)millis,host->timer);
  }
  if (status==KU_TASK_DRIVER_PENDING) {
    if (ku_task_driver_set_intent(host->ticket,KU_TASK_DRIVER_WAIT)!=KU_TASK_DRIVER_OK)
      return KU_TASK_CONTROL_INVALID_STATE;
    return KU_TASK_CONTROL_PENDING;
  }
  if (status==KU_TASK_DRIVER_WAIT_ABORTED) return KU_TASK_CONTROL_PENDING;
  if (status!=KU_TASK_DRIVER_WAIT_READY) return KU_TASK_CONTROL_INVALID_STATE;
  if (ku_task_driver_timer_detach(host->timer)!=KU_TASK_DRIVER_OK)
    return KU_TASK_CONTROL_INVALID_STATE;
  *output=(KuResult_null){true,0,{0}};
  return KU_TASK_CONTROL_OK;
}
static uint32_t ku_task_value_check(KuTaskValueV1* value);
static void ku_task_adapter_fault(KuTaskDriverV1* driver, int clock_fault);
static int ku_task_outcome_empty_string(KuString value) {
  return !value.ptr && !value.len && !value.capacity && !value.storage;
}
static int ku_task_outcome_empty(KuTaskAdapterOutcomeV1* output, uint32_t kind) {
  if (output->result_kind || output->exit_class || output->has_cleanup_deadline || output->cleanup_deadline) return 0;
  KuError* error;
  switch(kind) {
    case 1: if (output->value.integer.ok || output->value.integer.value) return 0; error=&output->value.integer.error; break;
    case 2: if (output->value.boolean.ok || output->value.boolean.value) return 0; error=&output->value.boolean.error; break;
    case 3: if (output->value.null_value.ok || output->value.null_value.value) return 0; error=&output->value.null_value.error; break;
    case 4: if (output->value.string.ok || !ku_task_outcome_empty_string(output->value.string.value)) return 0; error=&output->value.string.error; break;
    case 5: if (output->value.integer_array.ok || output->value.integer_array.value.data || output->value.integer_array.value.len || output->value.integer_array.value.capacity) return 0; error=&output->value.integer_array.error; break;
    case 6: if (output->value.boolean_array.ok || output->value.boolean_array.value.data || output->value.boolean_array.value.len || output->value.boolean_array.value.capacity) return 0; error=&output->value.boolean_array.error; break;
    case 7: if (output->value.string_array.ok || output->value.string_array.value.data || output->value.string_array.value.len || output->value.string_array.value.capacity) return 0; error=&output->value.string_array.error; break;
#if defined(KU_TASK_HTTP_TYPES)
    case 8: if (output->value.http_response.ok || output->value.http_response.value.status
        || KU_HTTP_RESPONSE_MAP(output->value.http_response.value)
        || !ku_task_outcome_empty_string(output->value.http_response.value.content_type)
        || !ku_task_outcome_empty_string(output->value.http_response.value.body)
        || !ku_task_outcome_empty_string(output->value.http_response.value.location)) return 0;
      error=&output->value.http_response.error; break;
#endif
@RECORD_OUTCOME_EMPTY@    default: return 0;
  }
  return ku_task_outcome_empty_string(error->domain) && ku_task_outcome_empty_string(error->code) && ku_task_outcome_empty_string(error->message);
}
static void ku_task_outcome_drop(KuTaskAdapterOutcomeV1* output) {
  switch(output->result_kind) {
    case 1: ku_result_drop_int(&output->value.integer); break;
    case 2: ku_result_drop_bool(&output->value.boolean); break;
    case 3: ku_result_drop_null(&output->value.null_value); break;
    case 4: ku_result_drop_str(&output->value.string); break;
    case 5: ku_result_drop_array_int(&output->value.integer_array); break;
    case 6: ku_result_drop_array_bool(&output->value.boolean_array); break;
    case 7: ku_result_drop_array_str(&output->value.string_array); break;
#if defined(KU_TASK_HTTP_TYPES)
    case 8: ku_result_drop_struct___ku_http_response(&output->value.http_response); break;
#endif
@RECORD_OUTCOME_DROP@    default: break;
  }
  *output=(KuTaskAdapterOutcomeV1){0};
}
static KuError ku_task_value_error(uint32_t code) {
  const char* name = code == KU_TASK_DRIVER_CLOSED ? "runtime_stopped"
      : code == 48u ? "out_of_memory" : "too_many_tasks";
  const char* message = code == KU_TASK_DRIVER_CLOSED ? "task runtime is closing"
      : code == 48u ? "task allocation failed" : "task admission limit exceeded";
  return ku_error_make(ku_string_static((const uint8_t*)"task",4),
      ku_string_static((const uint8_t*)name,strlen(name)),
      ku_string_static((const uint8_t*)message,strlen(message)));
}
static uint32_t ku_task_value_move(KuTaskValueV1* output, KuTaskValueV1* source) {
  if (!ku_task_frame_storage_valid(output,sizeof(*output),sizeof(*output),KU_TASK_FRAME_ALIGNOF(KuTaskValueV1))
      || !ku_task_frame_storage_valid(source,sizeof(*source),sizeof(*source),KU_TASK_FRAME_ALIGNOF(KuTaskValueV1))
      || ku_task_frame_ranges_overlap(output,sizeof(*output),source,sizeof(*source))) return KU_TASK_DRIVER_INVALID_ARGUMENT;
  if (output->tag || output->owner.lease.control || output->ticket.driver) return KU_TASK_DRIVER_INVALID_STATE;
  uint32_t status=ku_task_value_check(source);
  if (status != KU_TASK_DRIVER_OK) return status;
  *output=*source; *source=(KuTaskValueV1){0};
  return KU_TASK_DRIVER_OK;
}
static uint32_t ku_task_value_drop(KuTaskValueV1* value, uint64_t deadline) {
  uint32_t checked=ku_task_value_check(value);
  if (checked != KU_TASK_DRIVER_OK) return checked;
  if (value->tag==KU_TASK_VALUE_INLINE_FAILED) { *value=(KuTaskValueV1){0}; return KU_TASK_DRIVER_OK; }
  checked=ku_task_driver_owner_drop(&value->ticket,&value->owner,deadline);
  if (checked==KU_TASK_DRIVER_OK) *value=(KuTaskValueV1){0};
  return checked;
}
static uint32_t ku_task_value_take(KuTaskValueV1* value,
    const KuTaskDriverTicketV1* parent, KuTaskAdapterOutcomeV1* output) {
  uint32_t checked=ku_task_value_check(value);
  if (checked!=KU_TASK_DRIVER_OK) return checked;
  if (!ku_task_frame_storage_valid(output,sizeof(*output),sizeof(*output),KU_TASK_FRAME_ALIGNOF(KuTaskAdapterOutcomeV1))
      || ku_task_frame_ranges_overlap(value,sizeof(*value),output,sizeof(*output))) return KU_TASK_DRIVER_INVALID_ARGUMENT;
  if (value->tag==KU_TASK_VALUE_INLINE_FAILED) {
    if (!ku_task_outcome_empty(output,value->result_kind)) return KU_TASK_DRIVER_INVALID_ARGUMENT;
    KuError error=ku_task_value_error(value->rejection_code);
    output->result_kind=value->result_kind; output->exit_class=KU_TASK_EXIT_USER_RESULT;
    switch(value->result_kind) {
      case 1: output->value.integer.error=error; break;
      case 2: output->value.boolean.error=error; break;
      case 3: output->value.null_value.error=error; break;
      case 4: output->value.string.error=error; break;
      case 5: output->value.integer_array.error=error; break;
      case 6: output->value.boolean_array.error=error; break;
      case 7: output->value.string_array.error=error; break;
#if defined(KU_TASK_HTTP_TYPES)
      case 8: output->value.http_response.error=error; break;
#endif
@RECORD_OUTCOME_FAILURE@      default: return KU_TASK_DRIVER_INVALID_ARGUMENT;
    }
    *value=(KuTaskValueV1){0}; return KU_TASK_DRIVER_OK;
  }
  KuTaskAdapterTakeRequestV1 request={output,parent};
  return ku_task_driver_take_result(&value->ticket,&value->owner.lease,&request);
}
static uint64_t ku_task_host_deadline(KuTaskAdapterHostV1* host, uint64_t inherited, int create) {
  uint64_t deadline=inherited;
  if (create && deadline==UINT64_MAX) {
    uint64_t now=ku_task_driver_now_ms();
    if (now==UINT64_MAX) { ku_task_adapter_fault(host->ticket->driver,1); deadline=0; }
    else deadline=now>UINT64_MAX-1001u ? UINT64_MAX-1u : now+1000u;
  }
  size_t phase=ku_task_control_atomic_load(&host->control->phase);
  if (ku_task_control_is_requested(phase) || phase==KU_TASK_CONTROL_CANCELLED || phase==KU_TASK_CONTROL_TIMED_OUT)
    deadline=ku_task_driver_min(deadline,ku_task_control_cleanup_deadline(host->control));
  KuTaskDriverV1* driver=host->ticket->driver;
  if (!ku_task_driver_lock(driver)) {
    if (driver->closing) deadline=ku_task_driver_min(deadline,driver->shutdown_deadline);
    ku_task_driver_unlock(driver);
  } else { ku_task_adapter_fault(driver,0); deadline=0; }
  return deadline;
}
static uint32_t ku_task_host_await(KuTaskAdapterHostV1* host, KuTaskValueV1* value,
    KuTaskAdapterOutcomeV1* output) {
  if (host->wait->driver) {
    KuTaskDriverWaitSnapshotV1 snapshot={0};
    uint32_t read=ku_task_driver_wait_read(host->wait,&snapshot);
    if (read!=KU_TASK_DRIVER_OK) return read;
    if (snapshot.state==KU_TASK_DRIVER_WAIT_ARMED) {
      if (ku_task_driver_set_intent(host->ticket,KU_TASK_DRIVER_WAIT)!=KU_TASK_DRIVER_OK) return KU_TASK_DRIVER_INTERNAL;
      return KU_TASK_CONTROL_PENDING;
    }
    read=ku_task_driver_wait_detach(host->wait);
    if (read!=KU_TASK_DRIVER_OK) return read;
    if (snapshot.outcome!=KU_TASK_DRIVER_WAIT_READY && snapshot.outcome!=KU_TASK_DRIVER_WAIT_ABORTED)
      return snapshot.outcome;
  }
  if (ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE) return KU_TASK_CONTROL_PENDING;
  uint32_t result=ku_task_value_take(value,host->ticket,output);
  if (result==KU_TASK_CONTROL_PENDING) {
    result=ku_task_driver_wait_arm(host->ticket,&value->ticket,&value->owner.lease,host->wait);
    if (result==KU_TASK_DRIVER_WAIT_READY) result=ku_task_value_take(value,host->ticket,output);
    else if (result==KU_TASK_DRIVER_PENDING) return KU_TASK_CONTROL_PENDING;
    else if (result==KU_TASK_DRIVER_WAIT_ABORTED) return KU_TASK_CONTROL_PENDING;
  }
  if (result==KU_TASK_CONTROL_CANCELLED || result==KU_TASK_CONTROL_TIMED_OUT) {
    uint64_t deadline=ku_task_control_cleanup_deadline(value->owner.lease.control);
    uint32_t requested=ku_task_driver_cancel_bound(host->ticket,result,deadline);
    if (requested!=KU_TASK_CONTROL_OK && requested!=KU_TASK_CONTROL_PENDING) return requested;
    return KU_TASK_CONTROL_PENDING;
  }
  if (result==KU_TASK_CONTROL_OK && value->tag==KU_TASK_VALUE_LIVE) {
    uint32_t dropped=ku_task_value_drop(value,ku_task_host_deadline(host,UINT64_MAX,0));
    if (dropped!=KU_TASK_DRIVER_OK) { ku_task_outcome_drop(output); return dropped; }
  }
  return result;
}
"#;

const BLOCKING_HOST: &str = r#"
#if KU_TASK_BLOCKING_FILES
static uint32_t ku_task_host_blocking_write(KuTaskAdapterHostV1* host,
    KuString path, KuString content, KuResult_null* output) {
  if (!host || !host->ticket || !host->control || !host->blocking || !output
      || host->allocation_host_bytes!=sizeof(*host)
      || host->allocation_host_abi!=KU_TASK_ALLOCATION_HOST_ABI_VERSION
      || !host->allocation_context || !host->reconcile_charge)
    return KU_TASK_CONTROL_INVALID_ARGUMENT;
  if (ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE)
    return KU_TASK_CONTROL_PENDING;
  uint32_t status=host->blocking->pool
      ? ku_task_blocking_read(host->ticket,host->blocking,0,output)
      : ku_task_blocking_submit(host->ticket,host->control,host->blocking,
          path,content,host->allocation_context,host->reconcile_charge,output);
  if (status==KU_TASK_DRIVER_OK
      && host->reconcile_charge(host->allocation_context)!=KU_TASK_DRIVER_OK)
    return KU_TASK_CONTROL_INVALID_STATE;
  return status==KU_TASK_DRIVER_PENDING ? KU_TASK_CONTROL_PENDING
      : status==KU_TASK_DRIVER_OK ? KU_TASK_CONTROL_OK : KU_TASK_CONTROL_INVALID_STATE;
}
static uint32_t ku_task_host_blocking_read(KuTaskAdapterHostV1* host,
    KuString path, KuResult_str* output) {
  if (!host || !host->ticket || !host->control || !host->blocking || !output
      || host->allocation_host_bytes!=sizeof(*host)
      || host->allocation_host_abi!=KU_TASK_ALLOCATION_HOST_ABI_VERSION
      || !host->allocation_context || !host->reconcile_charge) return KU_TASK_CONTROL_INVALID_ARGUMENT;
  if (ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE) return KU_TASK_CONTROL_PENDING;
  uint32_t status=host->blocking->pool
      ? ku_task_blocking_read_string(host->ticket,host->blocking,output)
      : ku_task_blocking_submit_read(host->ticket,host->control,host->blocking,path,host->allocation_context,host->reconcile_charge,output);
  /* Reconciliation follows the caller setting its Result initialization bit.
   * Until then the physical reservation remains conservatively charged. */
  return status==KU_TASK_DRIVER_PENDING ? KU_TASK_CONTROL_PENDING
      : status==KU_TASK_DRIVER_OK ? KU_TASK_CONTROL_OK : KU_TASK_CONTROL_INVALID_STATE;
}
#if KU_TASK_BLOCKING_DIRECTORY
static uint32_t ku_task_host_blocking_read_dir(KuTaskAdapterHostV1* host,
    KuString path, KuResult_array_str* output) {
  if (!host || !host->ticket || !host->control || !host->blocking || !output
      || host->allocation_host_bytes!=sizeof(*host)
      || host->allocation_host_abi!=KU_TASK_ALLOCATION_HOST_ABI_VERSION
      || !host->allocation_context || !host->reconcile_charge) return KU_TASK_CONTROL_INVALID_ARGUMENT;
  if (ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE) return KU_TASK_CONTROL_PENDING;
  uint32_t status=host->blocking->pool
      ? ku_task_blocking_read_directory(host->ticket,host->blocking,output)
      : ku_task_blocking_submit_read_dir(host->ticket,host->control,host->blocking,path,host->allocation_context,host->reconcile_charge,output);
  /* Reconciliation follows the caller setting its Result initialization bit.
   * Until then the physical reservation remains conservatively charged. */
  return status==KU_TASK_DRIVER_PENDING ? KU_TASK_CONTROL_PENDING
      : status==KU_TASK_DRIVER_OK ? KU_TASK_CONTROL_OK : KU_TASK_CONTROL_INVALID_STATE;
}
#endif
static uint32_t ku_task_host_blocking_exists(KuTaskAdapterHostV1* host,
    KuString path, KuResult_bool* output) {
  if (!host || !host->ticket || !host->control || !host->blocking || !output
      || host->allocation_host_bytes!=sizeof(*host)
      || host->allocation_host_abi!=KU_TASK_ALLOCATION_HOST_ABI_VERSION
      || !host->allocation_context || !host->reconcile_charge) return KU_TASK_CONTROL_INVALID_ARGUMENT;
  if (ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE) return KU_TASK_CONTROL_PENDING;
  uint32_t status=host->blocking->pool
      ? ku_task_blocking_read_bool(host->ticket,host->blocking,output)
      : ku_task_blocking_submit_exists(host->ticket,host->control,host->blocking,path,host->allocation_context,host->reconcile_charge,output);
  if (status==KU_TASK_DRIVER_OK
      && host->reconcile_charge(host->allocation_context)!=KU_TASK_DRIVER_OK) {
    ku_result_drop_bool(output);
    return KU_TASK_CONTROL_INVALID_STATE;
  }
  return status==KU_TASK_DRIVER_PENDING ? KU_TASK_CONTROL_PENDING
      : status==KU_TASK_DRIVER_OK ? KU_TASK_CONTROL_OK : KU_TASK_CONTROL_INVALID_STATE;
}
#endif
"#;

const BYTES_HOST: &str = r#"
/* Local bytes use the same prepaid plain-allocation ownership as strings.
 * Zero length owns no allocation; an optional NULL source requests zeroed output. */
static uint32_t ku_task_host_copy_bytes(KuTaskAdapterHostV1* host,
    const uint8_t* source, size_t length, KuBytes* output) {
  if (!host || !output || length>(size_t)KU_BYTES_MAX_LENGTH
      || host->allocation_host_bytes!=sizeof(*host)
      || host->allocation_host_abi!=KU_TASK_ALLOCATION_HOST_ABI_VERSION
      || !host->allocation_context || !host->reconcile_charge
      || !host->ticket || !host->control) return KU_TASK_DRIVER_INVALID_ARGUMENT;
  *output=(KuBytes){0};
  if (!length) return KU_TASK_DRIVER_OK;
  uint32_t status=host->reconcile_charge(host->allocation_context);
  if (status!=KU_TASK_DRIVER_OK) return status;
  status=ku_task_driver_grow_charge(host->ticket,length);
  if (status!=KU_TASK_DRIVER_OK) return status;
  uint8_t* data=(uint8_t*)malloc(length);
  if (!data) {
    status=host->reconcile_charge(host->allocation_context);
    return status==KU_TASK_DRIVER_OK ? KU_TASK_HOST_ALLOCATION_FAILED : status;
  }
  if (source) memcpy(data,source,length); else memset(data,0,length);
  *output=(KuBytes){data,length,length,KU_BYTES_OWNED};
  return KU_TASK_DRIVER_OK;
}
"#;

const NET_HOST: &str = r#"
static int ku_task_host_net_valid(KuTaskAdapterHostV1* host) {
  return host && host->ticket && host->control && host->blocking
      && host->allocation_host_bytes==sizeof(*host)
      && host->allocation_host_abi==KU_TASK_ALLOCATION_HOST_ABI_VERSION
      && host->allocation_context && host->reconcile_charge;
}
static uint32_t ku_task_host_net_status(uint32_t status) {
  return status==KU_TASK_DRIVER_PENDING ? KU_TASK_CONTROL_PENDING
      : status==KU_TASK_DRIVER_OK ? KU_TASK_CONTROL_OK : KU_TASK_CONTROL_INVALID_STATE;
}
#if defined(KU_TASK_OUTBOUND_HTTP)
enum { KU_TASK_HTTP_CONFIG_ERROR=100u };
static uint32_t ku_task_host_http(KuTaskAdapterHostV1* host,KuString method,KuString url,KuString body,uint32_t has_body,
    KuArray_str names,KuArray_str values,int64_t timeout,int64_t max_body,int64_t config_fault,KuResult_struct___ku_http_response* output){
  if(!ku_task_host_net_valid(host)||!output)return KU_TASK_CONTROL_INVALID_ARGUMENT;
  if(ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE)return KU_TASK_CONTROL_PENDING;
  uint32_t status=host->blocking->pool?ku_task_blocking_take(host->ticket,host->blocking,0,10u,NULL,output)
      :ku_task_blocking_submit_http(host->ticket,host->control,host->blocking,method,url,body,has_body,names,values,NULL,timeout,max_body,config_fault,host->request_deadline,host->allocation_context,host->reconcile_charge,output);
  return status==KU_TASK_HTTP_CONFIG_ERROR?status:ku_task_host_net_status(status);
}
static uint32_t ku_task_http_invalid_config(KuResult_struct___ku_http_response* output,const char* message) {
  *output=(KuResult_struct___ku_http_response){false,{0},__ku_http_client_error("invalid_config",message)};
  return KU_TASK_HTTP_CONFIG_ERROR;
}
static int64_t ku_task_http_optional_int(const KuValue* value,int64_t fallback) {
  if(!value||value->tag==KU_NULL)return fallback;
  /* Zero is outside both allowed ranges. The submit path reports this only
   * after the header validation, as with scalar slot inputs. */
  return value->tag==KU_INT?value->as.i:0;
}
static uint32_t ku_task_host_http_object(KuTaskAdapterHostV1* host,KuValue config,KuResult_struct___ku_http_response* output) {
  if(!ku_task_host_net_valid(host)||!output)return KU_TASK_CONTROL_INVALID_ARGUMENT;
  if(ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE)return KU_TASK_CONTROL_PENDING;
  if(host->blocking->pool){
    return ku_task_host_net_status(ku_task_blocking_take(host->ticket,host->blocking,0,10u,NULL,output));
  }
  if(config.tag!=KU_OBJECT||!config.as.o)return ku_task_http_invalid_config(output,"http.request requires an object");

  enum { URL, METHOD, BODY, HEADERS, TIMEOUT, MAX_BODY, FIELD_COUNT };
  static const char* const names[FIELD_COUNT]={"url","method","body","headers","timeout_ms","max_body_bytes"};
  const KuValue* fields[FIELD_COUNT]={0};
  const KuObject* object=config.as.o;
  for(size_t i=0;i<object->cap;i++){
    const KuEntry* entry=&object->entries[i];
    if(!entry->used)continue;
    size_t index=0;
    for(;index<FIELD_COUNT;index++){
      if(ku_string_equal(entry->key,ku_string_static((const uint8_t*)names[index],strlen(names[index]))))break;
    }
    if(index==FIELD_COUNT)return ku_task_http_invalid_config(output,"unknown http config field");
    fields[index]=&entry->value;
  }
  if(!fields[URL]||fields[URL]->tag!=KU_STR)return ku_task_http_invalid_config(output,"http.request missing required str url");
  KuString url=fields[URL]->as.s;
  KuString method=ku_string_static((const uint8_t*)"GET",3);
  if(fields[METHOD]&&fields[METHOD]->tag!=KU_NULL){
    if(fields[METHOD]->tag!=KU_STR)return ku_task_http_invalid_config(output,"http.request method must be str");
    method=fields[METHOD]->as.s;
  }
  KuString body={0};
  uint32_t has_body=fields[BODY]&&fields[BODY]->tag!=KU_NULL;
  if(has_body){
    if(fields[BODY]->tag!=KU_STR)return ku_task_http_invalid_config(output,"http.request body must be str");
    body=fields[BODY]->as.s;
  }
  const KuObject* headers=NULL;
  if(fields[HEADERS]){
    if(fields[HEADERS]->tag!=KU_OBJECT||!fields[HEADERS]->as.o){
      return ku_task_http_invalid_config(output,"http.request headers must be object");
    }
    headers=fields[HEADERS]->as.o;
    if(headers->len>1024u)return ku_task_http_invalid_config(output,"http.request has too many headers");
  }
  int64_t timeout=ku_task_http_optional_int(fields[TIMEOUT],5000);
  int64_t max_body=ku_task_http_optional_int(fields[MAX_BODY],1000000);
  /* This call copies transport inputs into the async owner before publishing
   * the job. Neither it nor subsequent takes retain the config/descriptor addresses. */
  uint32_t status=ku_task_blocking_submit_http(host->ticket,host->control,host->blocking,method,url,body,has_body,
      (KuArray_str){0},(KuArray_str){0},headers,timeout,max_body,0,host->request_deadline,host->allocation_context,host->reconcile_charge,output);
  return status==KU_TASK_HTTP_CONFIG_ERROR?status:ku_task_host_net_status(status);
}
#endif
static uint32_t ku_task_host_net_connect(KuTaskAdapterHostV1* host,
    KuValue fields[9], uint16_t present, KuResult_net_client* output) {
  if (!ku_task_host_net_valid(host) || !fields || !output) return KU_TASK_CONTROL_INVALID_ARGUMENT;
  if (ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE) return KU_TASK_CONTROL_PENDING;
  uint32_t status=host->blocking->pool
      ? ku_task_blocking_take_net(host->ticket,host->blocking,5u,NULL,output)
      : ku_task_blocking_submit_net(host->ticket,host->control,host->blocking,5u,
          fields,present,NULL,(KuBytes){0},0,host->allocation_context,host->reconcile_charge,output);
  return ku_task_host_net_status(status);
}
static uint32_t ku_task_host_net_read(KuTaskAdapterHostV1* host,
    KuNetClient** client, int64_t requested, KuResult_bytes* output) {
  if (!ku_task_host_net_valid(host) || !client || !output) return KU_TASK_CONTROL_INVALID_ARGUMENT;
  if (ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE) return KU_TASK_CONTROL_PENDING;
  uint32_t status=host->blocking->pool
      ? ku_task_blocking_take_net(host->ticket,host->blocking,6u,client,output)
      : ku_task_blocking_submit_net(host->ticket,host->control,host->blocking,6u,
          NULL,0,client,(KuBytes){0},requested,host->allocation_context,host->reconcile_charge,output);
  return ku_task_host_net_status(status);
}
static uint32_t ku_task_host_net_write_close(KuTaskAdapterHostV1* host,
    KuNetClient** client, KuBytes data, uint32_t kind, KuResult_null* output) {
  if (!ku_task_host_net_valid(host) || !client || !output || (kind!=7u && kind!=8u)) return KU_TASK_CONTROL_INVALID_ARGUMENT;
  if (ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE) return KU_TASK_CONTROL_PENDING;
  uint32_t status=host->blocking->pool
      ? ku_task_blocking_take_net(host->ticket,host->blocking,kind,client,output)
      : ku_task_blocking_submit_net(host->ticket,host->control,host->blocking,kind,
          NULL,0,client,data,0,host->allocation_context,host->reconcile_charge,output);
  return ku_task_host_net_status(status);
}
"#;

const PG_CAPTURE: &str = r#"
/* Private, checked HTTP capture token. The source name still denotes the
 * original move-only PgClient. This owner pins its existing environment, never
 * clones the pool, and is unavailable as a public async parameter type. */
typedef struct KuTaskPgCapture {
  KuPgClient* client;
  void* env;
  uint64_t deadline;
} KuTaskPgCapture;
static KuTaskPgCapture ku_task_pg_capture_move(KuTaskPgCapture* source) {
  KuTaskPgCapture value=*source; memset(source,0,sizeof(*source)); return value;
}
static void ku_task_pg_capture_drop(KuTaskPgCapture* value) {
  void* env=value->env; KuPgClient* client=value->client; memset(value,0,sizeof(*value));
  if(client) ku_pg_client_capture_release(client);
  if(env) ((KuEnvHeader*)env)->release(env);
}
static int ku_task_pg_capture_acquire(KuPgClient* client,void* env,uint64_t deadline,KuTaskPgCapture* output) {
  if(!client || !env || !deadline || !output || !ku_pg_client_capture_retain(client)) return 0;
  ((KuEnvHeader*)env)->retain(env);
  *output=(KuTaskPgCapture){client,env,deadline}; return 1;
}
"#;

const JSON_HOST: &str = r#"
/* Static keys and scalar slots only. The original JSON writers remain the
 * encoding authority. Prepay one sufficiently large buffer before malloc, so
 * their normal bounded append path never needs to grow an uncharged buffer. */
static void ku_task_json_capacity_add(size_t* total,size_t bytes) {
  if(*total>=KU_JSON_MAX_OUTPUT_BYTES || bytes>KU_JSON_MAX_OUTPUT_BYTES-*total)
    *total=KU_JSON_MAX_OUTPUT_BYTES;
  else *total+=bytes;
}
static int ku_task_json_string_capacity(KuString string,size_t* total) {
  if(string.len && !string.ptr)return 0;
  ku_task_json_capacity_add(total,2u);
  for(size_t i=0;i<string.len && *total<KU_JSON_MAX_OUTPUT_BYTES;i++) {
    uint8_t byte=string.ptr[i];
    size_t width=(byte=='"' || byte=='\\' || byte=='\n' || byte=='\r' || byte=='\t')?2u:byte<0x20u?6u:1u;
    ku_task_json_capacity_add(total,width);
  }
  return 1;
}
static KuResult_str ku_task_host_json_object(KuTaskAdapterHostV1* host,
    const KuString* keys,const KuValue* values,size_t count) {
  if(!host || !host->ticket || !host->control || count>64u || (count && (!keys || !values))
      || host->allocation_host_bytes!=sizeof(*host)
      || host->allocation_host_abi!=KU_TASK_ALLOCATION_HOST_ABI_VERSION
      || !host->allocation_context || !host->reconcile_charge)
    return (KuResult_str){false,{0},ku_json_error("resource_limit","Task JSON allocation host unavailable")};
  size_t capacity=2u;
  for(size_t i=0;i<count;i++) {
    ku_task_json_capacity_add(&capacity,1u+(i!=0));
    if(!ku_task_json_string_capacity(keys[i],&capacity))
      return (KuResult_str){false,{0},ku_json_error("stringify_error","invalid utf-8 in json string")};
    switch(values[i].tag) {
      case KU_INT:ku_task_json_capacity_add(&capacity,20u);break;
      case KU_BOOL:ku_task_json_capacity_add(&capacity,5u);break;
      case KU_NULL:ku_task_json_capacity_add(&capacity,4u);break;
      case KU_STR:if(!ku_task_json_string_capacity(values[i].as.s,&capacity))
        return (KuResult_str){false,{0},ku_json_error("stringify_error","invalid utf-8 in json string")};break;
      default:return (KuResult_str){false,{0},ku_json_error("stringify_error","Task JSON requires scalar fields")};
    }
  }
  uint32_t status=host->reconcile_charge(host->allocation_context);
  if(status==KU_TASK_DRIVER_OK)status=ku_task_driver_grow_charge(host->ticket,capacity);
  if(status!=KU_TASK_DRIVER_OK)
    return (KuResult_str){false,{0},ku_json_error("resource_limit","Task JSON byte budget exhausted")};
  KuJsonBuffer buffer={0};buffer.data=(uint8_t*)malloc(capacity);buffer.cap=capacity;
  if(!buffer.data) {
    (void)host->reconcile_charge(host->allocation_context);
    return (KuResult_str){false,{0},ku_json_error("out_of_memory","json allocation failed")};
  }
  KuError error={0};bool ok=ku_json_write_byte(&buffer,'{',&error);
  for(size_t i=0;i<count && ok;i++) {
    ok=(!i || ku_json_write_byte(&buffer,',',&error))
        && ku_json_write_string(&buffer,keys[i],&error)
        && ku_json_write_byte(&buffer,':',&error)
        && ku_json_write_value(&buffer,values[i],1u,&error);
  }
  if(ok)ok=ku_json_write_byte(&buffer,'}',&error);
  if(!ok) {
    ku_json_buffer_drop(&buffer);
    (void)host->reconcile_charge(host->allocation_context);
    if(!error.code.ptr)error=ku_json_error("stringify_error","json stringify failed");
    return (KuResult_str){false,{0},error};
  }
  ku_error_drop(&error);
  return (KuResult_str){true,ku_json_buffer_take_string(&buffer),{0}};
}
"#;

const PG_HOST: &str = r#"
static uint32_t ku_task_host_pg_query(KuTaskAdapterHostV1* host,
    KuTaskPgCapture client, KuString sql, KuArray_str params, KuResult_pg_result* output) {
  if(!ku_task_host_net_valid(host) || !client.client || !client.env || !client.deadline || !output)
    return KU_TASK_CONTROL_INVALID_ARGUMENT;
  if(ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE)
    return KU_TASK_CONTROL_PENDING;
  uint32_t status=host->blocking->pool
      ? ku_task_blocking_take_pg(host->ticket,host->blocking,output)
      : ku_task_blocking_submit_pg(host->ticket,host->control,host->blocking,
          client.client,sql,params,client.deadline,host->allocation_context,host->reconcile_charge,output);
  return ku_task_host_net_status(status);
}
static uint32_t ku_task_host_pg_query_one_typed(KuTaskAdapterHostV1* host,
    KuTaskPgCapture client, KuString sql, const KuValue* params, size_t count,
    KuArray_str param_types, KuArray_str result_types, KuResult_pg_result* output) {
  if(!ku_task_host_net_valid(host) || !client.client || !client.env || !client.deadline || !output)
    return KU_TASK_CONTROL_INVALID_ARGUMENT;
  if(ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE)
    return KU_TASK_CONTROL_PENDING;
  uint32_t status=host->blocking->pool
      ? ku_task_blocking_take_pg(host->ticket,host->blocking,output)
      : ku_task_blocking_submit_pg_one_typed(host->ticket,host->control,host->blocking,
          client.client,sql,params,count,param_types,result_types,client.deadline,
          host->allocation_context,host->reconcile_charge,output);
  return ku_task_host_net_status(status);
}
static KuResult_str ku_task_host_pg_value(KuTaskAdapterHostV1* host,
    KuPgResult* result, int64_t row, int64_t col) {
  if(!ku_task_host_net_valid(host))
    return (KuResult_str){false,{0},ku_pg_static_error("resource_limit",sizeof("resource_limit")-1,"PostgreSQL Task allocation host unavailable",sizeof("PostgreSQL Task allocation host unavailable")-1)};
  uint32_t status=host->reconcile_charge(host->allocation_context);
  size_t bytes=0;
  if(ku_pg_cell_in_bounds(result,row,col)) {
    KuPgCell cell=result->cells[(size_t)row*result->cols+(size_t)col];
    if(cell.len!=KU_PG_NULL_CELL) bytes=(size_t)cell.len;
  }
  if(status==KU_TASK_DRIVER_OK && bytes) status=ku_task_driver_grow_charge(host->ticket,bytes);
  if(status!=KU_TASK_DRIVER_OK)
    return (KuResult_str){false,{0},ku_pg_static_error("resource_limit",sizeof("resource_limit")-1,"PostgreSQL Task value byte budget exhausted",sizeof("PostgreSQL Task value byte budget exhausted")-1)};
  return ku_pg_value(result,row,col);
}
"#;
