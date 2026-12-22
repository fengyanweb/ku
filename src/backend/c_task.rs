//! Internal verified task-frame emitter, not a public Ku Task ABI.
//!
//! The caller supplies zeroed, aligned storage and serializes every operation.
//! A Pending frame must traverse its verified cleanup CFG before destruction.
//! Hosted frames use generated child Start/Await and adapter-owned scope drain.
//! User cleanup remains finite and cannot await; source admission stays separate.

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
};

use crate::error::KuResult;
use crate::ir::task::{
    SlotId, TaskBinaryOp, TaskBytesOperation, TaskCollectionOperation, TaskConstant,
    TaskFinallyPlan, TaskFramePlan, TaskFunction, TaskFunctionFrame, TaskIndirectCallPlan,
    TaskJsonOperation, TaskLimits, TaskNetOperation, TaskOp, TaskProgram, TaskScopeExitPlan,
    TaskScopeFrame, TaskSlotType, TaskSpan, TaskTerminator, TaskText, TaskUnaryOp,
};
use crate::ir::IrType;

use super::output::COutput;
use super::{
    c_drop_value, c_ident, c_move_value, c_static_utf8_string, c_type, c_type_suffix,
    c_zero_initializer, unsupported,
};

#[path = "c_task_map_concat.rs"]
mod map_concat;
#[path = "c_task_object_field.rs"]
mod object_field;
#[path = "c_task_region.rs"]
mod scalar_region;

// Compare no more than one fixed chunk in a verified Task state. A long
// partial match keeps only integer cursors; both strings stay in their owners.
const STRING_CONTAINS_STEP: &str = r#"
static int64_t ku_task_string_contains_step(KuString haystack, KuString needle,
    int64_t* offset, int64_t* matched) {
  if (!needle.len) return 1;
  if (needle.len>haystack.len) return -1;
  if (!haystack.ptr || !needle.ptr || haystack.len>(uint64_t)INT64_MAX
      || *offset<0 || *matched<0 || (uint64_t)*matched>=needle.len) return -2;

  const size_t last=haystack.len-needle.len;
  if ((uint64_t)*offset>last) return -1;
  size_t position=(size_t)*offset, prefix=(size_t)*matched;
  size_t remaining=256u;
  while (remaining) {
    if (position>last) return -1;
    if (!prefix) {
      size_t length=last-position+1u;
      if (length>remaining) length=remaining;
      const uint8_t* start=haystack.ptr+position;
      const uint8_t* hit=(const uint8_t*)memchr(start,needle.ptr[0],length);
      if (!hit) { position+=length; remaining-=length; continue; }
      const size_t skipped=(size_t)(hit-start);
      position+=skipped;
      remaining-=skipped+1u;
      prefix=1u;
      if (prefix==needle.len) return 1;
      if (!remaining) break;
    }
    size_t length=needle.len-prefix;
    if (length>remaining) length=remaining;
    if (!memcmp(haystack.ptr+position+prefix,needle.ptr+prefix,length)) {
      prefix+=length;
      if (prefix==needle.len) return 1;
    } else { position++; prefix=0u; }
    remaining-=length;
  }
  if (position>last) return -1;
  *offset=(int64_t)position;
  *matched=(int64_t)prefix;
  return 0;
}
"#;

#[derive(Clone, Copy, Default)]
struct CopyInitTransfer {
    cached_gen: u64,
    cached_kill: u64,
    local_gen: u64,
    local_kill: u64,
}

struct LoopOutline {
    linear: scalar_region::LinearLoop,
    trip: Option<CanonicalTrip>,
    inputs: Vec<SlotId>,
    outputs: Vec<SlotId>,
    locals: Vec<SlotId>,
    header_init: CopyInitTransfer,
    iteration_init: CopyInitTransfer,
}

#[derive(Clone, Copy)]
struct CanonicalTrip {
    index: SlotId,
    bound: SlotId,
}

#[derive(Clone, PartialEq, Eq)]
struct AffineLoopExpression {
    coefficients: Vec<i128>,
    constant: i128,
}

impl AffineLoopExpression {
    fn constant(count: usize, constant: i128) -> Self {
        Self {
            coefficients: vec![0; count],
            constant,
        }
    }

    fn input(count: usize, slot: SlotId) -> Self {
        let mut value = Self::constant(count, 0);
        value.coefficients[slot.0] = 1;
        value
    }

    fn as_constant(&self) -> Option<i128> {
        self.coefficients
            .iter()
            .all(|coefficient| *coefficient == 0)
            .then_some(self.constant)
    }

    fn add(&self, other: &Self) -> Option<Self> {
        Some(Self {
            coefficients: self
                .coefficients
                .iter()
                .zip(&other.coefficients)
                .map(|(left, right)| left.checked_add(*right))
                .collect::<Option<_>>()?,
            constant: self.constant.checked_add(other.constant)?,
        })
    }

    fn scale(&self, constant: i128) -> Option<Self> {
        Some(Self {
            coefficients: self
                .coefficients
                .iter()
                .map(|coefficient| coefficient.checked_mul(constant))
                .collect::<Option<_>>()?,
            constant: self.constant.checked_mul(constant)?,
        })
    }

    fn compose_twice(&self, recurrence: SlotId, index: SlotId, stride: i128) -> Option<Self> {
        let coefficient = self.coefficients[recurrence.0];
        let mut composed = self.scale(coefficient.checked_add(1)?)?;
        composed.coefficients[recurrence.0] = coefficient.checked_mul(coefficient)?;
        let offset = self.coefficients[index.0].checked_mul(stride)?;
        composed.constant = composed.constant.checked_add(offset)?;
        Some(composed)
    }

    fn maximum(&self, recurrence: SlotId, recurrence_maximum: i128) -> Option<i128> {
        self.coefficients.iter().enumerate().try_fold(
            self.constant,
            |total, (slot, coefficient)| {
                let bound = if slot == recurrence.0 {
                    recurrence_maximum
                } else {
                    i32::MAX as i128
                };
                total.checked_add(coefficient.checked_mul(bound)?)
            },
        )
    }
}

#[derive(Clone)]
enum AffineLoopValue {
    Linear(AffineLoopExpression),
    Remainder(AffineLoopExpression, i64),
}

impl AffineLoopValue {
    fn linear(&self) -> Option<&AffineLoopExpression> {
        match self {
            Self::Linear(value) => Some(value),
            Self::Remainder(..) => None,
        }
    }
}

struct ModularLoopComposition {
    recurrence: SlotId,
    index: SlotId,
    modulus: i64,
    recurrence_maximum: i64,
    pair: AffineLoopExpression,
    quad: Option<AffineLoopExpression>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TripValue {
    Index,
    Next,
    One,
}

impl CopyInitTransfer {
    fn record(&mut self, bit: u64, cached: bool, initialized: bool) {
        let (gen, kill) = if cached {
            (&mut self.cached_gen, &mut self.cached_kill)
        } else {
            (&mut self.local_gen, &mut self.local_kill)
        };
        if initialized {
            *gen |= bit;
            *kill &= !bit;
        } else {
            *kill |= bit;
            *gen &= !bit;
        }
    }
}

// Copy the complete bounded drive text while changing only actual return
// statements. Source string literals may themselves contain C-looking text.
// Unknown future return forms fail code generation instead of missing a spill.
fn emit_scalar_spill_returns(out: &mut COutput, body: &str, call: &str) -> KuResult<()> {
    let bytes = body.as_bytes();
    let mut cursor = 0;
    let mut copied = 0;
    while cursor < bytes.len() {
        out.check()?;
        if bytes[cursor] == b'"' || bytes[cursor] == b'\'' {
            let quote = bytes[cursor];
            cursor += 1;
            while cursor < bytes.len() {
                if bytes[cursor] == b'\\' {
                    cursor = (cursor + 2).min(bytes.len());
                } else if bytes[cursor] == quote {
                    cursor += 1;
                    break;
                } else {
                    cursor += 1;
                }
            }
        } else if bytes[cursor..].starts_with(b"//") {
            cursor += 2;
            while cursor < bytes.len() && bytes[cursor] != b'\n' {
                cursor += 1;
            }
        } else if bytes[cursor..].starts_with(b"/*") {
            cursor += 2;
            while cursor + 1 < bytes.len() && &bytes[cursor..cursor + 2] != b"*/" {
                cursor += 1;
            }
            cursor = (cursor + 2).min(bytes.len());
        } else if bytes[cursor].is_ascii_alphabetic() || bytes[cursor] == b'_' {
            let start = cursor;
            cursor += 1;
            while cursor < bytes.len()
                && (bytes[cursor].is_ascii_alphanumeric() || bytes[cursor] == b'_')
            {
                cursor += 1;
            }
            if &body[start..cursor] != "return" {
                continue;
            }
            let end = body[cursor..]
                .find(';')
                .map(|offset| cursor + offset)
                .ok_or_else(|| unsupported("unterminated generated Task return"))?;
            let value = body[cursor..end].trim();
            if !matches!(
                value,
                "KU_TASK_FRAME_PENDING"
                    | "KU_TASK_FRAME_INVALID_STATE"
                    | "KU_TASK_FRAME_READY"
                    | "KU_TASK_FRAME_EXIT_STAGED"
                    | "KU_TASK_FRAME_SCOPE_REQUEST"
                    | "frame->header.status"
                    | "continued"
            ) {
                return Err(unsupported(
                    "unrecognized generated Task scalar-cache return",
                ));
            }
            out.push_str(&body[copied..cursor]);
            out.push_str(&format!(" {call},{value})"));
            cursor = end;
            copied = end;
        } else {
            cursor += 1;
        }
    }
    out.push_str(&body[copied..]);
    out.check()
}

const MAX_FRAME_BYTES: usize = 16 * 1024;
const MAX_FRAME_SLOTS: usize = 64;

pub(super) fn uses_blocking_fs(tasks: &TaskProgram) -> bool {
    tasks.functions.iter().any(|function| {
        function.states.iter().any(|state| {
            matches!(
                state.terminator,
                TaskTerminator::BlockingWrite { .. }
                    | TaskTerminator::BlockingRead { .. }
                    | TaskTerminator::BlockingReadDir { .. }
                    | TaskTerminator::BlockingExists { .. }
            )
        })
    })
}

pub(super) fn uses_blocking_net(tasks: &TaskProgram) -> bool {
    tasks.functions.iter().any(|function| {
        function.states.iter().any(|state| {
            matches!(
                state.terminator,
                TaskTerminator::BlockingNet { .. } | TaskTerminator::PgQuery { .. }
            )
        })
    })
}
pub(super) fn uses_outbound_http(tasks: &TaskProgram) -> bool {
    tasks.functions.iter().any(|f| {
        f.states.iter().any(|s| {
            matches!(
                s.terminator,
                TaskTerminator::BlockingNet {
                    operation: TaskNetOperation::HttpGet
                        | TaskNetOperation::HttpPost
                        | TaskNetOperation::HttpRequest
                        | TaskNetOperation::HttpRequestObject,
                    ..
                }
            )
        })
    })
}
pub(super) fn uses_postgres(tasks: &TaskProgram) -> bool {
    tasks.functions.iter().any(|function| {
        function
            .states
            .iter()
            .any(|state| matches!(state.terminator, TaskTerminator::PgQuery { .. }))
    })
}
pub(super) fn uses_math(tasks: &TaskProgram) -> bool {
    tasks
        .functions
        .iter()
        .flat_map(|f| &f.states)
        .flat_map(|s| &s.operations)
        .any(|op| {
            matches!(
                op,
                TaskOp::Collection {
                    operation: TaskCollectionOperation::Math(_),
                    ..
                }
            )
        })
}
pub(super) fn uses_json(tasks: &TaskProgram) -> bool {
    tasks.functions.iter().any(|function| {
        function.slots.iter().any(|slot| {
            matches!(&slot.ty, TaskSlotType::Value { ty, .. } if crate::ir::task::local_json_type(ty))
        }) || function.states.iter().any(|state| {
            state.operations.iter().any(|operation| {
                matches!(
                    operation,
                    TaskOp::JsonEncodeObject { .. }
                        | TaskOp::JsonDecode { .. }
                        | TaskOp::JsonValue { .. }
                        | TaskOp::JsonObject { .. }
                )
            })
        })
    })
}
pub(super) fn uses_blocking_io(tasks: &TaskProgram) -> bool {
    uses_blocking_fs(tasks) || uses_blocking_net(tasks)
}

pub(super) fn uses_blocking_read_dir(tasks: &TaskProgram) -> bool {
    tasks.functions.iter().any(|function| {
        function
            .states
            .iter()
            .any(|state| matches!(state.terminator, TaskTerminator::BlockingReadDir { .. }))
    })
}

pub(super) fn uses_checked_integer(tasks: &TaskProgram) -> bool {
    tasks.functions.iter().any(|function| {
        function.states.iter().any(|state| {
            state.operations.iter().any(|operation| {
                matches!(
                    operation,
                    TaskOp::Collection {
                        operation: TaskCollectionOperation::Time(
                            crate::ir::task::TaskTime::FromUnix
                                | crate::ir::task::TaskTime::Elapsed,
                        ),
                        ..
                    } | TaskOp::Unary {
                        op: TaskUnaryOp::Negate,
                        ..
                    } | TaskOp::Binary {
                        op: TaskBinaryOp::Add
                            | TaskBinaryOp::Subtract
                            | TaskBinaryOp::Multiply
                            | TaskBinaryOp::Divide
                            | TaskBinaryOp::Remainder,
                        ..
                    }
                )
            })
        })
    })
}

pub(super) fn emit_frames(
    out: &mut COutput,
    tasks: &TaskProgram,
    plan: &TaskFramePlan,
    layouts: &crate::ir::IrLayoutTable,
    cooperative: bool,
    poll_unicode: bool,
) -> KuResult<()> {
    if tasks.functions.is_empty() {
        return Ok(());
    }
    out.check()?;
    out.push_str(FRAME_ABI);
    super::task_control::emit_runtime(out)?;
    super::task_driver::emit_runtime(out)?;
    super::task_blocking::emit(
        out,
        uses_blocking_io(tasks),
        uses_blocking_fs(tasks),
        uses_blocking_read_dir(tasks),
        uses_blocking_net(tasks),
        uses_postgres(tasks),
    )?;
    super::task_adapter::emit_host(out, tasks, layouts)?;
    if poll_unicode {
        out.push_str("static bool __ku_transform_interrupted(void) { const KuTaskAdapterHostV1* host=(const KuTaskAdapterHostV1*)__ku_transform_owner; return host && ku_task_control_atomic_load(&host->control->phase)!=KU_TASK_CONTROL_LIVE; }\n");
    }
    if tasks.text_ops().next().is_some()
        || tasks.uses_time_op(crate::ir::task::TaskTime::DaysInMonth)
        || tasks
            .functions
            .iter()
            .flat_map(|function| &function.states)
            .flat_map(|state| &state.operations)
            .any(|operation| matches!(operation, TaskOp::SyncCall { .. }))
    {
        out.push_str("typedef char KuTaskSyncStatusContract[(KU_TASK_DRIVER_OK==0u && KU_TASK_DRIVER_LIMIT==9u && KU_TASK_DRIVER_INVALID_STATE==10u && KU_TASK_HOST_ALLOCATION_FAILED==98u)?1:-1];\nstatic uint32_t __ku_task_sync_reserve(const void* ticket,size_t bytes) { return ku_task_driver_grow_charge((const KuTaskDriverTicketV1*)ticket,bytes); }\n");
    }
    if tasks.text_ops().any(|op| {
        matches!(
            op,
            TaskText::Split
                | TaskText::Lines
                | TaskText::Chars
                | TaskText::IndexOf
                | TaskText::Replace
        )
    }) {
        out.push_str(include_str!("c_task_match.c"));
    }
    if tasks
        .text_ops()
        .any(|op| matches!(op, TaskText::Split | TaskText::Lines | TaskText::Chars))
    {
        out.push_str(include_str!("c_task_parts.c"));
    }
    if tasks.text_ops().any(|op| op == TaskText::Trim) {
        out.push_str(include_str!("c_task_trim.c"));
    }
    if tasks.text_ops().any(|op| op == TaskText::Replace) {
        out.push_str(include_str!("c_task_replace.c"));
    }
    if tasks.text_ops().any(|op| op == TaskText::Slice) {
        out.push_str(include_str!("c_task_slice.c"));
    }
    if tasks.text_ops().any(|op| op == TaskText::Join) {
        out.push_str(include_str!("c_task_join.c"));
    }
    if tasks
        .functions
        .iter()
        .flat_map(|function| &function.states)
        .flat_map(|state| &state.operations)
        .any(|operation| matches!(operation, TaskOp::StringContainsStep { .. }))
    {
        out.push_str(STRING_CONTAINS_STEP);
    }
    let range_work = RefCell::new(super::task_range::WorkBudget::default());
    for function in &tasks.functions {
        out.check()?;
        let frame = plan
            .functions
            .iter()
            .find(|frame| frame.function == function.id)
            .ok_or_else(|| unsupported("native task frame plan is missing a function"))?;
        let mut emitter = FrameEmitter::new(function, frame, layouts)?;
        emitter.cooperative = cooperative;
        emitter.poll_unicode = poll_unicode;
        if cooperative {
            if frame.hosted {
                emitter.map_concat = map_concat::prove(function);
            }
            // The existing verifier computes liveness across every CFG edge.
            // A quantum may stop before any state, but cannot stop halfway
            // through that state's operations. Dead scalar intermediates can
            // therefore stay in C locals, while owned storage remains hosted.
            for slot in &frame.cooperative_slots {
                emitter.persistent.insert(slot.0);
            }
            emitter.scalar_regions = scalar_region::ScalarRegions::build(
                function,
                (0..function.states.len())
                    .map(|state| emitter.scalar_direct_state(state))
                    .collect(),
            );
            emitter.scalar_loops = scalar_region::ScalarLoops::build(
                function,
                &(0..function.states.len())
                    .map(|state| emitter.scalar_direct_state(state))
                    .collect::<Vec<_>>(),
            );
        }
        if super::task_range::enabled() {
            emitter.range_plan = super::task_range::RangePlan::build(
                function,
                (0..function.states.len())
                    .map(|state| emitter.scalar_direct_state(state))
                    .collect(),
                |slot| emitter.cached_scalar(SlotId(slot)),
                |slot| !emitter.persistent.contains(&slot),
                &mut range_work.borrow_mut(),
            );
        }
        emitter.range_work = Some(&range_work);
        emitter.emit(out)?;
    }
    super::task_adapter::emit_adapters_with_layouts(out, tasks, layouts)?;
    out.check()
}

struct FrameEmitter<'a> {
    function: &'a TaskFunction,
    layouts: &'a crate::ir::IrLayoutTable,
    persistent: HashSet<usize>,
    prefix: String,
    frame_type: String,
    task_mask: u64,
    hosted: bool,
    exit_bridge: bool,
    scopes: &'a [TaskScopeFrame],
    scope_exits: &'a TaskScopeExitPlan,
    indirect_calls: &'a [TaskIndirectCallPlan],
    callable_parameters: &'a [crate::ir::task::TaskCallableParameterPlan],
    finally: &'a TaskFinallyPlan,
    cooperative: bool,
    poll_unicode: bool,
    scalar_cache_active: Cell<bool>,
    scalar_init_cache_active: Cell<bool>,
    scalar_cache_mask: Cell<u64>,
    scalar_regions: scalar_region::ScalarRegions,
    scalar_loops: scalar_region::ScalarLoops,
    loop_active: Cell<bool>,
    loop_error_prefix: Cell<Option<usize>>,
    loop_init_transfer: Cell<Option<CopyInitTransfer>>,
    reservation_error_operations: Cell<Option<usize>>,
    outline_active: Cell<bool>,
    range_plan: Option<super::task_range::RangePlan>,
    range_work: Option<&'a RefCell<super::task_range::WorkBudget>>,
    range_active: Cell<bool>,
    range_fast: Cell<bool>,
    map_concat: Option<map_concat::Projection>,
}

impl<'a> FrameEmitter<'a> {
    fn new(
        function: &'a TaskFunction,
        frame: &'a TaskFunctionFrame,
        layouts: &'a crate::ir::IrLayoutTable,
    ) -> KuResult<Self> {
        if function.slots.len() > MAX_FRAME_SLOTS {
            return Err(unsupported("native task frame exceeds its 64-slot bitmap"));
        }
        let persistent = frame
            .slots
            .iter()
            .map(|slot| slot.0)
            .collect::<HashSet<_>>();
        if persistent.len() != frame.slots.len()
            || persistent.iter().any(|slot| *slot >= function.slots.len())
            || function
                .parameters
                .iter()
                .any(|slot| !persistent.contains(&slot.0))
        {
            return Err(unsupported(
                "native task frame plan has invalid storage slots",
            ));
        }
        let callable_parameters: Vec<_> = function
            .parameters
            .iter()
            .copied()
            .filter(|slot| matches!(function.slots[slot.0].ty, TaskSlotType::Callable { .. }))
            .collect();
        if callable_parameters.len() != frame.callable_parameters.len()
            || callable_parameters
                .iter()
                .zip(&frame.callable_parameters)
                .any(|(slot, parameter)| {
                    *slot != parameter.slot
                        || parameter.targets.len() > 64
                        || parameter
                            .targets
                            .iter()
                            .any(|target| target.0 > u32::MAX as usize)
                })
        {
            return Err(unsupported(
                "native callable parameter plan does not match parameters",
            ));
        }
        // These scans use the verifier's existing bounded slot/state lists;
        // the bridge adds no per-instance storage or recursive ownership tree.
        let exit_bridge = function
            .states
            .iter()
            .any(|state| matches!(state.terminator, TaskTerminator::Exit { .. }));
        let mut task_mask = 0u64;
        for (index, slot) in function.slots.iter().enumerate() {
            match &slot.ty {
                TaskSlotType::Value { ty, borrowed } => {
                    require_slot_type(ty)?;
                    if *borrowed && persistent.contains(&index) {
                        return Err(unsupported(
                            "borrowed values cannot enter a native task frame",
                        ));
                    }
                    if frame.hosted
                        && !*borrowed
                        && (matches!(ty, IrType::Str | IrType::Result(_))
                            || (crate::ir::task::nullable_leaf(ty) && super::is_c_owned_type(ty))
                            || crate::ir::task::stored_array(ty)
                            || crate::ir::task::pg_params_array(ty)
                            || crate::ir::task::error_type(ty)
                            || crate::ir::task::local_bytes_type(ty)
                            || crate::ir::task::local_net_type(ty)
                            || crate::ir::task::local_pg_type(ty)
                            || crate::ir::task::local_json_type(ty)
                            || crate::ir::task::http_type(ty)
                            || crate::ir::task::record_type(ty)
                            || crate::ir::task::nullable_record(ty)
                            || crate::ir::task::enum_name(ty).is_some())
                        && !persistent.contains(&index)
                    {
                        return Err(unsupported(
                            "hosted owned values must remain in native task frame storage",
                        ));
                    }
                }
                TaskSlotType::Task { result } => {
                    require_result_type(result)?;
                    task_mask |= 1u64 << index;
                    if !persistent.contains(&index) {
                        return Err(unsupported("Task slots must be persistent"));
                    }
                }
                TaskSlotType::Callable { parameters, result } => {
                    if !persistent.contains(&index) || parameters.len() > MAX_FRAME_SLOTS {
                        return Err(unsupported(
                            "callable identities must remain in bounded native frame storage",
                        ));
                    }
                    require_result_type(result)?;
                    for parameter in parameters {
                        require_slot_type(parameter)?;
                    }
                }
            }
        }
        if frame.scope_task_mask != task_mask
            || frame.exit_bridge != exit_bridge
            || frame.hosted
                != (task_mask != 0
                    || exit_bridge
                    || crate::ir::task::array_result(&function.result) || crate::ir::task::http_type(&function.result)
                    || crate::ir::task::string_enum_value(layouts, &function.result)
                    || function.slots.iter().any(|slot| matches!(&slot.ty,TaskSlotType::Value {ty,..} if crate::ir::task::stored_array(ty) || crate::ir::task::pg_params_array(ty) || crate::ir::task::array_result(ty) || crate::ir::task::http_type(ty)
                            || crate::ir::task::record_type(ty)
                            || crate::ir::task::nullable_record(ty)
                            || crate::ir::task::string_enum_value(layouts, ty)))
                    || function.states.iter().any(|state| {
                        matches!(
                            state.terminator,
                            TaskTerminator::Timer { .. }
                                | TaskTerminator::BlockingWrite { .. }
                                | TaskTerminator::BlockingRead { .. } | TaskTerminator::BlockingReadDir { .. }
                                | TaskTerminator::BlockingExists { .. }
                                | TaskTerminator::BlockingNet { .. } | TaskTerminator::PgQuery { .. }
                        ) || state
                            .operations
                            .iter()
                            .any(crate::ir::task::requires_string_allocation_host)
                            || state.operations.windows(2).any(|pair| {
                                crate::ir::task::replaces_owned_value(
                                    function,
                                    Some(&pair[0]),
                                    &pair[1],
                                )
                            })
                    }))
        {
            return Err(unsupported(
                "native task frame plan has inconsistent exit ownership",
            ));
        }
        Self::validate_scope_plan(function, frame, task_mask, exit_bridge)?;
        require_result_type(&function.result)?;
        Ok(Self {
            function,
            layouts,
            persistent,
            prefix: format!("ku_task_frame_{}", function.id.0),
            frame_type: format!("KuTaskFrame_{}", function.id.0),
            task_mask,
            hosted: frame.hosted,
            exit_bridge,
            scopes: &frame.scopes,
            scope_exits: &frame.scope_exits,
            indirect_calls: &frame.indirect_calls,
            callable_parameters: &frame.callable_parameters,
            finally: &frame.finally,
            cooperative: false,
            poll_unicode: false,
            scalar_cache_active: Cell::new(false),
            scalar_init_cache_active: Cell::new(false),
            scalar_cache_mask: Cell::new(0),
            scalar_regions: scalar_region::ScalarRegions::default(),
            scalar_loops: scalar_region::ScalarLoops::default(),
            loop_active: Cell::new(false),
            loop_error_prefix: Cell::new(None),
            loop_init_transfer: Cell::new(None),
            reservation_error_operations: Cell::new(None),
            outline_active: Cell::new(false),
            range_plan: None,
            range_work: None,
            range_active: Cell::new(false),
            range_fast: Cell::new(false),
            map_concat: None,
        })
    }

    fn validate_scope_plan(
        function: &TaskFunction,
        frame: &TaskFunctionFrame,
        task_mask: u64,
        exit_bridge: bool,
    ) -> KuResult<()> {
        let exits = &frame.scope_exits;
        let has_markers = function.states.iter().any(|state| {
            state.operations.iter().any(|operation| {
                matches!(
                    operation,
                    TaskOp::ScopeExitBegin { .. } | TaskOp::ScopeExitEnd { .. }
                )
            })
        });
        if exits.operations.is_empty() == has_markers
            || (!has_markers && !exits.state_operations.is_empty())
            || (has_markers && exits.state_operations.len() != function.states.len())
            || exits.operations.len() > TaskLimits::default().max_operations
        {
            return Err(unsupported(
                "native task scope-exit plan has invalid dimensions",
            ));
        }
        for (index, descriptor) in exits.operations.iter().enumerate() {
            let begin = function.states.get(descriptor.begin.0);
            let end = function.states.get(descriptor.end.0);
            if descriptor.exit.0 != index
                || !begin.is_some_and(|state| matches!(state.operations.as_slice(),
                    [TaskOp::ScopeExitBegin { exit, retain }] if *exit == descriptor.exit && *retain == descriptor.retain))
                || !end.is_some_and(|state| matches!(state.operations.as_slice(),
                    [TaskOp::ScopeExitEnd { exit }] if *exit == descriptor.exit))
                || exits.state_operations.get(descriptor.begin.0) != Some(&None)
                || exits.state_operations.get(descriptor.end.0) != Some(&Some(descriptor.exit))
            {
                return Err(unsupported("native task scope-exit plan disagrees with its markers"));
            }
        }
        // The verifier already bounded these lists. Recheck exported descriptors
        // before indexing or allocating from a hand-supplied internal plan.
        if frame.scopes.len() > TaskLimits::default().max_operations {
            return Err(unsupported(
                "native task scope plan exceeds its operation bound",
            ));
        }
        if !frame.scopes.is_empty()
            && (!exit_bridge
                || function
                    .states
                    .iter()
                    .any(|state| matches!(state.terminator, TaskTerminator::Complete { .. })))
        {
            return Err(unsupported("native scoped frames require typed Exit"));
        }
        let mut associated = 0u64;
        for (index, descriptor) in frame.scopes.iter().enumerate() {
            if descriptor.scope.0 != index
                || descriptor.task_mask & !task_mask != 0
                || descriptor.task_mask & associated != 0
            {
                return Err(unsupported(
                    "native task scope plan has invalid ownership masks",
                ));
            }
            associated |= descriptor.task_mask;
        }
        let mut declared = vec![false; frame.scopes.len()];
        for state in &function.states {
            for operation in &state.operations {
                if let TaskOp::ScopeEnter { scope, tasks } = operation {
                    let descriptor = frame.scopes.get(scope.0).ok_or_else(|| {
                        unsupported("native task scope declaration is missing from its plan")
                    })?;
                    if declared[scope.0] || tasks.len() > MAX_FRAME_SLOTS {
                        return Err(unsupported("native task scope declaration is not unique"));
                    }
                    let mut actual = 0u64;
                    for slot in tasks {
                        if slot.0 >= function.slots.len()
                            || task_mask & (1u64 << slot.0) == 0
                            || actual & (1u64 << slot.0) != 0
                        {
                            return Err(unsupported(
                                "native task scope declaration has invalid members",
                            ));
                        }
                        actual |= 1u64 << slot.0;
                    }
                    if actual != descriptor.task_mask {
                        return Err(unsupported(
                            "native task scope plan disagrees with its declaration",
                        ));
                    }
                    declared[scope.0] = true;
                }
            }
            if let TaskTerminator::ScopeDrain {
                scope,
                ready,
                cleanup,
            } = state.terminator
            {
                if frame.scopes.get(scope.0).is_none()
                    || ready.0 >= function.states.len()
                    || cleanup.0 >= function.states.len()
                {
                    return Err(unsupported(
                        "native task scope request has an invalid descriptor",
                    ));
                }
            }
        }
        if declared.iter().any(|seen| !seen) {
            return Err(unsupported(
                "native task scope plan contains an undeclared scope",
            ));
        }
        Ok(())
    }

    fn slot_type(&self, slot: SlotId) -> KuResult<&IrType> {
        let slot = self
            .function
            .slots
            .get(slot.0)
            .ok_or_else(|| unsupported("native task operation references a missing slot"))?;
        match &slot.ty {
            TaskSlotType::Value { ty, .. } => Ok(ty),
            TaskSlotType::Task { result } => Ok(result),
            TaskSlotType::Callable { .. } => {
                Err(unsupported("callable identity is not an ordinary Value"))
            }
        }
    }

    fn emit_record_field_clone(
        &self,
        out: &mut COutput,
        ty: &IrType,
        source: &str,
        destination: &str,
    ) -> KuResult<()> {
        match ty {
            IrType::Str => {
                out.push_str(&format!("  {{ uint32_t cloned=ku_task_host_clone_string((KuTaskAdapterHostV1*)clock->host,{source},&{destination});\n"));
                self.emit_string_allocation_check(out, "cloned")?;
                out.push_str("  }\n");
            }
            IrType::Nullable(inner) if super::is_c_owned_type(inner) => {
                out.push_str(&format!(
                    "  {destination}.is_null={source}.is_null;\n  if (!{source}.is_null) {{\n"
                ));
                self.emit_record_field_clone(
                    out,
                    inner,
                    &format!("{source}.value"),
                    &format!("{destination}.value"),
                )?;
                out.push_str("  }\n");
            }
            IrType::Named(name) if crate::ir::task::record_type(ty) => {
                let layout = self
                    .layouts
                    .structs
                    .iter()
                    .find(|layout| layout.name == *name)
                    .ok_or_else(|| unsupported("missing Task field clone layout"))?;
                for field in &layout.fields {
                    let member = super::c_ident(&field.name);
                    self.emit_record_field_clone(
                        out,
                        &field.ty,
                        &format!("{source}.{member}"),
                        &format!("{destination}.{member}"),
                    )?;
                }
            }
            _ => out.push_str(&format!("  {destination}={source};\n")),
        }
        out.check()
    }

    fn owns_slot(&self, slot: SlotId) -> bool {
        match &self.function.slots[slot.0].ty {
            TaskSlotType::Task { .. } => true,
            TaskSlotType::Callable { .. } => true,
            TaskSlotType::Value { ty, borrowed } => {
                !*borrowed
                    && (matches!(ty, IrType::Str | IrType::Result(_))
                        || (crate::ir::task::nullable_leaf(ty) && super::is_c_owned_type(ty))
                        || crate::ir::task::stored_array(ty)
                        || crate::ir::task::pg_params_array(ty)
                        || crate::ir::task::error_type(ty)
                        || crate::ir::task::local_bytes_type(ty)
                        || crate::ir::task::local_net_type(ty)
                        || crate::ir::task::local_pg_type(ty)
                        || crate::ir::task::local_json_type(ty)
                        || crate::ir::task::http_type(ty)
                        || crate::ir::task::record_type(ty)
                        || crate::ir::task::nullable_record(ty)
                        || crate::ir::task::enum_name(ty).is_some())
            }
        }
    }

    fn task_slot(&self, slot: SlotId) -> bool {
        self.task_mask & (1u64 << slot.0) != 0
    }

    fn cached_scalar(&self, slot: SlotId) -> bool {
        self.persistent.contains(&slot.0)
            && matches!(
                self.function.slots[slot.0].ty,
                TaskSlotType::Value {
                    ty: IrType::Int | IrType::Bool | IrType::Null,
                    borrowed: false
                }
            )
    }

    fn place(&self, slot: SlotId) -> String {
        if self.scalar_cache_active.get() && self.cached_scalar(slot) {
            format!("cached_{}", slot.0)
        } else if self.persistent.contains(&slot.0) {
            format!("frame->s_{}", slot.0)
        } else {
            format!("slot_{}", slot.0)
        }
    }

    fn bitmap(&self, slot: SlotId) -> &'static str {
        if self.scalar_init_cache_active.get() && self.cached_scalar(slot) {
            "__ku_copy_initialized"
        } else if self.persistent.contains(&slot.0) {
            "frame->header.initialized"
        } else {
            "local_initialized"
        }
    }

    fn bit(slot: SlotId) -> String {
        format!("(UINT64_C(1) << {})", slot.0)
    }

    fn set_init(&self, out: &mut COutput, slot: SlotId, initialized: bool) {
        if let Some(mut transfer) = self.loop_init_transfer.get() {
            transfer.record(1u64 << slot.0, self.cached_scalar(slot), initialized);
            self.loop_init_transfer.set(Some(transfer));
            return;
        }
        out.push_str(&format!(
            "  {} {} {};\n",
            self.bitmap(slot),
            if initialized { "|=" } else { "&= ~" },
            Self::bit(slot)
        ));
    }

    fn emit(&self, out: &mut COutput) -> KuResult<()> {
        let prefix = &self.prefix;
        let frame_type = &self.frame_type;
        out.push_str(&format!(
            "typedef struct {frame_type} {{\n  KuTaskFrameHeaderV1 header;\n"
        ));
        if !self.scope_exits.operations.is_empty() {
            // Private generated frame storage; the shared frame ABI is unchanged.
            out.push_str(
                "  uint32_t scope_exit_active;\n  uint64_t scope_exit_id, scope_exit_deadline;\n",
            );
        }
        if !self.finally.state_cleanup.is_empty() {
            out.push_str(
                "  uint32_t finally_unwind_active;\n  uint64_t finally_unwind_deadline;\n",
            );
        }
        for (index, slot) in self.function.slots.iter().enumerate() {
            out.check()?;
            if self.persistent.contains(&index) {
                let ty = match &slot.ty {
                    TaskSlotType::Value { ty, .. } => c_type(ty)?,
                    TaskSlotType::Task { .. } => "KuTaskValueV1".to_string(),
                    TaskSlotType::Callable { .. } => "uint32_t".to_string(),
                };
                out.push_str(&format!("  {ty} s_{index};\n"));
            }
        }
        out.push_str(&format!(
            "  {} result;\n}} {frame_type};\n\
             static size_t {prefix}_size(void) {{ return sizeof({frame_type}); }}\n\
             static size_t {prefix}_align(void) {{ return KU_TASK_FRAME_ALIGNOF({frame_type}); }}\n",
            c_type(&self.function.result)?
        ));
        self.emit_scope_descriptors(out)?;
        self.emit_finally_helpers(out)?;
        self.emit_check(out);
        self.emit_scope_helpers(out)?;
        self.emit_init(out)?;
        self.emit_drive(out)?;
        self.emit_resume(out);
        self.emit_finish_finally(out)?;
        self.emit_finish_exit_values(out)?;
        self.emit_terminate(out)?;
        self.emit_take_result(out)?;
        self.emit_destroy(out)?;
        out.check()
    }

    fn emit_scope_descriptors(&self, out: &mut COutput) -> KuResult<()> {
        if self.scopes.is_empty() {
            return Ok(());
        }
        let prefix = &self.prefix;
        for (index, state) in self.function.states.iter().enumerate() {
            out.check()?;
            if let TaskTerminator::ScopeDrain {
                scope,
                ready,
                cleanup,
            } = state.terminator
            {
                let descriptor = &self.scopes[scope.0];
                out.push_str(&format!(
                    "static const KuTaskFrameScopeDescriptorV1 {prefix}_scope_{index} = {{ UINT64_C({scope_id}), UINT64_C({mask}), {index}u, {ready}u, {cleanup}u }};\n",
                    scope_id = descriptor.scope.0,
                    mask = descriptor.task_mask,
                    ready = ready.0,
                    cleanup = cleanup.0,
                ));
            }
        }
        out.push_str(&format!(
            "static const KuTaskFrameScopeDescriptorV1* {prefix}_scope_lookup(uint32_t state) {{\n  switch (state) {{\n"
        ));
        for (index, state) in self.function.states.iter().enumerate() {
            out.check()?;
            if matches!(state.terminator, TaskTerminator::ScopeDrain { .. }) {
                out.push_str(&format!(
                    "    case {index}u: return &{prefix}_scope_{index};\n"
                ));
            }
        }
        out.push_str("    default: return NULL;\n  }\n}\n");
        out.check()
    }

    fn emit_finally_helpers(&self, out: &mut COutput) -> KuResult<()> {
        if self.finally.state_cleanup.is_empty() {
            return Ok(());
        }
        if self.finally.state_cleanup.len() != self.function.states.len()
            || self.finally.regions.len() != self.function.states.len()
            || self.finally.region_slots.len() != self.function.states.len()
        {
            return Err(unsupported("native finally plan has invalid dimensions"));
        }
        out.push_str(&format!(
            "static uint32_t {}_finally_cleanup(uint32_t state) {{\n  switch (state) {{\n",
            self.prefix
        ));
        for (state, cleanup) in self.finally.state_cleanup.iter().enumerate() {
            if let Some(cleanup) = cleanup {
                if cleanup.0 >= self.function.states.len() {
                    return Err(unsupported(
                        "native finally plan references a missing state",
                    ));
                }
                out.push_str(&format!("  case {state}u: return {}u;\n", cleanup.0));
            }
        }
        out.push_str("  default: return UINT32_MAX;\n  }\n}\n");
        Ok(())
    }

    fn emit_scope_helpers(&self, out: &mut COutput) -> KuResult<()> {
        if self.scopes.is_empty() {
            return Ok(());
        }
        let prefix = &self.prefix;
        let frame_type = &self.frame_type;
        out.check()?;
        out.push_str(&format!(
            r#"/* Non-owning static descriptor: output is a complete NULL-initialized
 * pointer slot. The exclusive raw caller also keeps it disjoint from every
 * Owned deep allocation; a frame interval check is not a hostile-pointer oracle. */
static uint32_t {prefix}_scope_request(void* storage, size_t bytes, uint32_t abi,
    const KuTaskFrameScopeDescriptorV1** output) {{
  uint32_t checked = {prefix}_check(storage, bytes, abi);
  if (checked != KU_TASK_FRAME_OK) return checked;
  if (!ku_task_frame_storage_valid(output, sizeof(*output), sizeof(*output),
          KU_TASK_FRAME_ALIGNOF(const KuTaskFrameScopeDescriptorV1*))
      || ku_task_frame_ranges_overlap(storage, bytes, output, sizeof(*output)))
    return KU_TASK_FRAME_INVALID_ARGUMENT;
  if (*output) return KU_TASK_FRAME_INVALID_ARGUMENT;
  {frame_type}* frame = ({frame_type}*)storage;
  if (frame->header.status != KU_TASK_FRAME_SCOPE_REQUEST) return KU_TASK_FRAME_INVALID_STATE;
  const KuTaskFrameScopeDescriptorV1* descriptor = {prefix}_scope_lookup(frame->header.state);
  if (!descriptor) return KU_TASK_FRAME_INVALID_STATE;
  *output = descriptor;
  return KU_TASK_FRAME_OK;
}}
/* Only the generated adapter supplies the actual successful end/empty witness.
 * No user code, clock, drop, control transition or recursive drive occurs here. */
static uint32_t {prefix}_scope_continue(void* storage, size_t bytes, uint32_t abi,
    uint64_t expected_scope_id) {{
  const KuTaskFrameScopeDescriptorV1* descriptor = NULL;
  uint32_t checked = {prefix}_scope_request(storage, bytes, abi, &descriptor);
  if (checked != KU_TASK_FRAME_OK) return checked;
  {frame_type}* frame = ({frame_type}*)storage;
  if (descriptor->scope_id != expected_scope_id
      || (frame->header.initialized & descriptor->task_mask))
    return KU_TASK_FRAME_INVALID_STATE;
  frame->header.state = descriptor->ready_state;
  frame->header.cleanup_state = UINT32_MAX;
  frame->header.status = KU_TASK_FRAME_PENDING;
  return KU_TASK_FRAME_OK;
}}
/* The adapter supplies a real scope-timeout witness and its original absolute D.
 * This helper never reads time or manufactures cancellation authority. */
static uint32_t {prefix}_scope_timeout(void* storage, size_t bytes, uint32_t abi,
    uint64_t expected_scope_id, uint64_t original_deadline) {{
  const KuTaskFrameScopeDescriptorV1* descriptor = NULL;
  uint32_t checked = {prefix}_scope_request(storage, bytes, abi, &descriptor);
  if (checked != KU_TASK_FRAME_OK) return checked;
  if (original_deadline == UINT64_MAX) return KU_TASK_FRAME_INVALID_ARGUMENT;
  {frame_type}* frame = ({frame_type}*)storage;
  if (descriptor->scope_id != expected_scope_id || frame->header.result_initialized)
    return KU_TASK_FRAME_INVALID_STATE;
"#
        ));
        if !self.exit_bridge {
            out.push_str("  return KU_TASK_FRAME_INVALID_STATE;\n}\n");
            return out.check();
        }
        let IrType::Result(inner) = &self.function.result else {
            return Err(unsupported("scope timeout requires Result"));
        };
        out.push_str(&format!(
            "  frame->result = ({}){{ false, {}, ku_error_make(ku_string_static((const uint8_t*)\"task\",4),ku_string_static((const uint8_t*)\"shutdown_timeout\",16),ku_string_static((const uint8_t*)\"owned child cleanup deadline expired\",36)) }};\n",
            c_type(&self.function.result)?,
            c_zero_initializer(inner)?,
        ));
        out.push_str(
            "  frame->header.result_initialized = 1;\n\
               frame->header.exit_class = KU_TASK_EXIT_RUNTIME_FAILURE;\n\
               frame->header.has_exit_deadline = 1;\n\
               frame->header.exit_deadline = original_deadline;\n",
        );
        self.emit_exit_staged(out);
        out.push_str("}\n");
        out.check()
    }

    fn emit_check(&self, out: &mut COutput) {
        let prefix = &self.prefix;
        let frame_type = &self.frame_type;
        let scope_check = if self.scopes.is_empty() {
            // No scope helper symbols or lookup are emitted in this function.
            "if (frame->header.status == KU_TASK_FRAME_SCOPE_REQUEST) return KU_TASK_FRAME_INVALID_STATE;".to_string()
        } else {
            format!(
                "if (frame->header.status == KU_TASK_FRAME_SCOPE_REQUEST) {{\n\
                   const KuTaskFrameScopeDescriptorV1* descriptor = {prefix}_scope_lookup(frame->header.state);\n\
                   if (!descriptor || descriptor->request_state != frame->header.state || frame->header.cleanup_state != descriptor->cleanup_state || frame->header.result_initialized || frame->header.exit_class || frame->header.has_exit_deadline || frame->header.exit_deadline || frame->header.cleanup_deadline_ms || frame->header.cleanup_timed_out) return KU_TASK_FRAME_INVALID_STATE;\n\
                 }}"
            )
        };
        let finally_check = if self.finally.state_cleanup.is_empty() {
            String::new()
        } else {
            "if (frame->finally_unwind_active > 1u || (!frame->finally_unwind_active && frame->finally_unwind_deadline) || (frame->finally_unwind_active && frame->finally_unwind_deadline == UINT64_MAX)) return KU_TASK_FRAME_INVALID_STATE;".to_string()
        };
        let staged_cleanup_check = if self.finally.state_cleanup.is_empty() {
            "frame->header.cleanup_state != UINT32_MAX".to_string()
        } else {
            format!("(frame->header.cleanup_state != UINT32_MAX && (frame->header.exit_class != KU_TASK_EXIT_RUNTIME_FAILURE || !frame->header.has_exit_deadline || frame->header.cleanup_state != {prefix}_finally_cleanup(frame->header.state)))")
        };
        let scope_exit_check = if self.scope_exits.operations.is_empty() {
            String::new()
        } else {
            format!("if (frame->scope_exit_active > 1u || (!frame->scope_exit_active && (frame->scope_exit_id || frame->scope_exit_deadline)) || (frame->scope_exit_active && (frame->scope_exit_id >= {}u || frame->scope_exit_deadline == UINT64_MAX))) return KU_TASK_FRAME_INVALID_STATE;", self.scope_exits.operations.len())
        };
        out.push_str(&format!(
            "static uint32_t {prefix}_check(void* storage, size_t bytes, uint32_t abi) {{\n\
               if (abi != KU_TASK_FRAME_ABI_VERSION) return KU_TASK_FRAME_ABI_MISMATCH;\n\
               if (sizeof({frame_type}) > {MAX_FRAME_BYTES}u) return KU_TASK_FRAME_LIMIT;\n\
               if (!ku_task_frame_storage_valid(storage, bytes, sizeof({frame_type}), {prefix}_align())) return KU_TASK_FRAME_INVALID_STORAGE;\n\
               {frame_type}* frame = ({frame_type}*)storage;\n\
               if (frame->header.abi_version != KU_TASK_FRAME_ABI_VERSION) return KU_TASK_FRAME_ABI_MISMATCH;\n\
               if (frame->header.storage_size != sizeof({frame_type}) || frame->header.function_id != UINT64_C({id})) return KU_TASK_FRAME_INVALID_STORAGE;\n\
               if (frame->header.running || (frame->header.status > KU_TASK_FRAME_TIMED_OUT && frame->header.status != KU_TASK_FRAME_EXIT_STAGED && frame->header.status != KU_TASK_FRAME_SCOPE_REQUEST)) return KU_TASK_FRAME_INVALID_STATE;\n\
               if (frame->header.status == KU_TASK_FRAME_EXIT_STAGED && (!{exit_bridge} || frame->header.result_initialized != 1u || {staged_cleanup_check} || (frame->header.exit_class != KU_TASK_EXIT_USER_RESULT && frame->header.exit_class != KU_TASK_EXIT_RUNTIME_FAILURE) || frame->header.has_exit_deadline > 1u || (!frame->header.has_exit_deadline && frame->header.exit_deadline) || (frame->header.has_exit_deadline && frame->header.exit_deadline == UINT64_MAX) || (frame->header.exit_class == KU_TASK_EXIT_USER_RESULT && (frame->header.has_exit_deadline || frame->header.exit_deadline)))) return KU_TASK_FRAME_INVALID_STATE;\n\
               if (frame->header.state >= {states}u || (frame->header.cleanup_state != UINT32_MAX && frame->header.cleanup_state >= {states}u)) return KU_TASK_FRAME_INVALID_STATE;\n\
               {scope_check}\n\
               {scope_exit_check}\n\
               {finally_check}\n\
               return KU_TASK_FRAME_OK;\n\
             }}\n",
            id = self.function.id.0,
            states = self.function.states.len(),
            exit_bridge = if self.exit_bridge { "1" } else { "0" }
        ));
    }

    fn emit_init(&self, out: &mut COutput) -> KuResult<()> {
        let prefix = &self.prefix;
        let frame_type = &self.frame_type;
        for parameter in self.callable_parameters {
            out.push_str(&format!(
                "static int {prefix}_callable_{}(uint32_t identity) {{\n  switch(identity) {{\n",
                parameter.slot.0
            ));
            for target in &parameter.targets {
                out.push_str(&format!("    case {}u: return 1;\n", target.0));
            }
            out.push_str("    default: return 0;\n  }\n}\n");
        }
        out.push_str(&format!(
            "static uint32_t {prefix}_init(void* storage, size_t bytes, uint32_t abi"
        ));
        for (index, slot) in self.function.parameters.iter().enumerate() {
            out.push_str(&format!(
                ", {}* arg_{index}",
                super::task_adapter::parameter_c_type(&self.function.slots[slot.0].ty)?
            ));
        }
        out.push_str(&format!(
            ") {{\n\
               if (abi != KU_TASK_FRAME_ABI_VERSION) return KU_TASK_FRAME_ABI_MISMATCH;\n\
               if (sizeof({frame_type}) > {MAX_FRAME_BYTES}u) return KU_TASK_FRAME_LIMIT;\n\
               if (!ku_task_frame_storage_valid(storage, bytes, sizeof({frame_type}), {prefix}_align())) return KU_TASK_FRAME_INVALID_STORAGE;\n\
               if (!ku_task_frame_zero_bytes(storage, sizeof({frame_type}))) return KU_TASK_FRAME_INVALID_STATE;\n"
        ));
        // All argument checks precede the first write/move. Header disjointness
        // is checked here; disjoint deep owned payloads remain the raw caller's
        // responsibility, just as for the existing generated native value ABI.
        for (index, slot) in self.function.parameters.iter().enumerate() {
            let ty = super::task_adapter::parameter_c_type(&self.function.slots[slot.0].ty)?;
            out.push_str(&format!(
                "  if (!ku_task_frame_storage_valid(arg_{index}, sizeof({ty}), sizeof({ty}), KU_TASK_FRAME_ALIGNOF({ty})) || ku_task_frame_ranges_overlap(storage, bytes, arg_{index}, sizeof({ty}))) return KU_TASK_FRAME_INVALID_ARGUMENT;\n"
            ));
            for (previous, previous_slot) in self.function.parameters[..index].iter().enumerate() {
                if self.owns_slot(*slot) || self.owns_slot(*previous_slot) {
                    let previous_ty = super::task_adapter::parameter_c_type(
                        &self.function.slots[previous_slot.0].ty,
                    )?;
                    out.push_str(&format!(
                        "  if (ku_task_frame_ranges_overlap(arg_{index}, sizeof({ty}), arg_{previous}, sizeof({previous_ty}))) return KU_TASK_FRAME_INVALID_ARGUMENT;\n"
                    ));
                }
            }
        }
        for (index, slot) in self.function.parameters.iter().enumerate() {
            out.push_str(&super::task_adapter::enum_parameter_check(
                self.layouts,
                &self.function.slots[slot.0].ty,
                index,
                "KU_TASK_FRAME_INVALID_ARGUMENT",
            )?);
            if matches!(
                self.function.slots[slot.0].ty,
                TaskSlotType::Callable { .. }
            ) {
                out.push_str(&format!("  if (!{prefix}_callable_{}(*arg_{index})) return KU_TASK_FRAME_INVALID_ARGUMENT;\n", slot.0));
            }
        }
        out.push_str(&format!(
            "  {frame_type}* frame = ({frame_type}*)storage;\n\
               frame->header.abi_version = KU_TASK_FRAME_ABI_VERSION;\n\
               frame->header.storage_size = sizeof({frame_type});\n\
               frame->header.function_id = UINT64_C({id});\n\
               frame->header.state = {entry}u;\n\
               frame->header.cleanup_state = UINT32_MAX;\n",
            id = self.function.id.0,
            entry = self.function.entry.0
        ));
        for (index, slot) in self.function.parameters.iter().enumerate() {
            out.push_str(&format!(
                "  {} = {};\n",
                self.place(*slot),
                super::task_adapter::parameter_move(
                    &self.function.slots[slot.0].ty,
                    &format!("(*arg_{index})")
                )?
            ));
            self.set_init(out, *slot, true);
        }
        out.push_str("  return KU_TASK_FRAME_OK;\n}\n");
        Ok(())
    }

    // A local proof for one drive invocation, not a cached charge or a general
    // ownership analysis. Unknown operations are deliberately non-scalar.
    fn scalar_charge_state(&self, state: &crate::ir::task::TaskState) -> bool {
        let scalar = |slot: SlotId| {
            matches!(
                self.function.slots[slot.0].ty,
                TaskSlotType::Value {
                    ty: IrType::Int | IrType::Bool | IrType::Null,
                    borrowed: false,
                }
            )
        };
        let operations = state.operations.iter().all(|operation| match operation {
            TaskOp::Init { dst, value } => {
                scalar(*dst)
                    && matches!(
                        value,
                        TaskConstant::Int(_) | TaskConstant::Bool(_) | TaskConstant::Null
                    )
            }
            TaskOp::Copy { dst, src } | TaskOp::Move { dst, src } => scalar(*dst) && scalar(*src),
            TaskOp::Unary { dst, src, .. } => scalar(*dst) && scalar(*src),
            TaskOp::Binary {
                dst, left, right, ..
            } => scalar(*dst) && scalar(*left) && scalar(*right),
            TaskOp::Read { slot } => scalar(*slot),
            // Scalar drops only clear their initialized bit; no destructor or
            // allocation host is emitted for these exact types.
            TaskOp::Drop { slot } | TaskOp::DropIfInit { slot } => scalar(*slot),
            // This verified lexical annotation emits no runtime operation.
            TaskOp::ScopeEnter { tasks, .. } => tasks.is_empty(),
            _ => false,
        });
        operations
            && match &state.terminator {
                TaskTerminator::Jump { .. } | TaskTerminator::Suspend { .. } => true,
                TaskTerminator::Branch { condition, .. } => scalar(*condition),
                // The cooperative empty-manifest continuation only changes
                // frame control fields; its separate Value drops are TaskOps.
                TaskTerminator::ScopeDrain { scope, .. } => self.scopes[scope.0].task_mask == 0,
                _ => false,
            }
    }

    // A verified scalar edge cannot call user code, allocate, publish a Task or
    // touch an owned payload. Keep its control flow visible to the C optimizer
    // instead of storing/reloading a state number through the shared switch.
    // Finally regions and borrowed temporaries retain the general dispatcher.
    fn scalar_direct_state(&self, index: usize) -> bool {
        self.cooperative
            && self.hosted
            && self.finally.state_cleanup.is_empty()
            && !self
                .function
                .slots
                .iter()
                .any(|slot| matches!(slot.ty, TaskSlotType::Value { borrowed: true, .. }))
            && self.scalar_charge_state(&self.function.states[index])
    }

    fn emit_transition(&self, out: &mut COutput, target: usize) {
        if self.scalar_direct_state(target) {
            let label = if self.range_fast.get() {
                "range"
            } else {
                "scalar"
            };
            out.push_str(&format!("  goto ku_task_{label}_check_{target};\n"));
        } else {
            out.push_str(&format!(
                "  frame->header.state = {target}u;\n  goto ku_task_dispatch;\n"
            ));
        }
    }

    fn emit_scalar_checkpoint(&self, out: &mut COutput, state: usize) {
        let phase = if self.scalar_cache_active.get() {
            "if (!__ku_scalar_phase) __ku_scalar_phase=&((KuTaskAdapterHostV1*)clock->host)->control->phase;\nif (ku_task_control_atomic_load(__ku_scalar_phase)!=KU_TASK_CONTROL_LIVE)"
        } else {
            "if (ku_task_control_atomic_load(&((KuTaskAdapterHostV1*)clock->host)->control->phase)!=KU_TASK_CONTROL_LIVE)"
        };
        let label = if self.range_fast.get() {
            "range"
        } else {
            "scalar"
        };
        out.push_str(&format!("ku_task_{label}_check_{state}:;\n"));
        self.emit_scalar_region_header_flush(out);
        out.push_str(&format!(
            "if (cleanup) {{ frame->header.state={state}u; goto ku_task_dispatch; }}\n\
             {phase} {{\n\
               frame->header.state={state}u; frame->header.cleanup_state=UINT32_MAX;\n\
               frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING;\n\
             }}\n"
        ));
        self.emit_reservation_operation_guard(out, state);
        out.push_str(&format!(
            "  if (!__ku_dispatch_budget) {{\n\
               KuTaskAdapterHostV1* bank_host=(KuTaskAdapterHostV1*)clock->host;\n\
               if (!ku_task_driver_compute_borrow_bank(bank_host->ticket,bank_host->control)) {{\n\
                 frame->header.state={state}u;\n\
                 ku_task_driver_note_quantum_yield(bank_host->ticket,bank_host->control,__ku_charge_unchanged);\n\
                 frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING;\n\
               }}\n  __ku_dispatch_budget=64u;\n  }}\n"
        ));
        if self.scalar_cache_active.get() {
            self.emit_scalar_loop_entry(out, state, false);
            if let Some(region) = self.scalar_regions.at_entry(state).filter(|region| {
                !self.range_fast.get()
                    || region.states.iter().all(|&state| {
                        self.range_plan
                            .as_ref()
                            .is_some_and(|plan| plan.states[state])
                    })
            }) {
                // No speculative fuel charge: the guard proves that every
                // possible path to the next cut fits. Each executed state
                // decrements only the local remaining count; a checked error
                // therefore charges precisely its prefix. Small tails keep
                // the original phase-before-unit precise fallback below.
                let mask = self.scalar_cache_mask.get();
                out.push_str(&format!(
                    "  if (__ku_dispatch_budget>={}u && (!__ku_reservation_open || __ku_reservation_ops<=KU_TASK_DRIVER_COMPUTE_MAX_OPERATIONS-{}u)) {{\n\
                       if (!__ku_copy_init_active) {{ __ku_copy_initialized=frame->header.initialized & UINT64_C({mask}); __ku_copy_init_active=1; }}\n\
                       goto ku_task_region_{label}_state_{state};\n  }}\n",
                    region.max_path_states, region.operations+region.states.len()
                ));
            }
        }
        out.push_str("  --__ku_dispatch_budget;\n");
    }

    fn emit_compute_close(&self, out: &mut COutput) {
        if self.cooperative && self.hosted {
            out.push_str("  if (!cleanup && clock->host) { KuTaskAdapterHostV1* bank_host=(KuTaskAdapterHostV1*)clock->host; ku_task_driver_compute_close_banks(bank_host->ticket,bank_host->control); }\n");
        }
    }

    fn emit_compute_report(&self, out: &mut COutput) {
        if self.cooperative && self.hosted {
            out.push_str("  if (!cleanup && clock->host) { KuTaskAdapterHostV1* bank_host=(KuTaskAdapterHostV1*)clock->host; if (reservation_mode) ku_task_driver_compute_report_reservation(bank_host->ticket,bank_host->control,reservation_units,reservation_operations); else if (remaining_budget<=64u) ku_task_driver_compute_report_states(bank_host->ticket,bank_host->control,64u-remaining_budget); }\n");
        }
    }

    fn reservation_supported(&self) -> bool {
        self.cooperative && self.hosted && self.scalar_cache_active.get()
    }

    fn emit_reservation_yield(&self, out: &mut COutput, state: Option<usize>) {
        if let Some(state) = state {
            out.push_str(&format!("  frame->header.state={state}u;\n"));
        }
        out.push_str("  { KuTaskAdapterHostV1* reserve_host=(KuTaskAdapterHostV1*)clock->host; ku_task_driver_note_quantum_yield(reserve_host->ticket,reserve_host->control,__ku_charge_unchanged); }\n  frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING;\n");
    }

    fn emit_reservation_operation_guard(&self, out: &mut COutput, state: usize) {
        if !self.reservation_supported() {
            return;
        }
        let operations = self.function.states[state].operations.len() + 1;
        out.push_str(&format!("  if (__ku_reservation_open && ({}u>KU_TASK_DRIVER_COMPUTE_PHASE_OPERATIONS || __ku_reservation_ops>KU_TASK_DRIVER_COMPUTE_MAX_OPERATIONS-{}u)) {{\n",operations,operations));
        // A bounded operation-cap yield can continue into another reservation
        // only when that next state is itself reservable. An oversized pure
        // state would skip reserve_begin's fresh check on the next callback;
        // end the whole private slice before handing it to the exact fallback.
        out.push_str(&format!(
            "  if ({operations}u>KU_TASK_DRIVER_COMPUTE_PHASE_OPERATIONS) __ku_charge_unchanged=0;\n"
        ));
        self.emit_reservation_yield(out, Some(state));
        out.push_str("  }\n");
    }

    fn emit_reservation_close(&self, out: &mut COutput, error: bool) {
        if !self.reservation_supported() {
            return;
        }
        out.push_str("  if (__ku_reservation_open) {\n    size_t used=__ku_reservation_base+__ku_reservation_limit-__ku_dispatch_budget;\n    KuTaskAdapterHostV1* reserve_host=(KuTaskAdapterHostV1*)clock->host;\n    int observed=ku_task_driver_compute_reservation_boundary(reserve_host->ticket,reserve_host->control,used,__ku_reservation_ops);\n    __ku_reservation_open=0; __ku_reservation_base=used;\n    __ku_reservation_limit=used ? (used%64u ? 64u-used%64u : 0u) : 64u;\n    __ku_dispatch_budget=__ku_reservation_limit;\n");
        if error {
            out.push_str("    (void)observed; /* An existing arithmetic error is not replaced by a later clock/phase observation. */\n");
        } else {
            out.push_str("    __ku_charge_unchanged=0; /* A real nonpure boundary ends this entire private slice even when its exact bank tail is zero. */\n");
            out.push_str("    if (!observed || !__ku_dispatch_budget) {\n");
            self.emit_reservation_yield(out, None);
            out.push_str("    }\n");
        }
        out.push_str("  }\n");
    }

    fn emit_reservation_state_operations(&self, out: &mut COutput, operations: usize) {
        if self.reservation_supported() {
            out.push_str(&format!(
                "  if (__ku_reservation_open) __ku_reservation_ops+={operations}u;\n"
            ));
        }
    }

    fn emit_loop_init_transfer(&self, out: &mut COutput, transfer: CopyInitTransfer) {
        for (bitmap, gen, kill) in [
            (
                "__ku_copy_initialized",
                transfer.cached_gen,
                transfer.cached_kill,
            ),
            ("local_initialized", transfer.local_gen, transfer.local_kill),
        ] {
            if gen | kill != 0 {
                out.push_str(&format!(
                    "  {bitmap}=({bitmap} & ~UINT64_C({kill})) | UINT64_C({gen});\n"
                ));
            }
        }
    }

    fn loop_variant_proved(&self, region: &scalar_region::ScalarLoop) -> bool {
        !self.range_fast.get()
            || region.states.iter().all(|&state| {
                self.range_plan
                    .as_ref()
                    .is_some_and(|plan| plan.states[state])
            })
    }

    fn emit_scalar_loop_entry(&self, out: &mut COutput, state: usize, charged: bool) {
        if !self.loop_active.get() {
            return;
        }
        let Some(region) = self.scalar_loops.at_header(state) else {
            return;
        };
        if !self.loop_variant_proved(region) {
            return;
        }
        let label = if self.range_fast.get() {
            "range"
        } else {
            "scalar"
        };
        let mask = self.scalar_cache_mask.get();
        let minimum = region.max_path_states * 2 - usize::from(charged);
        out.push_str(&format!(
            "  if (!cleanup && __ku_dispatch_budget>={minimum}u && (!__ku_reservation_open || __ku_reservation_ops<=KU_TASK_DRIVER_COMPUTE_MAX_OPERATIONS-{}u)) {{\n", region.max_path_operations*2
        ));
        if charged {
            out.push_str("  ++__ku_dispatch_budget;\n");
        }
        out.push_str(&format!(
            "  if (!__ku_copy_init_active) {{ __ku_copy_initialized=frame->header.initialized & UINT64_C({mask}); __ku_copy_init_active=1; }}\n\
               goto ku_task_loop_{label}_{state};\n  }}\n"
        ));
    }

    fn emit_scalar_loop_dispatch_entry(&self, out: &mut COutput, state: usize) {
        if !self.loop_active.get()
            || !self.scalar_cache_active.get()
            || self.scalar_loops.at_header(state).is_none()
        {
            return;
        }
        for range_fast in [false, true] {
            if range_fast && !self.range_active.get() {
                continue;
            }
            self.range_fast.set(range_fast);
            if self.range_active.get() {
                out.push_str(if range_fast {
                    "  if (__ku_range_fast) {\n"
                } else {
                    "  if (!__ku_range_fast) {\n"
                });
            }
            self.emit_scalar_loop_entry(out, state, true);
            if self.range_active.get() {
                out.push_str("  }\n");
            }
        }
        self.range_fast.set(false);
    }

    fn emit_scalar_loop_transition(
        &self,
        out: &mut COutput,
        region: &scalar_region::ScalarLoop,
        target: usize,
        block_cost: usize,
    ) {
        let label = if self.range_fast.get() {
            "range"
        } else {
            "scalar"
        };
        if target == region.header {
            out.push_str(&format!(
                "  __ku_dispatch_budget-=__ku_loop_cost+{block_cost}u;\n  continue;\n"
            ));
        } else if region.states.binary_search(&target).is_ok() {
            out.push_str(&format!(
                "  __ku_loop_cost+={block_cost}u;\n  goto ku_task_loop_{label}_{}_state_{target};\n", region.header
            ));
        } else {
            out.push_str(&format!(
                "  __ku_dispatch_budget-=__ku_loop_cost+{block_cost}u;\n"
            ));
            if self.range_fast.get()
                && self.scalar_direct_state(target)
                && !self.range_plan.as_ref().unwrap().states[target]
            {
                out.push_str(&format!("  goto ku_task_scalar_check_{target};\n"));
            } else {
                self.emit_transition(out, target);
            }
        }
    }

    /// A deliberately small induction recognizer over verified typed states.
    /// The ordinary outlined loop remains the fallback. No arithmetic is
    /// reassociated, and the caller's one whole-drive range proof is retained.
    fn outline_canonical_trip(
        &self,
        region: &scalar_region::ScalarLoop,
        linear: &scalar_region::LinearLoop,
    ) -> Option<CanonicalTrip> {
        if !linear.body_when_true {
            return None;
        }
        let TaskTerminator::Branch { condition, .. } =
            self.function.states[region.header].terminator
        else {
            return None;
        };
        let mut aliases = (0..self.function.slots.len())
            .map(|i| self.cached_scalar(SlotId(i)).then_some(SlotId(i)))
            .collect::<Vec<_>>();
        let mut trip = None;
        for operation in &self.function.states[region.header].operations {
            match *operation {
                TaskOp::Read { .. } => {}
                TaskOp::Copy { dst, src } if !self.cached_scalar(dst) && dst != condition => {
                    aliases[dst.0] = Some(aliases[src.0]?);
                }
                TaskOp::Binary {
                    dst,
                    left,
                    right,
                    op: TaskBinaryOp::Less,
                } if dst == condition && !self.cached_scalar(dst) && trip.is_none() => {
                    let index = aliases[left.0]?;
                    let bound = aliases[right.0]?;
                    if index == bound
                        || self.slot_type(index).ok()? != &IrType::Int
                        || self.slot_type(bound).ok()? != &IrType::Int
                    {
                        return None;
                    }
                    trip = Some(CanonicalTrip { index, bound });
                    aliases[dst.0] = None;
                }
                // Header writes/clears to persistent values or any other
                // predicate could make a precomputed trip count observable.
                _ => return None,
            }
        }
        let trip = trip?;
        let mut values = vec![None; self.function.slots.len()];
        values[trip.index.0] = Some(TripValue::Index);
        let mut index_writes = 0usize;
        for &state in &linear.body {
            for operation in &self.function.states[state].operations {
                let (written, value, cleared) = match *operation {
                    TaskOp::Init { dst, ref value } => (
                        Some(dst),
                        matches!(value, TaskConstant::Int(1)).then_some(TripValue::One),
                        None,
                    ),
                    TaskOp::Copy { dst, src } => (Some(dst), values[src.0], None),
                    TaskOp::Move { dst, src } => (Some(dst), values[src.0], Some(src)),
                    TaskOp::Unary { dst, .. } => (Some(dst), None, None),
                    TaskOp::Binary {
                        dst,
                        left,
                        right,
                        op,
                    } => {
                        let next = op == TaskBinaryOp::Add
                            && matches!(
                                (values[left.0], values[right.0]),
                                (Some(TripValue::Index), Some(TripValue::One))
                                    | (Some(TripValue::One), Some(TripValue::Index))
                            );
                        (Some(dst), next.then_some(TripValue::Next), None)
                    }
                    TaskOp::Read { .. } => (None, None, None),
                    TaskOp::Drop { slot } | TaskOp::DropIfInit { slot } => (None, None, Some(slot)),
                    TaskOp::ScopeEnter { ref tasks, .. } if tasks.is_empty() => (None, None, None),
                    _ => return None,
                };
                if let Some(slot) = cleared {
                    if slot == trip.index || slot == trip.bound {
                        return None;
                    }
                    values[slot.0] = None;
                }
                if let Some(slot) = written {
                    if slot == trip.bound {
                        return None;
                    }
                    if slot == trip.index {
                        index_writes += 1;
                        if index_writes != 1 || value != Some(TripValue::Next) {
                            return None;
                        }
                    }
                    values[slot.0] = value;
                }
            }
        }
        (index_writes == 1).then_some(trip)
    }

    fn outline_plan(&self, region: &scalar_region::ScalarLoop) -> Option<LoopOutline> {
        if !self.loop_active.get() || !self.range_active.get() {
            return None;
        }
        let linear = region.linear(self.function)?;
        let range = self.range_plan.as_ref()?;
        let count = self.function.slots.len();
        let mut touched = vec![false; count];
        let mut written = vec![false; count];
        let mut inputs = vec![false; count];
        let mut transfer = CopyInitTransfer::default();
        let mut header_init = transfer;
        for state in std::iter::once(region.header).chain(linear.body.iter().copied()) {
            if !range.states[state] {
                return None;
            }
            for (operation_id, operation) in
                self.function.states[state].operations.iter().enumerate()
            {
                let (reads, writes, clears) = match *operation {
                    TaskOp::Init { dst, .. } => (vec![], vec![dst], vec![]),
                    TaskOp::Copy { dst, src } => (vec![src], vec![dst], vec![]),
                    TaskOp::Move { dst, src } => (vec![src], vec![dst], vec![src]),
                    TaskOp::Unary { dst, src, op } => {
                        if op == TaskUnaryOp::Negate && !range.proves(state, operation_id) {
                            return None;
                        }
                        (vec![src], vec![dst], vec![])
                    }
                    TaskOp::Binary {
                        dst,
                        left,
                        right,
                        op,
                    } => {
                        if matches!(
                            op,
                            TaskBinaryOp::Add
                                | TaskBinaryOp::Subtract
                                | TaskBinaryOp::Multiply
                                | TaskBinaryOp::Divide
                                | TaskBinaryOp::Remainder
                        ) && !range.proves(state, operation_id)
                        {
                            return None;
                        }
                        (vec![left, right], vec![dst], vec![])
                    }
                    TaskOp::Read { slot } => (vec![slot], vec![], vec![]),
                    TaskOp::Drop { slot } | TaskOp::DropIfInit { slot } => {
                        (vec![], vec![], vec![slot])
                    }
                    TaskOp::ScopeEnter { ref tasks, .. } if tasks.is_empty() => {
                        (vec![], vec![], vec![])
                    }
                    _ => return None,
                };
                for slot in reads {
                    touched[slot.0] = true;
                    if !written[slot.0] {
                        if !self.cached_scalar(slot) {
                            return None;
                        }
                        inputs[slot.0] = true;
                    }
                }
                for slot in clears {
                    transfer.record(1u64 << slot.0, self.cached_scalar(slot), false);
                }
                for slot in writes {
                    touched[slot.0] = true;
                    written[slot.0] = true;
                    transfer.record(1u64 << slot.0, self.cached_scalar(slot), true);
                }
            }
            if state == region.header {
                let TaskTerminator::Branch { condition, .. } =
                    self.function.states[state].terminator
                else {
                    return None;
                };
                touched[condition.0] = true;
                if !written[condition.0] {
                    if !self.cached_scalar(condition) {
                        return None;
                    }
                    inputs[condition.0] = true;
                }
                header_init = transfer;
            }
        }
        // Existing cooperative liveness persists every value crossing a
        // verified normal state edge. Nonpersistent locals therefore need no
        // outgoing value; the scan above still rejects a noncached live-in.
        let outputs = (0..count)
            .filter(|&slot| written[slot] && self.cached_scalar(SlotId(slot)))
            .map(SlotId)
            .collect::<Vec<_>>();
        // A zero-iteration/false-header exit must preserve an output that its
        // body has not assigned, even if that value is otherwise dead on the
        // successful path. These are Copy values, never owned transfers.
        for slot in &outputs {
            inputs[slot.0] = true;
        }
        let locals = (0..count)
            .filter(|&slot| touched[slot] && !inputs[slot])
            .map(SlotId)
            .collect();
        let inputs = (0..count)
            .filter(|&slot| inputs[slot])
            .map(SlotId)
            .collect::<Vec<_>>();
        if inputs.len() > 16 || outputs.len() > 16 {
            return None;
        }
        Some(LoopOutline {
            trip: self.outline_canonical_trip(region, &linear),
            linear,
            inputs,
            outputs,
            locals,
            header_init,
            iteration_init: transfer,
        })
    }

    fn modular_loop_composition(
        &self,
        region: &scalar_region::ScalarLoop,
        plan: &LoopOutline,
    ) -> Option<ModularLoopComposition> {
        let range = self.range_plan.as_ref()?;
        let trip = plan.trip?;
        if plan.outputs.len() != 2
            || !plan.outputs.contains(&trip.index)
            || !plan.inputs.contains(&trip.index)
            || !plan.inputs.contains(&trip.bound)
        {
            return None;
        }
        let recurrence = *plan.outputs.iter().find(|slot| **slot != trip.index)?;
        if !plan.inputs.contains(&recurrence)
            || plan
                .inputs
                .iter()
                .any(|slot| self.slot_type(*slot).ok() != Some(&IrType::Int))
        {
            return None;
        }
        let count = self.function.slots.len();
        // The same program-wide budget pays for this bounded symbolic walk.
        // Declining this reservation keeps the already-certified signed helper.
        let work = region
            .max_path_operations
            .checked_add(plan.inputs.len())?
            .checked_add(16)?
            .checked_mul(count)?
            .checked_mul(4)?;
        self.range_work?.borrow_mut().spend_optional(work)?;
        let mut values = vec![None; count];
        for slot in &plan.inputs {
            values[slot.0] = Some(AffineLoopValue::Linear(AffineLoopExpression::input(
                count, *slot,
            )));
        }
        for slot in &plan.locals {
            if self.slot_type(*slot).ok() == Some(&IrType::Int) {
                values[slot.0] = Some(AffineLoopValue::Linear(AffineLoopExpression::constant(
                    count, 0,
                )));
            }
        }
        let mut remainders = 0usize;
        for state in std::iter::once(region.header).chain(plan.linear.body.iter().copied()) {
            for (opid, operation) in self.function.states[state].operations.iter().enumerate() {
                match *operation {
                    TaskOp::Init {
                        dst,
                        value: TaskConstant::Int(value),
                    } if value >= 0 => {
                        values[dst.0] = Some(AffineLoopValue::Linear(
                            AffineLoopExpression::constant(count, value as i128),
                        ));
                    }
                    TaskOp::Copy { dst, src } => values[dst.0] = values[src.0].clone(),
                    TaskOp::Move { dst, src } if !self.cached_scalar(src) => {
                        values[dst.0] = values[src.0].clone();
                        values[src.0] = None;
                    }
                    TaskOp::Binary {
                        dst,
                        op: TaskBinaryOp::Less,
                        ..
                    } if state == region.header => values[dst.0] = None,
                    TaskOp::Binary {
                        dst,
                        op,
                        left,
                        right,
                    } if range.proves(state, opid) => {
                        let left = values[left.0].as_ref()?.linear()?;
                        let right = values[right.0].as_ref()?.linear()?;
                        values[dst.0] = Some(match op {
                            TaskBinaryOp::Add => AffineLoopValue::Linear(left.add(right)?),
                            TaskBinaryOp::Multiply => AffineLoopValue::Linear(
                                if let Some(constant) = left.as_constant() {
                                    right.scale(constant)?
                                } else {
                                    left.scale(right.as_constant()?)?
                                },
                            ),
                            TaskBinaryOp::Remainder => {
                                remainders += 1;
                                if remainders != 1 {
                                    return None;
                                }
                                let modulus = i64::try_from(right.as_constant()?).ok()?;
                                if modulus <= 0 {
                                    return None;
                                }
                                AffineLoopValue::Remainder(left.clone(), modulus)
                            }
                            _ => return None,
                        });
                    }
                    TaskOp::Read { .. } => {}
                    TaskOp::Drop { slot } | TaskOp::DropIfInit { slot }
                        if !self.cached_scalar(slot) =>
                    {
                        values[slot.0] = None;
                    }
                    TaskOp::ScopeEnter { ref tasks, .. } if tasks.is_empty() => {}
                    _ => return None,
                }
            }
        }
        let AffineLoopValue::Remainder(original, modulus) = values[recurrence.0].as_ref()? else {
            return None;
        };
        let expected_index = AffineLoopExpression::input(count, trip.index)
            .add(&AffineLoopExpression::constant(count, 1))?;
        if values[trip.index.0].as_ref()?.linear()? != &expected_index
            || original.constant < 0
            || original
                .coefficients
                .iter()
                .any(|coefficient| *coefficient < 0)
        {
            return None;
        }
        for slot in &plan.inputs {
            if *slot != recurrence
                && *slot != trip.index
                && values[slot.0].as_ref()?.linear()? != &AffineLoopExpression::input(count, *slot)
            {
                return None;
            }
        }
        let pair = original.compose_twice(recurrence, trip.index, 1)?;
        let recurrence_maximum = (i32::MAX as i128).max(*modulus as i128 - 1);
        // The actual-input guard supplies the nonnegative domain. Remainders
        // stay in that domain and the trip bound keeps the index in range.
        // The range plan proves the original operations independently. The
        // nonnegative totals bound every product and partial sum we emit.
        if original.maximum(recurrence, recurrence_maximum)? > i64::MAX as i128
            || pair.maximum(recurrence, recurrence_maximum)? > i64::MAX as i128
        {
            return None;
        }
        // The first pair advances the index by two. Compose using that stride,
        // and keep the proved pair if the wider expression or budget fails.
        let quad = count
            .checked_mul(4)
            .and_then(|work| self.range_work?.borrow_mut().spend_optional(work))
            .and_then(|()| pair.compose_twice(recurrence, trip.index, 2))
            .filter(|expression| {
                expression
                    .maximum(recurrence, recurrence_maximum)
                    .is_some_and(|maximum| maximum <= i64::MAX as i128)
            });
        Some(ModularLoopComposition {
            recurrence,
            index: trip.index,
            modulus: *modulus,
            recurrence_maximum: i64::try_from(recurrence_maximum).ok()?,
            pair,
            quad,
        })
    }

    fn emit_modular_loop_composition(
        &self,
        out: &mut COutput,
        plan: &LoopOutline,
        composition: &ModularLoopComposition,
    ) {
        let guard = plan
            .inputs
            .iter()
            .map(|slot| {
                let maximum = if *slot == composition.recurrence {
                    composition.recurrence_maximum
                } else {
                    i32::MAX as i64
                };
                format!(
                    "({}>=0 && {}<=INT64_C({maximum}))",
                    self.place(*slot),
                    self.place(*slot)
                )
            })
            .collect::<Vec<_>>()
            .join(" && ");
        out.push_str(&format!(
            "  /* pair-composed affine remainder; logical iterations are unchanged */\n  size_t __ku_pair_iterations=({guard}) ? (__ku_trip_iterations & ~(size_t)1u) : 0u;\n"
        ));
        if let Some(quad) = &composition.quad {
            out.push_str(
                "  /* four-composed affine remainder; logical iterations are unchanged */\n  size_t __ku_quad_iterations=__ku_pair_iterations & ~(size_t)3u;\n  for (;result.iterations<__ku_quad_iterations;result.iterations+=4u) {\n",
            );
            self.emit_modular_loop_step(out, composition, quad, 4);
        }
        out.push_str("  for (;result.iterations<__ku_pair_iterations;result.iterations+=2u) {\n");
        self.emit_modular_loop_step(out, composition, &composition.pair, 2);
    }

    fn emit_modular_loop_step(
        &self,
        out: &mut COutput,
        composition: &ModularLoopComposition,
        expression: &AffineLoopExpression,
        stride: usize,
    ) {
        let mut terms = expression
            .coefficients
            .iter()
            .enumerate()
            .filter(|(_, coefficient)| **coefficient != 0)
            .map(|(slot, coefficient)| {
                format!("(INT64_C({coefficient})*{})", self.place(SlotId(slot)))
            })
            .collect::<Vec<_>>();
        terms.push(format!("INT64_C({})", expression.constant));
        out.push_str(&format!(
            "  {}=(int64_t)((uint64_t)({}) % UINT64_C({}));\n  {}={}+INT64_C({stride});\n  }}\n",
            self.place(composition.recurrence),
            terms.join("+"),
            composition.modulus,
            self.place(composition.index),
            self.place(composition.index)
        ));
    }

    fn emit_outline_helpers(&self, out: &mut COutput) -> KuResult<()> {
        if !self.range_active.get() || !self.loop_active.get() {
            return Ok(());
        }
        let plans = self
            .scalar_loops
            .loops
            .iter()
            .filter_map(|region| self.outline_plan(region).map(|plan| (region, plan)))
            .collect::<Vec<_>>();
        if plans.is_empty() {
            return Ok(());
        }
        out.push_str(&format!(
            "/* outlined Task loops for frame {} */\n",
            self.function.id.0
        ));
        out.push_str("#ifndef KU_TASK_LOOP_NOINLINE\n#if defined(_MSC_VER)\n#define KU_TASK_LOOP_NOINLINE __declspec(noinline)\n#elif defined(__GNUC__) || defined(__clang__)\n#define KU_TASK_LOOP_NOINLINE __attribute__((noinline))\n#else\n#define KU_TASK_LOOP_NOINLINE\n#endif\n#endif\n");
        let previous_range = self.range_fast.replace(true);
        let previous_init = self.scalar_init_cache_active.replace(true);
        let previous_transfer = self
            .loop_init_transfer
            .replace(Some(CopyInitTransfer::default()));
        let previous_outline = self.outline_active.replace(true);
        let result = (|| {
            for (region, plan) in plans {
                let name = format!("{}_loop_{}", self.prefix, region.header);
                out.push_str(&format!(
                    "typedef struct {name}_output {{\n  size_t iterations; int false_header;\n"
                ));
                for slot in &plan.outputs {
                    out.push_str(&format!(
                        "  {} s_{};\n",
                        c_type(self.slot_type(*slot)?)?,
                        slot.0
                    ));
                }
                out.push_str(&format!("}} {name}_output;\nstatic KU_TASK_LOOP_NOINLINE {name}_output {name}(size_t max_iterations"));
                for slot in &plan.inputs {
                    out.push_str(&format!(
                        ", {} {}",
                        c_type(self.slot_type(*slot)?)?,
                        self.place(*slot)
                    ));
                }
                out.push_str(&format!(") {{\n  {name}_output result={{0}};\n"));
                for slot in &plan.locals {
                    out.push_str(&format!(
                        "  {} {}={};\n",
                        c_type(self.slot_type(*slot)?)?,
                        self.place(*slot),
                        c_zero_initializer(self.slot_type(*slot)?)?
                    ));
                }
                if let Some(trip) = plan.trip {
                    // Ordered signed comparison first; unsigned subtraction
                    // then represents even the full i64 endpoint span. The
                    // cast back is made only below the bounded size_t cap.
                    out.push_str(&format!(
                        "  /* canonical private trip; logical header entries remain exact */\n  uint64_t __ku_trip_span=0u;\n  if ({}>{}) __ku_trip_span=(uint64_t){}-(uint64_t){};\n  size_t __ku_trip_iterations=max_iterations;\n  if (__ku_trip_span<(uint64_t)max_iterations) __ku_trip_iterations=(size_t)__ku_trip_span;\n",
                        self.place(trip.bound), self.place(trip.index),
                        self.place(trip.bound), self.place(trip.index),
                    ));
                    if let Some(composition) = self.modular_loop_composition(region, &plan) {
                        self.emit_modular_loop_composition(out, &plan, &composition);
                    }
                    out.push_str(
                        "  for (;result.iterations<__ku_trip_iterations;result.iterations++) {\n",
                    );
                } else {
                    out.push_str(
                        "  for (;result.iterations<max_iterations;result.iterations++) {\n",
                    );
                }
                for state in std::iter::once(region.header).chain(plan.linear.body.iter().copied())
                {
                    out.push_str(&format!(
                        "ku_task_outline_range_{}_state_{state}:;\n",
                        region.header
                    ));
                    for (opid, operation) in
                        self.function.states[state].operations.iter().enumerate()
                    {
                        self.emit_operation(out, operation, state, opid)?;
                    }
                    if state == region.header && plan.trip.is_none() {
                        let TaskTerminator::Branch { condition, .. } =
                            self.function.states[state].terminator
                        else {
                            unreachable!()
                        };
                        out.push_str(&format!(
                            "  if ({}{}) {{ result.false_header=1; break; }}\n",
                            if plan.linear.body_when_true { "!" } else { "" },
                            self.place(condition)
                        ));
                    }
                }
                out.push_str("  }\n");
                if plan.trip.is_some() {
                    out.push_str(&format!(
                        "  if (__ku_trip_span<(uint64_t)max_iterations) {{\nku_task_outline_range_{}_false_state_{}:;\n",
                        region.header, region.header,
                    ));
                    for (opid, operation) in self.function.states[region.header]
                        .operations
                        .iter()
                        .enumerate()
                    {
                        self.emit_operation(out, operation, region.header, opid)?;
                    }
                    out.push_str("  result.false_header=1;\n  }\n");
                }
                for slot in &plan.outputs {
                    out.push_str(&format!("  result.s_{}={};\n", slot.0, self.place(*slot)));
                }
                out.push_str("  return result;\n}\n");
            }
            out.check()
        })();
        self.range_fast.set(previous_range);
        self.scalar_init_cache_active.set(previous_init);
        self.loop_init_transfer.set(previous_transfer);
        self.outline_active.set(previous_outline);
        result
    }

    fn emit_outline_call(
        &self,
        out: &mut COutput,
        region: &scalar_region::ScalarLoop,
        plan: &LoopOutline,
    ) {
        let name = format!("{}_loop_{}", self.prefix, region.header);
        out.push_str(&format!(
            "  if (__ku_reservation_open) {{\n    {name}_output chunk={name}(__ku_loop_iterations"
        ));
        for slot in &plan.inputs {
            out.push_str(&format!(",{}", self.place(*slot)));
        }
        out.push_str(");\n");
        for slot in &plan.outputs {
            out.push_str(&format!("    {}=chunk.s_{};\n", self.place(*slot), slot.0));
        }
        out.push_str("    if (chunk.iterations) {\n");
        self.emit_loop_init_transfer(out, plan.iteration_init);
        let pending = plan.linear.body.iter().any(|&state| {
            matches!(
                self.function.states[state].terminator,
                TaskTerminator::ScopeDrain { .. }
            )
        });
        if pending {
            out.push_str("      __ku_region_pending=1;\n");
        }
        let TaskTerminator::Suspend { cleanup, .. } = self.function.states[region.latch].terminator
        else {
            unreachable!()
        };
        out.push_str(&format!("      __ku_region_cleanup_state={}u; __ku_region_cleanup_dirty=1;\n    }}\n    if (chunk.false_header) {{\n",cleanup.0));
        self.emit_loop_init_transfer(out, plan.header_init);
        out.push_str("    }\n");
        out.push_str(&format!("    __ku_dispatch_budget-=chunk.iterations*{}u+(size_t)chunk.false_header;\n    __ku_reservation_ops+=chunk.iterations*{}u+(size_t)chunk.false_header*{}u;\n    if (chunk.false_header) {{\n",region.max_path_states,region.max_path_operations,self.function.states[region.header].operations.len()+1));
        if self.scalar_direct_state(plan.linear.exit)
            && !self.range_plan.as_ref().unwrap().states[plan.linear.exit]
        {
            out.push_str(&format!(
                "    goto ku_task_scalar_check_{};\n",
                plan.linear.exit
            ));
        } else {
            self.emit_transition(out, plan.linear.exit);
        }
        out.push_str("    }\n");
        out.push_str(&format!(
            "    goto ku_task_range_check_{};\n  }}\n",
            region.header
        ));
    }

    fn emit_scalar_loops(&self, out: &mut COutput) -> KuResult<()> {
        if !self.loop_active.get() || !self.scalar_cache_active.get() {
            return Ok(());
        }
        for range_fast in [false, true] {
            if range_fast && !self.range_active.get() {
                continue;
            }
            self.range_fast.set(range_fast);
            self.scalar_init_cache_active.set(true);
            let label = if range_fast { "range" } else { "scalar" };
            for region in &self.scalar_loops.loops {
                if !self.loop_variant_proved(region) {
                    continue;
                }
                out.push_str(&format!(
                    "  /* typed native loop: header {}, latch {}, public <= {} iterations,\n   * <= {} states/{} operations per iteration; exact taken-prefix debit.\n   * Private chunks span accounting banks, but acquire phase within256\n   * states/1024 pure operations. These work bounds are not realtime bounds.\n   * No host, owner or real WAIT boundary is crossed. */\n\
                     ku_task_loop_{label}_{}:;\n  {{\n\
                     size_t __ku_loop_iterations=__ku_dispatch_budget/{}u;\n\
                     size_t __ku_loop_iteration_cap=__ku_reservation_open ? {}u : {}u;\n\
                     if (__ku_loop_iterations>__ku_loop_iteration_cap) __ku_loop_iterations=__ku_loop_iteration_cap;\n\
                     if (__ku_reservation_open && __ku_loop_iterations>(KU_TASK_DRIVER_COMPUTE_MAX_OPERATIONS-__ku_reservation_ops)/{}u) __ku_loop_iterations=(KU_TASK_DRIVER_COMPUTE_MAX_OPERATIONS-__ku_reservation_ops)/{}u;\n\
                     ",
                    region.header, region.latch, region.max_iterations,
                    region.max_path_states, region.max_path_operations,
                    region.header, region.max_path_states, region.private_max_iterations,
                    region.max_iterations, region.max_path_operations,region.max_path_operations
                ));
                if range_fast {
                    if let Some(plan) = self.outline_plan(region) {
                        self.emit_outline_call(out, region, &plan);
                    }
                }
                out.push_str(&format!("for (;__ku_loop_iterations;--__ku_loop_iterations) {{\nsize_t __ku_loop_cost=0;\ngoto ku_task_loop_{label}_{}_state_{};\n",region.header,region.header));
                for block in &region.blocks {
                    self.loop_init_transfer
                        .set(Some(CopyInitTransfer::default()));
                    let mut operations = 0usize;
                    for (position, &index) in block.iter().enumerate() {
                        out.check()?;
                        self.loop_error_prefix.set(Some(position + 1));
                        out.push_str(&format!(
                            "ku_task_loop_{label}_{}_state_{index}:;\n",
                            region.header
                        ));
                        let state = &self.function.states[index];
                        for (operation_id, operation) in state.operations.iter().enumerate() {
                            self.reservation_error_operations
                                .set(Some(operations + operation_id + 1));
                            self.emit_operation(out, operation, index, operation_id)?;
                        }
                        operations += state.operations.len() + 1;
                        if let TaskTerminator::ScopeDrain { .. } = state.terminator {
                            out.push_str("  __ku_region_pending=1; __ku_region_cleanup_state=UINT32_MAX; __ku_region_cleanup_dirty=1;\n");
                        } else if let TaskTerminator::Suspend { cleanup, .. } = state.terminator {
                            out.push_str(&format!(
                                "  __ku_region_cleanup_state={}u; __ku_region_cleanup_dirty=1;\n",
                                cleanup.0
                            ));
                        }
                    }
                    self.reservation_error_operations.set(None);
                    self.emit_reservation_state_operations(out, operations);
                    self.loop_error_prefix.set(None);
                    self.emit_loop_init_transfer(out, self.loop_init_transfer.take().unwrap());
                    let last = *block.last().unwrap();
                    match self.function.states[last].terminator {
                        TaskTerminator::Jump { target }
                        | TaskTerminator::ScopeDrain { ready: target, .. }
                        | TaskTerminator::Suspend { resume: target, .. } => {
                            self.emit_scalar_loop_transition(out, region, target.0, block.len());
                        }
                        TaskTerminator::Branch {
                            condition,
                            then_state,
                            else_state,
                        } => {
                            out.push_str(&format!("  if ({}) {{\n", self.place(condition)));
                            self.emit_scalar_loop_transition(
                                out,
                                region,
                                then_state.0,
                                block.len(),
                            );
                            out.push_str("  } else {\n");
                            self.emit_scalar_loop_transition(
                                out,
                                region,
                                else_state.0,
                                block.len(),
                            );
                            out.push_str("  }\n");
                        }
                        _ => {
                            return Err(unsupported(
                                "non-scalar boundary in native Task loop proof",
                            ))
                        }
                    }
                }
                out.push_str("  }\n  }\n");
                // This is the next real cancellation observation. Any dirty
                // PENDING/cleanup facts are published before its acquire.
                out.push_str(&format!(
                    "  goto ku_task_{label}_check_{};\n",
                    region.header
                ));
            }
        }
        self.loop_error_prefix.set(None);
        self.loop_init_transfer.set(None);
        self.scalar_init_cache_active.set(false);
        self.range_fast.set(false);
        out.check()
    }

    fn emit_scalar_region_header_flush(&self, out: &mut COutput) {
        if self.scalar_cache_active.get()
            && (!self.scalar_regions.regions.is_empty() || !self.scalar_loops.loops.is_empty())
        {
            // An empty lexical drain has a visible PENDING fact even before
            // the first quantum. Preserve it before any host/drop/error edge;
            // no observer or callback executes inside a pure region.
            out.push_str("  if (__ku_region_cleanup_dirty) { frame->header.cleanup_state=__ku_region_cleanup_state; __ku_region_cleanup_dirty=0; }\n  if (__ku_region_pending) { frame->header.status=KU_TASK_FRAME_PENDING; __ku_region_pending=0; }\n");
        }
    }

    fn emit_scalar_region_transition(
        &self,
        out: &mut COutput,
        region: &scalar_region::ScalarRegion,
        target: usize,
    ) {
        let label = if self.range_fast.get() {
            "range"
        } else {
            "scalar"
        };
        if target != region.entry && region.states.binary_search(&target).is_ok() {
            out.push_str(&format!("  goto ku_task_region_{label}_state_{target};\n"));
        } else if self.range_fast.get()
            && self.scalar_direct_state(target)
            && !self.range_plan.as_ref().unwrap().states[target]
        {
            out.push_str(&format!("  goto ku_task_scalar_check_{target};\n"));
        } else {
            self.emit_transition(out, target);
        }
    }

    fn emit_scalar_region_dispatch_entry(&self, out: &mut COutput, state: usize) {
        if !self.scalar_cache_active.get() {
            return;
        }
        let Some(region) = self.scalar_regions.at_entry(state) else {
            return;
        };
        let mut variants = vec![(
            "scalar",
            if self.range_active.get() {
                " && !__ku_range_fast"
            } else {
                ""
            },
        )];
        if self.range_active.get()
            && region
                .states
                .iter()
                .all(|&state| self.range_plan.as_ref().unwrap().states[state])
        {
            variants.push(("range", " && __ku_range_fast"));
        }
        let mask = self.scalar_cache_mask.get();
        for (label, guard) in variants {
            // The general dispatcher already acquired phase and charged the
            // entry state. Refund that local unit only when handing it to the
            // region, whose first block charges it exactly once again.
            out.push_str(&format!(
                "  if (!cleanup && __ku_dispatch_budget>={}u{guard} && (!__ku_reservation_open || __ku_reservation_ops<=KU_TASK_DRIVER_COMPUTE_MAX_OPERATIONS-{}u)) {{\n\
                   ++__ku_dispatch_budget;\n\
                   if (!__ku_copy_init_active) {{ __ku_copy_initialized=frame->header.initialized & UINT64_C({mask}); __ku_copy_init_active=1; }}\n\
                   goto ku_task_region_{label}_state_{state};\n  }}\n",
                region.max_path_states - 1, region.operations+region.states.len()
            ));
        }
    }

    fn emit_scalar_regions(&self, out: &mut COutput) -> KuResult<()> {
        if !self.scalar_cache_active.get() {
            return Ok(());
        }
        for range_fast in [false, true] {
            if range_fast && !self.range_active.get() {
                continue;
            }
            self.range_fast.set(range_fast);
            self.scalar_init_cache_active.set(true);
            let label = if range_fast { "range" } else { "scalar" };
            for region in &self.scalar_regions.regions {
                if range_fast
                    && !region
                        .states
                        .iter()
                        .all(|&state| self.range_plan.as_ref().unwrap().states[state])
                {
                    continue;
                }
                out.push_str(&format!(
                    "  /* typed scalar region: entry {}, max {} states, {} operations;\n   * one acquired boundary, exact executed-prefix fuel, no host/owner edge. */\n",
                    region.entry, region.max_path_states, region.operations
                ));
                for &index in &region.states {
                    out.check()?;
                    let state = &self.function.states[index];
                    out.push_str(&format!(
                        "ku_task_region_{label}_state_{index}:;\n  --__ku_dispatch_budget;\n"
                    ));
                    for (operation_id, operation) in state.operations.iter().enumerate() {
                        self.reservation_error_operations
                            .set(Some(operation_id + 1));
                        self.emit_operation(out, operation, index, operation_id)?;
                    }
                    self.reservation_error_operations.set(None);
                    self.emit_reservation_state_operations(out, state.operations.len() + 1);
                    match state.terminator {
                        TaskTerminator::Jump { target } => {
                            self.emit_scalar_region_transition(out, region, target.0);
                        }
                        TaskTerminator::Branch {
                            condition,
                            then_state,
                            else_state,
                        } => {
                            out.push_str(&format!("  if ({}) {{\n", self.place(condition)));
                            self.emit_scalar_region_transition(out, region, then_state.0);
                            out.push_str("  } else {\n");
                            self.emit_scalar_region_transition(out, region, else_state.0);
                            out.push_str("  }\n");
                        }
                        TaskTerminator::Suspend { resume, cleanup } => {
                            // A source loop latch is a cut, not a real WAIT.
                            // Preserve its cleanup continuation at the cut.
                            out.push_str(&format!(
                                "  __ku_region_cleanup_state={}u; __ku_region_cleanup_dirty=1;\n",
                                cleanup.0
                            ));
                            self.emit_scalar_region_transition(out, region, resume.0);
                        }
                        TaskTerminator::ScopeDrain { ready, .. } => {
                            out.push_str("  __ku_region_pending=1; __ku_region_cleanup_state=UINT32_MAX; __ku_region_cleanup_dirty=1;\n");
                            self.emit_scalar_region_transition(out, region, ready.0);
                        }
                        _ => return Err(unsupported("non-scalar boundary in Task region proof")),
                    }
                }
            }
        }
        self.scalar_init_cache_active.set(false);
        self.range_fast.set(false);
        out.check()
    }

    fn emit_scalar_init_flush(&self, out: &mut COutput) {
        self.emit_scalar_region_header_flush(out);
        if self.scalar_cache_active.get() {
            if self.range_active.get() {
                // A general/Owned/host/cleanup boundary ends the numeric
                // proof. Never reselect within this drive invocation.
                out.push_str("  __ku_range_fast=0;\n");
            }
            let mask = self.scalar_cache_mask.get();
            out.push_str("  __ku_scalar_phase=NULL;\n");
            // Merge only Copy bits. Owned/Task publications may have changed
            // the other header bits since this pure segment began.
            out.push_str(&format!(
                "  if (__ku_copy_init_active) {{\n    frame->header.initialized=(frame->header.initialized & ~UINT64_C({mask})) | (__ku_copy_initialized & UINT64_C({mask}));\n    __ku_copy_init_active=0;\n  }}\n"
            ));
        }
    }

    fn emit_drive(&self, out: &mut COutput) -> KuResult<()> {
        if self.cooperative && self.hosted {
            out.push_str(&format!(
                "typedef char {}_compute_proof_matches_driver[(KU_TASK_DRIVER_COMPUTE_BANK_STATES==64u && KU_TASK_DRIVER_COMPUTE_MAX_BANKS==4u && KU_TASK_DRIVER_PUBLIC_SELECTION_CREDITS==32u && KU_TASK_DRIVER_COMPUTE_BANK_STATES*KU_TASK_DRIVER_COMPUTE_MAX_BANKS<={}u && KU_TASK_DRIVER_COMPUTE_RESERVATION_CREDITS<=KU_TASK_DRIVER_PRIVATE_SELECTION_CREDITS && KU_TASK_DRIVER_COMPUTE_BANK_STATES*KU_TASK_DRIVER_PRIVATE_SELECTION_CREDITS<={}u && KU_TASK_DRIVER_COMPUTE_BANK_STATES*KU_TASK_DRIVER_COMPUTE_RESERVATION_CREDITS==KU_TASK_DRIVER_COMPUTE_RESERVATION_STATES && KU_TASK_DRIVER_COMPUTE_RESERVATION_STATES<={}u) ? 1 : -1];\n",
                self.prefix,
                super::task_range::COMPUTE_PROOF_STATES,
                super::task_range::COMPUTE_PROOF_STATES,
                super::task_range::COMPUTE_PROOF_STATES
            ));
        }
        let slots = (0..self.function.slots.len())
            .map(SlotId)
            .filter(|slot| self.cached_scalar(*slot))
            .collect::<Vec<_>>();
        let enabled = self.cooperative
            && self.hosted
            && !slots.is_empty()
            && self.finally.state_cleanup.is_empty()
            && !self
                .function
                .slots
                .iter()
                .any(|slot| matches!(slot.ty, TaskSlotType::Value { borrowed: true, .. }))
            && (0..self.function.states.len()).any(|state| self.scalar_direct_state(state));
        if !enabled {
            if !self.cooperative || !self.hosted {
                return self.emit_drive_body(out);
            }
            let mut body = COutput::new(out.remaining());
            self.emit_drive_body(&mut body)?;
            let body = body.finish()?;
            let helper = format!("{}_report_compute_return", self.prefix);
            out.push_str(&format!(
                "static uint32_t {helper}(const KuTaskFrameClockV1* clock, int cleanup, size_t remaining_budget, size_t reservation_units, size_t reservation_operations, int reservation_mode, uint32_t result) {{\n"
            ));
            self.emit_compute_report(out);
            out.push_str("  return result;\n}\n");
            emit_scalar_spill_returns(
                out,
                &body,
                &format!("{helper}(clock,cleanup,__ku_dispatch_budget,(__ku_reservation_mode ? __ku_reservation_base+__ku_reservation_limit-__ku_dispatch_budget : 0u),__ku_reservation_ops,__ku_reservation_mode"),
            )?;
            return out.check();
        }
        out.push_str(&format!(
            "static size_t {}_pure_operations(uint32_t state) {{\n  switch(state) {{\n",
            self.prefix
        ));
        for (state, body) in self.function.states.iter().enumerate() {
            if self.scalar_direct_state(state)
                && body.operations.len() < super::task_range::COMPUTE_PHASE_OPERATIONS
            {
                out.push_str(&format!(
                    "  case {state}u: return {}u;\n",
                    body.operations.len() + 1
                ));
            }
        }
        out.push_str("  default: return 0u;\n  }\n}\n");
        // Only verified Copy scalars get a private invocation-local cache.
        // Owning headers and control/lease storage stay in the original frame.
        // Only pure segments cache Copy initialization bits; every observable
        // exit/host boundary publishes them before other code can inspect them.
        // A callback never receives this cache address
        // except for finite pure arithmetic output parameters.
        let mut body = COutput::new(out.remaining());
        let scalar_mask = slots
            .iter()
            .fold(0u64, |mask, slot| mask | (1u64 << slot.0));
        self.scalar_cache_mask.set(scalar_mask);
        self.scalar_cache_active.set(true);
        let emitted = self.emit_drive_body(&mut body);
        emitted?;
        let body = body.finish()?;
        let mut baseline = COutput::new(out.remaining());
        self.emit_scalar_drive_artifact(&mut baseline, &slots, &body, scalar_mask)?;
        let mut baseline = baseline.finish()?;
        drop(body);
        if !self.scalar_loops.loops.is_empty() {
            // Optional lowering must not reject an otherwise valid function
            // when its extra labels/checked cold exits exceed the source cap.
            // The original artifact is already complete and remains fallback.
            const MAX_LOOP_EXTRA_SOURCE_BYTES: usize = 128 * 1024;
            self.loop_active.set(true);
            let limit = baseline
                .len()
                .saturating_add(MAX_LOOP_EXTRA_SOURCE_BYTES)
                .min(out.remaining());
            let mut candidate_body = COutput::new(limit);
            let candidate = self
                .emit_drive_body(&mut candidate_body)
                .and_then(|()| candidate_body.finish())
                .and_then(|body| {
                    let mut artifact = COutput::new(limit);
                    self.emit_scalar_drive_artifact(&mut artifact, &slots, &body, scalar_mask)?;
                    artifact.finish()
                });
            if let Ok(candidate) = candidate {
                baseline = candidate;
            } else {
                self.loop_active.set(false);
            }
        }
        let mut chosen = None;
        if self.range_plan.is_some() {
            super::task_range::attempted();
            self.range_active.set(true);
            let limit = baseline
                .len()
                .saturating_add(super::task_range::MAX_EXTRA_SOURCE_BYTES)
                .min(out.remaining());
            let mut candidate_body = COutput::new(limit);
            let candidate = self
                .emit_drive_body(&mut candidate_body)
                .and_then(|()| candidate_body.finish())
                .and_then(|body| {
                    let mut artifact = COutput::new(limit);
                    self.emit_scalar_drive_artifact(&mut artifact, &slots, &body, scalar_mask)?;
                    artifact.finish()
                });
            self.range_active.set(false);
            if let Ok(candidate) = candidate {
                if super::task_range::claim_extra(candidate.len().saturating_sub(baseline.len())) {
                    chosen = Some(candidate);
                }
            }
        }
        self.scalar_cache_active.set(false);
        self.scalar_init_cache_active.set(false);
        self.range_fast.set(false);
        self.loop_active.set(false);
        self.loop_error_prefix.set(None);
        self.loop_init_transfer.set(None);
        self.reservation_error_operations.set(None);
        out.push_str(chosen.as_deref().unwrap_or(&baseline));
        out.check()
    }

    fn emit_scalar_drive_artifact(
        &self,
        out: &mut COutput,
        slots: &[SlotId],
        body: &str,
        scalar_mask: u64,
    ) -> KuResult<()> {
        self.emit_outline_helpers(out)?;
        let helper = format!("{}_spill_scalars", self.prefix);
        out.push_str(&format!(
            "static uint32_t {helper}({}* frame, const KuTaskFrameClockV1* clock, int cleanup, size_t remaining_budget, size_t reservation_units, size_t reservation_operations, int reservation_mode",
            self.frame_type
        ));
        for slot in slots {
            out.push_str(&format!(
                ", {} cached_{}",
                c_type(self.slot_type(*slot)?)?,
                slot.0
            ));
        }
        out.push_str(&format!(
            ", uint64_t copy_initialized, int copy_active, uint32_t result) {{\n  if (copy_active) frame->header.initialized=(frame->header.initialized & ~UINT64_C({scalar_mask})) | (copy_initialized & UINT64_C({scalar_mask}));\n"
        ));
        for slot in slots {
            out.push_str(&format!("  frame->s_{}=cached_{};\n", slot.0, slot.0));
        }
        self.emit_compute_report(out);
        out.push_str("  return result;\n}\n");
        let mut call = format!("{helper}(frame,clock,cleanup,__ku_dispatch_budget,(__ku_reservation_mode ? __ku_reservation_base+__ku_reservation_limit-__ku_dispatch_budget : 0u),__ku_reservation_ops,__ku_reservation_mode");
        for slot in slots {
            call.push_str(&format!(",cached_{}", slot.0));
        }
        call.push_str(",__ku_copy_initialized,__ku_copy_init_active");
        emit_scalar_spill_returns(out, body, &call)?;
        out.check()
    }

    fn emit_drive_body(&self, out: &mut COutput) -> KuResult<()> {
        self.loop_error_prefix.set(None);
        self.loop_init_transfer.set(None);
        self.scalar_init_cache_active.set(false);
        self.range_fast.set(false);
        self.reservation_error_operations.set(None);
        out.push_str(&format!(
            "static uint32_t {}_drive({}* frame, const KuTaskFrameClockV1* clock, int cleanup) {{\n  uint64_t local_initialized = 0;\n",
            self.prefix, self.frame_type
        ));
        if self.map_concat.is_some() {
            // An invocation-local read view, never an initialized frame owner.
            out.push_str("  KuString __ku_map_concat_view={0};\n");
        }
        if self.cooperative {
            out.push_str("  size_t __ku_dispatch_budget=64u;\n  int __ku_charge_unchanged=1;\n");
            out.push_str("  size_t __ku_reservation_base=0,__ku_reservation_limit=0,__ku_reservation_ops=0;\n  int __ku_reservation_mode=0,__ku_reservation_open=0;\n");
        }
        if self.scalar_cache_active.get() {
            out.push_str("  uint64_t __ku_copy_initialized=0;\n  int __ku_copy_init_active=0;\n  KuAtomicRefcount* __ku_scalar_phase=NULL;\n");
            if !self.scalar_regions.regions.is_empty() || !self.scalar_loops.loops.is_empty() {
                out.push_str("  int __ku_region_pending=0, __ku_region_cleanup_dirty=0;\n  uint32_t __ku_region_cleanup_state=UINT32_MAX;\n");
            }
        }
        if self.range_active.get() {
            out.push_str("  int __ku_range_unselected=1;\n  int __ku_range_fast=0;\n");
        }
        for (index, slot) in self.function.slots.iter().enumerate() {
            out.check()?;
            if self.scalar_cache_active.get() && self.cached_scalar(SlotId(index)) {
                out.push_str(&format!(
                    "  {} cached_{index}=(frame->header.initialized & (UINT64_C(1)<<{index})) ? frame->s_{index} : {};\n",
                    c_type(self.slot_type(SlotId(index))?)?, c_zero_initializer(self.slot_type(SlotId(index))?)?));
            } else if !self.persistent.contains(&index) {
                let TaskSlotType::Value { ty, .. } = &slot.ty else {
                    return Err(unsupported("Task slots must be persistent"));
                };
                out.push_str(&format!(
                    "  {} slot_{index} = {};\n",
                    c_type(ty)?,
                    c_zero_initializer(ty)?
                ));
            }
        }
        if self.reservation_supported() {
            out.push_str(&format!("  if (!cleanup && clock->host && {}_pure_operations(frame->header.state)) {{\n    KuTaskAdapterHostV1* reserve_host=(KuTaskAdapterHostV1*)clock->host;\n    size_t capacity=ku_task_driver_compute_reserve_begin(reserve_host->ticket,reserve_host->control);\n    if (capacity) {{\n      __ku_reservation_mode=1;\n      __ku_reservation_limit=capacity==SIZE_MAX ? 0u : capacity;\n      __ku_dispatch_budget=__ku_reservation_limit;\n      __ku_reservation_open=capacity!=SIZE_MAX;\n      if (capacity==SIZE_MAX) {{\n",self.prefix));
            self.emit_reservation_yield(out, None);
            out.push_str("      }\n    }\n  }\n");
        }
        out.push_str("  goto ku_task_dispatch;\nku_task_dispatch:;\n");
        // A general dispatcher may call a clock/check/host helper. Its view
        // must include every prior Copy initialization before that call.
        self.emit_scalar_init_flush(out);
        if self.reservation_supported() {
            out.push_str(&format!("  if (__ku_reservation_open) {{\n    size_t operations={}_pure_operations(frame->header.state);\n    if (!operations) {{\n", self.prefix));
            self.emit_reservation_close(out, false);
            out.push_str("    } else if (operations>KU_TASK_DRIVER_COMPUTE_PHASE_OPERATIONS || __ku_reservation_ops>KU_TASK_DRIVER_COMPUTE_MAX_OPERATIONS-operations) {\n");
            out.push_str("      if (operations>KU_TASK_DRIVER_COMPUTE_PHASE_OPERATIONS) __ku_charge_unchanged=0;\n");
            self.emit_reservation_yield(out, None);
            out.push_str("    }\n  }\n");
        }
        out.push_str(
            "  if (cleanup && clock->now_ms(clock->context) >= frame->header.cleanup_deadline_ms) {\n\
                 frame->header.cleanup_timed_out = 1;\n\
                 goto ku_task_terminated;\n\
               }\n",
        );
        if self.hosted {
            if self.finally.state_cleanup.is_empty() {
                out.push_str("  if (!cleanup && ku_task_control_atomic_load(&((KuTaskAdapterHostV1*)clock->host)->control->phase)!=KU_TASK_CONTROL_LIVE) { frame->header.cleanup_state=UINT32_MAX; frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING; }\n");
            } else {
                out.push_str(&format!("  if (!cleanup) {{ frame->header.cleanup_state={}_finally_cleanup(frame->header.state); if (ku_task_control_atomic_load(&((KuTaskAdapterHostV1*)clock->host)->control->phase)!=KU_TASK_CONTROL_LIVE) {{ frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING; }} }}\n",self.prefix));
                out.push_str("  if (!cleanup && frame->finally_unwind_active && clock->now_ms(clock->context)>=frame->finally_unwind_deadline) { frame->header.has_exit_deadline=1u; frame->header.exit_deadline=frame->finally_unwind_deadline;\n");
                self.emit_runtime_error(out,"ku_error_make(ku_string_static((const uint8_t*)\"task\",4),ku_string_static((const uint8_t*)\"shutdown_timeout\",16),ku_string_static((const uint8_t*)\"finally cleanup deadline expired\",32))")?;
                out.push_str("  }\n");
            }
        }
        if self.cooperative {
            let borrowed =
                self.function
                    .slots
                    .iter()
                    .enumerate()
                    .fold(0u64, |mask, (index, slot)| {
                        if matches!(&slot.ty, TaskSlotType::Value { borrowed: true, .. }) {
                            mask | (1u64 << index)
                        } else {
                            mask
                        }
                    });
            out.push_str(&format!("  if (!cleanup && clock->host && !(local_initialized & UINT64_C({borrowed}))) {{\n  if (!__ku_dispatch_budget) {{\n    KuTaskAdapterHostV1* yield_host=(KuTaskAdapterHostV1*)clock->host;\n    ku_task_driver_note_quantum_yield(yield_host->ticket,yield_host->control,__ku_charge_unchanged);\n    frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING;\n  }}\n  --__ku_dispatch_budget;\n  }}\n"));
        }
        if self.range_active.get() {
            let range = self.range_plan.as_ref().unwrap();
            let (guard_low, guard_high) = range.guard_bounds();
            let guard = range
                .guard_slots
                .iter()
                .map(|slot| {
                    format!(
                        "(cached_{slot}>=INT64_C({guard_low}) && cached_{slot}<=INT64_C({guard_high}))"
                    )
                })
                .collect::<Vec<_>>()
                .join(" && ");
            // This selector follows the original phase and budget checks. The
            // selected initial body has ALREADY consumed one logical unit.
            out.push_str(&format!("  if (__ku_range_unselected) {{ __ku_range_unselected=0; __ku_range_fast=!cleanup && ({guard}); }}\n"));
        }
        out.push_str("  switch (frame->header.state) {\n");
        for index in 0..self.function.states.len() {
            out.push_str(&format!("  case {index}u:\n"));
            self.emit_scalar_loop_dispatch_entry(out, index);
            self.emit_scalar_region_dispatch_entry(out, index);
            if self.range_active.get() && self.scalar_direct_state(index) {
                out.push_str(&format!("    if (__ku_range_fast) goto ku_task_range_state_{index}; goto ku_task_state_{index};\n"));
            } else {
                out.push_str(&format!("    goto ku_task_state_{index};\n"));
            }
        }
        out.push_str(
            "  default: frame->header.running = 0; return KU_TASK_FRAME_INVALID_STATE;\n  }\n",
        );
        let states = self
            .function
            .states
            .iter()
            .enumerate()
            .map(|(index, state)| (index, state, false))
            .chain(
                self.function
                    .states
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| {
                        self.range_active.get() && self.range_plan.as_ref().unwrap().states[*index]
                    })
                    .map(|(index, state)| (index, state, true)),
            );
        for (index, state, range_fast) in states {
            out.check()?;
            self.range_fast.set(range_fast);
            let cached_init = self.scalar_cache_active.get() && self.scalar_direct_state(index);
            self.scalar_init_cache_active.set(cached_init);
            if self.scalar_direct_state(index) {
                self.emit_scalar_checkpoint(out, index);
            }
            if range_fast {
                out.push_str(&format!("ku_task_range_state_{index}:;\n"));
            } else {
                out.push_str(&format!("ku_task_state_{index}:;\n"));
            }
            if cached_init {
                let mask = self.scalar_cache_mask.get();
                out.push_str(&format!(
                    "  if (!__ku_copy_init_active) {{ __ku_copy_initialized=frame->header.initialized & UINT64_C({mask}); __ku_copy_init_active=1; }}\n"
                ));
            } else {
                // Also guard direct label entry: future non-pure transitions
                // must never expose a stale bitmap to a callback or _check.
                self.emit_scalar_init_flush(out);
            }
            if self.cooperative && !self.scalar_charge_state(state) {
                self.emit_compute_close(out);
                out.push_str("  __ku_charge_unchanged=0;\n");
            }
            for (operation_id, operation) in state.operations.iter().enumerate() {
                out.check()?;
                self.reservation_error_operations
                    .set(Some(operation_id + 1));
                self.emit_operation(out, operation, index, operation_id)?;
            }
            self.reservation_error_operations.set(None);
            self.emit_reservation_state_operations(out, state.operations.len() + 1);
            match &state.terminator {
                TaskTerminator::Jump { target } => {
                    self.emit_transition(out, target.0);
                }
                TaskTerminator::Branch {
                    condition,
                    then_state,
                    else_state,
                } => {
                    out.push_str(&format!("  if ({}) {{\n", self.place(*condition)));
                    self.emit_transition(out, then_state.0);
                    out.push_str("  } else {\n");
                    self.emit_transition(out, else_state.0);
                    out.push_str("  }\n");
                }
                TaskTerminator::Suspend { resume, cleanup } => {
                    if self.cooperative {
                        /* Source-loop latches share the finite dispatch quantum.
                         * Timer/Await/Blocking terminators still publish genuine
                         * waits; raw frame fixtures preserve their old latch ABI. */
                        out.push_str(&format!("  if (cleanup) goto ku_task_terminated;\n  frame->header.cleanup_state={}u;\n",cleanup.0));
                        self.emit_transition(out, resume.0);
                        continue;
                    }
                    out.push_str(&format!(
                        "  if (cleanup) goto ku_task_terminated;\n\
                           frame->header.state = {}u;\n\
                           frame->header.cleanup_state = {}u;\n\
                           frame->header.status = KU_TASK_FRAME_PENDING;\n\
                           frame->header.running = 0;\n\
                           return KU_TASK_FRAME_PENDING;\n",
                        resume.0, cleanup.0
                    ));
                }
                TaskTerminator::ScopeDrain { scope, ready, .. } => {
                    if self.scalar_direct_state(index) {
                        // The verified immutable descriptor has an empty Task
                        // manifest. No owner/receipt/host operation can run here;
                        // this is exactly scope_continue's successful witness.
                        // Keep its status/cleanup facts but omit re-validating
                        // the complete frame at every scalar loop iteration.
                        out.push_str("  if (cleanup) goto ku_task_terminated;\n  frame->header.cleanup_state=UINT32_MAX;\n  frame->header.status=KU_TASK_FRAME_PENDING;\n");
                        self.emit_transition(out, ready.0);
                        continue;
                    }
                    if self.cooperative && self.scopes[scope.0].task_mask == 0 {
                        /* A statically empty Task manifest has no receipt or
                         * asynchronous retirement to await. Use the same typed
                         * continuation witness inside this dispatch quantum. */
                        out.push_str(&format!("  if (cleanup) goto ku_task_terminated;\n  {{ const KuTaskFrameScopeDescriptorV1* descriptor={}_scope_lookup(frame->header.state);\n  if (!descriptor || descriptor->task_mask) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n  frame->header.cleanup_state=descriptor->cleanup_state; frame->header.status=KU_TASK_FRAME_SCOPE_REQUEST; frame->header.running=0;\n  uint32_t continued={}_scope_continue(frame,sizeof(*frame),KU_TASK_FRAME_ABI_VERSION,descriptor->scope_id);\n  if(continued!=KU_TASK_FRAME_OK)return continued;\n  frame->header.running=1; goto ku_task_dispatch;\n  }}\n",self.prefix,self.prefix));
                        continue;
                    }
                    out.push_str(&format!(
                        "  if (cleanup) goto ku_task_terminated;\n  {{ const KuTaskFrameScopeDescriptorV1* descriptor={}_scope_lookup(frame->header.state);\n  if (!descriptor) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n  frame->header.cleanup_state=descriptor->cleanup_state;\n  frame->header.status=KU_TASK_FRAME_SCOPE_REQUEST;\n  frame->header.running=0;\n  return KU_TASK_FRAME_SCOPE_REQUEST;\n  }}\n",
                        self.prefix
                    ));
                }
                TaskTerminator::Complete { value } => {
                    out.push_str("  if (cleanup) goto ku_task_terminated;\n");
                    out.push_str(&format!(
                        "  frame->result = {};\n",
                        c_move_value(self.slot_type(*value)?, &self.place(*value))?
                    ));
                    self.set_init(out, *value, false);
                    out.push_str("  frame->header.result_initialized = 1;\n");
                    self.emit_all_slot_drops(out, true)?;
                    out.push_str(
                        "  frame->header.status = KU_TASK_FRAME_READY;\n\
                           frame->header.running = 0;\n\
                           return KU_TASK_FRAME_READY;\n",
                    );
                }
                TaskTerminator::Exit { value } => {
                    out.push_str("  if (cleanup) goto ku_task_terminated;\n");
                    out.push_str(&format!(
                        "  frame->result = {};\n",
                        c_move_value(self.slot_type(*value)?, &self.place(*value))?
                    ));
                    self.set_init(out, *value, false);
                    out.push_str(
                        "  frame->header.result_initialized = 1;\n\
                           frame->header.exit_class = KU_TASK_EXIT_USER_RESULT;\n\
                           frame->header.has_exit_deadline = 0;\n\
                           frame->header.exit_deadline = 0;\n",
                    );
                    self.emit_exit_staged(out);
                }
                TaskTerminator::TryResult {
                    src,
                    ok_value,
                    err_result,
                    ok,
                    err,
                } => {
                    let suffix = c_type_suffix(match self.slot_type(*src)? {
                        IrType::Result(inner) => inner,
                        _ => return Err(unsupported("TryResult requires Result")),
                    })?;
                    out.push_str(&format!(
                        "  {{ {} taken=ku_result_move_{suffix}(&{});\n",
                        c_type(self.slot_type(*src)?)?,
                        self.place(*src)
                    ));
                    self.set_init(out, *src, false);
                    out.push_str("  if (taken.ok) {\n");
                    out.push_str(&format!(
                        "    {}={};\n",
                        self.place(*ok_value),
                        c_move_value(self.slot_type(*ok_value)?, "taken.value")?
                    ));
                    self.set_init(out, *ok_value, true);
                    let error_place = if crate::ir::task::error_type(self.slot_type(*err_result)?) {
                        self.place(*err_result)
                    } else {
                        format!("{}.error", self.place(*err_result))
                    };
                    out.push_str(&format!("    frame->header.state={}u;\n  }} else {{\n    {error_place}=ku_error_move(&taken.error);\n",ok.0));
                    self.set_init(out, *err_result, true);
                    out.push_str(&format!("    frame->header.state={}u;\n  }}\n  ku_result_drop_{suffix}(&taken); }}\n  goto ku_task_dispatch;\n",err.0));
                }
                TaskTerminator::Timer {
                    millis,
                    dst,
                    ready,
                    cleanup,
                } => {
                    out.push_str("  if (cleanup) goto ku_task_terminated;\n");
                    out.push_str(&format!("  {{\n  frame->header.cleanup_state={}u;\n  uint32_t timer_status=ku_task_host_timer((KuTaskAdapterHostV1*)clock->host,{},&{});\n  if (timer_status==KU_TASK_CONTROL_PENDING) {{ frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING; }}\n  if (timer_status==KU_TASK_HOST_TIMER_OVERFLOW) {{\n", cleanup.0, self.place(*millis), self.place(*dst)));
                    self.emit_runtime_error(out, "ku_error_make(ku_string_static((const uint8_t*)\"time\",4),ku_string_static((const uint8_t*)\"invalid_duration\",16),ku_string_static((const uint8_t*)\"time.sleep duration is too large for this platform\",50))")?;
                    out.push_str("  }\n  if (timer_status!=KU_TASK_CONTROL_OK) { frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }\n");
                    self.set_init(out, *dst, true);
                    out.push_str(&format!(
                        "  frame->header.state={}u;\n  goto ku_task_dispatch;\n  }}\n",
                        ready.0
                    ));
                }
                TaskTerminator::BlockingWrite {
                    path,
                    content,
                    dst,
                    ready,
                    cleanup,
                } => {
                    out.push_str("  if (cleanup) goto ku_task_terminated;\n");
                    out.push_str(&format!("  {{\n  frame->header.cleanup_state={}u;\n  uint32_t written=ku_task_host_blocking_write((KuTaskAdapterHostV1*)clock->host,{}, {}, &{});\n  if (written==KU_TASK_CONTROL_PENDING) {{ frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING; }}\n  if (written!=KU_TASK_CONTROL_OK) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n",cleanup.0,self.place(*path),self.place(*content),self.place(*dst)));
                    self.set_init(out, *dst, true);
                    out.push_str(&format!(
                        "  frame->header.state={}u;\n  goto ku_task_dispatch;\n  }}\n",
                        ready.0
                    ));
                }
                TaskTerminator::BlockingRead {
                    path,
                    dst,
                    ready,
                    cleanup,
                } => {
                    out.push_str("  if (cleanup) goto ku_task_terminated;\n");
                    out.push_str(&format!(
                        "  {{\n  frame->header.cleanup_state={}u;\n",
                        cleanup.0
                    ));
                    let mut path_place = self.place(*path);
                    if matches!(self.slot_type(*path)?, IrType::Nullable(_)) {
                        // A raw frame cannot submit an absent path even if it
                        // skips the source-level null refinement.
                        out.push_str(&format!("  if ({path_place}.is_null) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n"));
                        path_place.push_str(".value");
                    }
                    out.push_str(&format!("  uint32_t read_status=ku_task_host_blocking_read((KuTaskAdapterHostV1*)clock->host,{path_place}, &{});\n  if (read_status==KU_TASK_CONTROL_PENDING) {{ frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING; }}\n  if (read_status!=KU_TASK_CONTROL_OK) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n",self.place(*dst)));
                    self.set_init(out, *dst, true);
                    out.push_str(&format!(
                        "  frame->header.state={}u;\n  goto ku_task_dispatch;\n  }}\n",
                        ready.0
                    ));
                }
                TaskTerminator::BlockingReadDir {
                    path,
                    dst,
                    ready,
                    cleanup,
                } => {
                    out.push_str("  if (cleanup) goto ku_task_terminated;\n");
                    out.push_str(&format!("  {{\n  frame->header.cleanup_state={}u;\n  uint32_t read_status=ku_task_host_blocking_read_dir((KuTaskAdapterHostV1*)clock->host,{}, &{});\n  if (read_status==KU_TASK_CONTROL_PENDING) {{ frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING; }}\n  if (read_status!=KU_TASK_CONTROL_OK) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n", cleanup.0, self.place(*path), self.place(*dst)));
                    self.set_init(out, *dst, true);
                    out.push_str(&format!(
                        "  frame->header.state={}u;\n  goto ku_task_dispatch;\n  }}\n",
                        ready.0
                    ));
                }
                TaskTerminator::BlockingNet {
                    operation,
                    inputs,
                    dst,
                    ready,
                    cleanup,
                } => {
                    out.push_str("  if (cleanup) goto ku_task_terminated;\n");
                    out.push_str(&format!(
                        "  {{\n  frame->header.cleanup_state={}u;\n",
                        cleanup.0
                    ));
                    let kind = match operation {
                        TaskNetOperation::Connect => 5,
                        TaskNetOperation::Read => 6,
                        TaskNetOperation::Write => 7,
                        TaskNetOperation::Close => 8,
                        TaskNetOperation::HttpGet
                        | TaskNetOperation::HttpPost
                        | TaskNetOperation::HttpRequest
                        | TaskNetOperation::HttpRequestObject => 10,
                    };
                    if *operation == TaskNetOperation::HttpRequestObject {
                        let object = self.place(
                            inputs[0].ok_or_else(|| unsupported("HTTP configuration absent"))?,
                        );
                        out.push_str(&format!("  uint32_t net_status=ku_task_host_http_object((KuTaskAdapterHostV1*)clock->host,{object},&{});\n",self.place(*dst)));
                    } else if matches!(
                        operation,
                        TaskNetOperation::HttpGet
                            | TaskNetOperation::HttpPost
                            | TaskNetOperation::HttpRequest
                    ) {
                        let url =
                            self.place(inputs[0].ok_or_else(|| unsupported("HTTP URL absent"))?);
                        let body = inputs[1]
                            .map(|v| self.place(v))
                            .unwrap_or_else(|| "(KuString){0}".into());
                        let method = inputs[2].map(|v| self.place(v)).unwrap_or_else(|| {
                            if *operation == TaskNetOperation::HttpPost {
                                "ku_string_static((const uint8_t*)\"POST\",4)".into()
                            } else {
                                "ku_string_static((const uint8_t*)\"GET\",3)".into()
                            }
                        });
                        let timeout = inputs[3]
                            .map(|v| self.place(v))
                            .unwrap_or_else(|| "5000".into());
                        let max = inputs[4]
                            .map(|v| self.place(v))
                            .unwrap_or_else(|| "1000000".into());
                        let names = inputs[5]
                            .map(|v| self.place(v))
                            .unwrap_or_else(|| "(KuArray_str){0}".into());
                        let values = inputs[6]
                            .map(|v| self.place(v))
                            .unwrap_or_else(|| "(KuArray_str){0}".into());
                        let config_fault = inputs[8]
                            .map(|v| self.place(v))
                            .unwrap_or_else(|| "0".into());
                        out.push_str(&format!("  uint32_t net_status=ku_task_host_http((KuTaskAdapterHostV1*)clock->host,{method},{url},{body},{},{names},{values},{timeout},{max},{config_fault},&{});\n",u32::from(inputs[1].is_some()),self.place(*dst)));
                    } else if *operation == TaskNetOperation::Connect {
                        out.push_str("  KuValue config[9]; uint16_t present=0; memset(config,0,sizeof(config));\n");
                        for (index, input) in inputs.iter().enumerate() {
                            if let Some(input) = input {
                                let wrapper = match index {
                                    0 | 7 | 8 => "ku_v_str",
                                    6 => "ku_v_bool",
                                    _ => "ku_v_int",
                                };
                                out.push_str(&format!("  config[{index}]={wrapper}({}); present|=(uint16_t)(1u<<{index});\n", self.place(*input)));
                            }
                        }
                        out.push_str(&format!("  uint32_t net_status=ku_task_host_net_connect((KuTaskAdapterHostV1*)clock->host,config,present,&{});\n", self.place(*dst)));
                    } else {
                        let client = self.place(
                            inputs[0].ok_or_else(|| unsupported("net client input is absent"))?,
                        );
                        let argument = match operation {
                            TaskNetOperation::Read | TaskNetOperation::Write => self.place(
                                inputs[1].ok_or_else(|| unsupported("net data input is absent"))?,
                            ),
                            _ => "0".into(),
                        };
                        if *operation == TaskNetOperation::Read {
                            out.push_str(&format!("  uint32_t net_status=ku_task_host_net_read((KuTaskAdapterHostV1*)clock->host,&{client},{argument},&{});\n", self.place(*dst)));
                        } else {
                            out.push_str("  KuResult_null net_result={0};\n");
                            let bytes = if *operation == TaskNetOperation::Write {
                                argument
                            } else {
                                "(KuBytes){0}".into()
                            };
                            out.push_str(&format!("  uint32_t net_status=ku_task_host_net_write_close((KuTaskAdapterHostV1*)clock->host,&{client},{bytes},{kind}u,&net_result);\n"));
                        }
                    }
                    if matches!(
                        operation,
                        TaskNetOperation::HttpGet
                            | TaskNetOperation::HttpPost
                            | TaskNetOperation::HttpRequest
                            | TaskNetOperation::HttpRequestObject
                    ) {
                        out.push_str("  if (net_status==KU_TASK_HTTP_CONFIG_ERROR) {\n");
                        self.emit_runtime_error(
                            out,
                            &format!("ku_error_move(&{}.error)", self.place(*dst)),
                        )?;
                        out.push_str("  }\n");
                    }
                    out.push_str("  if (net_status==KU_TASK_CONTROL_PENDING) { frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING; }\n  if (net_status!=KU_TASK_CONTROL_OK) { frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }\n");
                    if *operation == TaskNetOperation::Write {
                        out.push_str(&format!("  {}=net_result;\n", self.place(*dst)));
                    } else if *operation == TaskNetOperation::Close {
                        out.push_str("  if (!net_result.ok) {\n");
                        self.emit_runtime_error(out, "ku_error_move(&net_result.error)")?;
                        out.push_str("  }\n");
                        self.set_init(
                            out,
                            inputs[0].ok_or_else(|| unsupported("net close missing client"))?,
                            false,
                        );
                        out.push_str(&format!("  {}=0;\n", self.place(*dst)));
                    }
                    self.set_init(out, *dst, true);
                    out.push_str(&format!(
                        "  frame->header.state={}u;\n  goto ku_task_dispatch;\n  }}\n",
                        ready.0
                    ));
                }
                TaskTerminator::PgQuery {
                    client,
                    sql,
                    params,
                    typed,
                    dst,
                    ready,
                    cleanup,
                } => {
                    out.push_str("  if (cleanup) goto ku_task_terminated;\n");
                    let call = if let Some((param_types, result_types)) = typed {
                        let params = self.place(*params);
                        format!("ku_task_host_pg_query_one_typed((KuTaskAdapterHostV1*)clock->host,{},{},{params}.data,{params}.len,{},{},&{})",self.place(*client),self.place(*sql),self.place(*param_types),self.place(*result_types),self.place(*dst))
                    } else {
                        format!(
                            "ku_task_host_pg_query((KuTaskAdapterHostV1*)clock->host,{},{},{},&{})",
                            self.place(*client),
                            self.place(*sql),
                            self.place(*params),
                            self.place(*dst)
                        )
                    };
                    out.push_str(&format!("  {{\n  frame->header.cleanup_state={}u;\n  uint32_t pg_status={call};\n  if (pg_status==KU_TASK_CONTROL_PENDING) {{ frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING; }}\n  if (pg_status!=KU_TASK_CONTROL_OK) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n",cleanup.0));
                    self.set_init(out, *dst, true);
                    out.push_str(&format!(
                        "  frame->header.state={}u;\n  goto ku_task_dispatch;\n  }}\n",
                        ready.0
                    ));
                }
                TaskTerminator::BlockingExists {
                    path,
                    dst,
                    ready,
                    cleanup,
                } => {
                    out.push_str("  if (cleanup) goto ku_task_terminated;\n");
                    out.push_str(&format!("  {{\n  frame->header.cleanup_state={}u;\n  KuResult_bool checked={{0}};\n  uint32_t exists_status=ku_task_host_blocking_exists((KuTaskAdapterHostV1*)clock->host,{}, &checked);\n  if (exists_status==KU_TASK_CONTROL_PENDING) {{ frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING; }}\n  if (exists_status!=KU_TASK_CONTROL_OK) {{ ku_result_drop_bool(&checked); frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n  if (!checked.ok) {{\n", cleanup.0, self.place(*path)));
                    self.emit_runtime_error(out, "ku_error_move(&checked.error)")?;
                    out.push_str(&format!(
                        "  }}\n  {}=checked.value;\n  ku_result_drop_bool(&checked);\n",
                        self.place(*dst)
                    ));
                    self.set_init(out, *dst, true);
                    out.push_str(&format!(
                        "  frame->header.state={}u;\n  goto ku_task_dispatch;\n  }}\n",
                        ready.0
                    ));
                }
                TaskTerminator::Await {
                    task,
                    dst,
                    ready,
                    cleanup,
                } => {
                    let field = super::task_adapter::outcome_field(self.slot_type(*dst)?)?;
                    let IrType::Result(inner) = self.slot_type(*dst)? else {
                        return Err(unsupported("Await output must be Result"));
                    };
                    let suffix = c_type_suffix(inner)?;
                    out.push_str(&format!("  {{\n  frame->header.cleanup_state={}u;\n  KuTaskAdapterOutcomeV1 received={{0}};\n  uint32_t awaited=ku_task_host_await((KuTaskAdapterHostV1*)clock->host,&{},&received);\n  if (awaited==KU_TASK_CONTROL_PENDING) {{ frame->header.status=KU_TASK_FRAME_PENDING; frame->header.running=0; return KU_TASK_FRAME_PENDING; }}\n  if (awaited!=KU_TASK_CONTROL_OK) {{ ku_task_outcome_drop(&received); frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n",cleanup.0,self.place(*task)));
                    self.set_init(out, *task, false);
                    if let Some(kind) = super::task_adapter::outcome_nominal_kind_symbol(inner) {
                        out.push_str(&format!("  if (received.result_kind!={kind}) {{ ku_task_outcome_drop(&received); frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n"));
                    }
                    let unpack = if let Some(layout) =
                        crate::ir::task::enum_layout(self.layouts, inner)
                            .filter(|layout| crate::ir::task::enum_str_variant(layout).is_some())
                    {
                        out.push_str(&format!("  if (received.value.{field}.ok && (uint32_t)received.value.{field}.tag>={}u) {{ ku_task_outcome_drop(&received); frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n", layout.variants.len()));
                        format!("ku_task_unpack_{suffix}")
                    } else {
                        format!("ku_result_move_{suffix}")
                    };
                    out.push_str("  if (received.exit_class==KU_TASK_EXIT_RUNTIME_FAILURE) {\n    frame->header.has_exit_deadline=received.has_cleanup_deadline;\n    frame->header.exit_deadline=received.cleanup_deadline;\n");
                    self.emit_runtime_error(
                        out,
                        &format!("ku_error_move(&received.value.{field}.error)"),
                    )?;
                    out.push_str("  }\n");
                    out.push_str(&format!("  {}={unpack}(&received.value.{field});\n  ku_task_outcome_drop(&received);\n",self.place(*dst)));
                    self.set_init(out, *dst, true);
                    out.push_str(&format!(
                        "  frame->header.state={}u;\n  goto ku_task_dispatch;\n  }}\n",
                        ready.0
                    ));
                }
                TaskTerminator::Terminate => {
                    out.push_str(
                        "  if (!cleanup) { frame->header.running = 0; return KU_TASK_FRAME_INVALID_STATE; }\n  goto ku_task_terminated;\n",
                    );
                }
            }
        }
        self.emit_scalar_regions(out)?;
        self.emit_scalar_loops(out)?;
        self.scalar_init_cache_active.set(false);
        self.range_fast.set(false);
        if !self.finally.state_cleanup.is_empty() {
            out.push_str("ku_task_protected_failure:;\n  switch (frame->header.state) {\n");
            for (state, region) in self.finally.regions.iter().enumerate() {
                if let Some(region) = region {
                    out.push_str(&format!("  case {state}u:\n"));
                    for index in (0..self.function.slots.len()).rev() {
                        if self.finally.region_slots[region.0] & (1u64 << index) != 0
                            && self.owns_slot(SlotId(index))
                        {
                            self.emit_slot_drop(out, SlotId(index))?;
                        }
                    }
                    if let Some(outer) = self.finally.state_cleanup[state] {
                        out.push_str(&format!(
                            "  frame->header.state={}u; goto ku_task_dispatch;\n",
                            outer.0
                        ));
                    } else {
                        out.push_str("  goto ku_task_terminated;\n");
                    }
                }
            }
            out.push_str("  default: goto ku_task_terminated;\n  }\n");
        }
        out.push_str("ku_task_terminated:;\n");
        self.emit_scalar_init_flush(out);
        out.push_str("  if (clock->now_ms(clock->context) >= frame->header.cleanup_deadline_ms) frame->header.cleanup_timed_out = 1;\n");
        self.emit_all_slot_drops(out, true)?;
        if !self.finally.state_cleanup.is_empty() {
            out.push_str(&format!("  if ((frame->header.status==KU_TASK_FRAME_CANCELLED || frame->header.status==KU_TASK_FRAME_TIMED_OUT) && frame->header.result_initialized) {{ frame->header.result_initialized=0; {} }}\n",drop_statement(&self.function.result,"frame->result")?));
        }
        out.push_str(
            "  frame->header.running = 0;\n\
               return frame->header.status;\n}\n",
        );
        Ok(())
    }

    fn emit_text_result(&self, out: &mut COutput, dst: SlotId, expr: &str) -> KuResult<()> {
        let destination = self.place(dst);
        out.push_str("  { KuTaskAdapterHostV1* __ku_text_host=(KuTaskAdapterHostV1*)clock->host;\n  if (!__ku_text_host || __ku_text_host->allocation_host_bytes!=sizeof(*__ku_text_host) || __ku_text_host->allocation_host_abi!=KU_TASK_ALLOCATION_HOST_ABI_VERSION || !__ku_text_host->ticket || !__ku_text_host->control || !__ku_text_host->allocation_context || !__ku_text_host->reconcile_charge || __ku_task_sync_allocation.reserve) { frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }\n  uint32_t __ku_charge=__ku_text_host->reconcile_charge(__ku_text_host->allocation_context);\n");
        self.emit_string_allocation_check(out, "__ku_charge")?;
        if self.poll_unicode {
            out.push_str("  __ku_transform_owner=cleanup?NULL:__ku_text_host;\n");
        }
        out.push_str(&format!("  __ku_task_sync_allocation=(KuTaskSyncAllocation){{__ku_task_sync_reserve,__ku_text_host->ticket,0u,false}};\n  {destination}={expr};\n  uint32_t __ku_status=__ku_task_sync_allocation.status;\n  __ku_task_sync_allocation=(KuTaskSyncAllocation){{0}};\n"));
        if self.poll_unicode {
            out.push_str("  __ku_transform_owner=NULL;\n");
        }
        self.set_init(out, dst, true);
        out.push_str(
            "  __ku_charge=__ku_text_host->reconcile_charge(__ku_text_host->allocation_context);\n",
        );
        self.emit_string_allocation_check(out, "__ku_charge")?;
        self.emit_string_allocation_check(out, "__ku_status")?;
        // Only a terminal control transition interrupts text work.
        // Dispatch to the normal cancellation path after resetting
        // the bridge and publishing a droppable result slot.
        out.push_str("  if (!cleanup && ku_task_control_atomic_load(&__ku_text_host->control->phase)!=KU_TASK_CONTROL_LIVE) goto ku_task_dispatch;\n");
        out.push_str("  }\n");

        Ok(())
    }

    /// A failed non-Result time conversion uses the Task's runtime-failure
    /// edge. It must not abort the reactor or initialize a partial Time slot.
    fn emit_time_guard(
        &self,
        out: &mut COutput,
        state: usize,
        failure: &str,
        message: &str,
    ) -> KuResult<()> {
        out.push_str(&format!("  if ({failure}) {{\n"));
        if self.scalar_direct_state(state) {
            out.push_str(&format!("  frame->header.state={state}u;\n"));
        }
        self.emit_runtime_error(
            out,
            &format!(
                "ku_error_make({}, {}, {})",
                c_static_utf8_string("time"),
                c_static_utf8_string("invalid_time"),
                c_static_utf8_string(message)
            ),
        )?;
        out.push_str("  }\n");
        Ok(())
    }

    fn emit_operation(
        &self,
        out: &mut COutput,
        operation: &TaskOp,
        state: usize,
        operation_id: usize,
    ) -> KuResult<()> {
        match operation {
            TaskOp::SyncCall {
                dst,
                name,
                result,
                arguments,
                string_views,
                ..
            } => {
                let result_type = self.slot_type(*dst)?;
                let drop_result = drop_statement(result_type, &self.place(*dst))?;
                out.push_str("  {\n  KuTaskAdapterHostV1* __ku_call_host=(KuTaskAdapterHostV1*)clock->host;\n  if (!__ku_call_host || __ku_call_host->allocation_host_bytes!=sizeof(*__ku_call_host) || __ku_call_host->allocation_host_abi!=KU_TASK_ALLOCATION_HOST_ABI_VERSION || !__ku_call_host->ticket || !__ku_call_host->control || !__ku_call_host->allocation_context || !__ku_call_host->reconcile_charge) { frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }\n  uint32_t __ku_call_charge=__ku_call_host->reconcile_charge(__ku_call_host->allocation_context);\n");
                self.emit_string_allocation_check(out, "__ku_call_charge")?;
                out.push_str("  if (__ku_task_sync_allocation.reserve) { frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }\n  __ku_task_sync_allocation=(KuTaskSyncAllocation){__ku_task_sync_reserve,__ku_call_host->ticket,0u,false};\n");
                if self.poll_unicode {
                    out.push_str("  __ku_transform_owner=cleanup?NULL:__ku_call_host;\n");
                }
                let values = arguments
                    .iter()
                    .enumerate()
                    .map(|(i, argument)| {
                        if string_views & (1u64 << i) != 0 {
                            Ok(format!("&{}", self.place(*argument)))
                        } else {
                            c_move_value(self.slot_type(*argument)?, &self.place(*argument))
                        }
                    })
                    .collect::<KuResult<Vec<_>>>()?
                    .join(", ");
                // The ordinary function owns only by-value arguments and its own
                // return/error/finally boundary. No Task or hidden clone exists.
                if *result == IrType::Void {
                    out.push_str(&format!(
                        "  {}({values});\n  {}=0;\n",
                        super::c_symbol(name),
                        self.place(*dst)
                    ));
                } else {
                    out.push_str(&format!(
                        "  {}={}({values});\n",
                        self.place(*dst),
                        super::c_symbol(name)
                    ));
                }
                if self.poll_unicode {
                    out.push_str("  __ku_transform_owner=NULL;\n");
                }
                out.push_str("  uint32_t __ku_call_allocation=__ku_task_sync_allocation.status;\n  __ku_task_sync_allocation=(KuTaskSyncAllocation){0};\n");
                for (i, argument) in arguments.iter().enumerate() {
                    if string_views & (1u64 << i) == 0 && self.owns_slot(*argument) {
                        self.set_init(out, *argument, false);
                    }
                }
                self.set_init(out, *dst, true);
                out.push_str("  KuSyncExitSignal __ku_call_signal=__ku_sync_take();\n  if (__ku_call_signal.kind!=KU_SYNC_EXIT_NONE && __ku_call_allocation==KU_TASK_DRIVER_OK) {\n");
                out.push_str(&format!("  {drop_result}\n"));
                self.set_init(out, *dst, false);
                self.emit_runtime_error(out, "ku_error_make(ku_string_static((const uint8_t*)\"native\",6),ku_string_static((const uint8_t*)\"helper_failed\",13),ku_string_static((const uint8_t*)__ku_sync_error_message(__ku_call_signal),__ku_sync_error_message_length(__ku_call_signal)))")?;
                out.push_str("  }\n  if (__ku_call_allocation!=KU_TASK_DRIVER_OK) {\n");
                out.push_str(&format!("  {drop_result}\n"));
                self.set_init(out, *dst, false);
                self.emit_string_allocation_check(out, "__ku_call_allocation")?;
                out.push_str("  }\n  __ku_call_charge=__ku_call_host->reconcile_charge(__ku_call_host->allocation_context);\n  if (__ku_call_charge!=KU_TASK_DRIVER_OK) {\n");
                out.push_str(&format!("  {drop_result}\n"));
                self.set_init(out, *dst, false);
                self.emit_string_allocation_check(out, "__ku_call_charge")?;
                out.push_str("  }\n  }\n");
            }
            TaskOp::FinallyEnter { .. } | TaskOp::FinallyLeave { .. } => {}
            TaskOp::FinallyUnwindBegin => {
                out.push_str("  if (cleanup) { frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }\n  if (!frame->finally_unwind_active) { frame->finally_unwind_active=1u; frame->finally_unwind_deadline=ku_task_host_deadline((KuTaskAdapterHostV1*)clock->host,UINT64_MAX,1); }\n");
            }
            TaskOp::FinallyUnwindEnd => {
                out.push_str("  if (cleanup || !frame->finally_unwind_active) { frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }\n  frame->finally_unwind_active=0; frame->finally_unwind_deadline=0;\n");
            }
            TaskOp::ScopeExitBegin { exit, .. } => {
                out.push_str(&format!(
                    "  if (cleanup || frame->scope_exit_active) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n  frame->scope_exit_active=1u;\n  frame->scope_exit_id=UINT64_C({});\n  frame->scope_exit_deadline=ku_task_host_deadline((KuTaskAdapterHostV1*)clock->host,UINT64_MAX,1);\n",
                    exit.0
                ));
                if !self.finally.state_cleanup.is_empty() {
                    out.push_str("  if (frame->finally_unwind_active && frame->finally_unwind_deadline < frame->scope_exit_deadline) frame->scope_exit_deadline=frame->finally_unwind_deadline;\n");
                }
            }
            TaskOp::ScopeExitEnd { exit } => {
                out.push_str(&format!(
                    "  if (cleanup || !frame->scope_exit_active || frame->scope_exit_id!=UINT64_C({})) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n  frame->scope_exit_deadline=ku_task_host_deadline((KuTaskAdapterHostV1*)clock->host,frame->scope_exit_deadline,0);\n  if (clock->now_ms(clock->context)>=frame->scope_exit_deadline) {{\n    frame->header.has_exit_deadline=1u; frame->header.exit_deadline=frame->scope_exit_deadline;\n",
                    exit.0
                ));
                self.emit_runtime_error(out,
                    "ku_error_make(ku_string_static((const uint8_t*)\"task\",4),ku_string_static((const uint8_t*)\"shutdown_timeout\",16),ku_string_static((const uint8_t*)\"scope exit cleanup deadline expired\",35))")?;
                out.push_str("  }\n  frame->scope_exit_active=0; frame->scope_exit_id=0; frame->scope_exit_deadline=0;\n");
            }
            // Verified lexical ownership annotation; no runtime stack or bits.
            TaskOp::ScopeEnter { .. } => {}
            TaskOp::EnumStringMove { dst, src, tag } => {
                let extracting = self.slot_type(*dst)? == &IrType::Str;
                let enum_type = self.slot_type(if extracting { *src } else { *dst })?;
                let variant = crate::ir::task::enum_str_layout(self.layouts, enum_type)
                    .ok_or_else(|| unsupported("missing Task enum string layout"))?;
                let field = format!(
                    "payload.{}.{}",
                    c_ident(&variant.name),
                    c_ident(&variant.fields[0].name)
                );
                let source = self.place(*src);
                let destination = self.place(*dst);
                if extracting {
                    out.push_str(&format!("  if ({source}.tag!={tag}) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n  {destination}=ku_string_move(&{source}.{field});\n  {source}.tag=-1;\n"));
                } else {
                    out.push_str(&format!(
                        "  {destination}=({}){{.tag={tag},.{field}=ku_string_move(&{source})}};\n",
                        c_type(enum_type)?
                    ));
                }
                self.set_init(out, *dst, true);
                self.set_init(out, *src, false);
            }
            TaskOp::Unary { dst, op, src } => match op {
                TaskUnaryOp::EnumTag => {
                    out.push_str(&format!(
                        "  {} = (int64_t)({}).tag;\n",
                        self.place(*dst),
                        self.place(*src)
                    ));
                    self.set_init(out, *dst, true);
                }
                TaskUnaryOp::EnumFromInt { tag } => {
                    let ty = self.slot_type(*dst)?;
                    let variant = crate::ir::task::enum_int_layout(self.layouts, ty)
                        .ok_or_else(|| unsupported("missing Task enum constructor layout"))?;
                    out.push_str(&format!(
                        "  {} = ({}){{.tag={tag},.payload.{}.{}={}}};\n",
                        self.place(*dst),
                        c_type(ty)?,
                        c_ident(&variant.name),
                        c_ident(&variant.fields[0].name),
                        self.place(*src),
                    ));
                    self.set_init(out, *dst, true);
                }
                TaskUnaryOp::EnumPayloadInt { tag } => {
                    let variant =
                        crate::ir::task::enum_int_layout(self.layouts, self.slot_type(*src)?)
                            .ok_or_else(|| unsupported("missing Task enum payload layout"))?;
                    let src = self.place(*src);
                    out.push_str(&format!(
                        "  if ({src}.tag!={tag}) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n  {} = {src}.payload.{}.{};\n",
                        self.place(*dst),
                        c_ident(&variant.name),
                        c_ident(&variant.fields[0].name),
                    ));
                    self.set_init(out, *dst, true);
                }
                TaskUnaryOp::Not => {
                    out.push_str(&format!(
                        "  {} = !{};\n",
                        self.place(*dst),
                        self.place(*src)
                    ));
                    self.set_init(out, *dst, true);
                }
                TaskUnaryOp::Negate => {
                    if self.slot_type(*dst)? == &IrType::Float
                        || self.range_fast.get()
                            && self
                                .range_plan
                                .as_ref()
                                .unwrap()
                                .proves(state, operation_id)
                    {
                        out.push_str(&format!(
                            "  {} = -{};\n",
                            self.place(*dst),
                            self.place(*src)
                        ));
                        self.set_init(out, *dst, true);
                    } else {
                        self.emit_checked_integer(
                            out,
                            *dst,
                            &format!("ku_int_neg({}, &{})", self.place(*src), self.place(*dst)),
                            state,
                        )?;
                    }
                }
            },
            TaskOp::Binary {
                dst,
                op,
                left,
                right,
            } => {
                let helper = match op {
                    TaskBinaryOp::Add => Some("ku_int_add"),
                    TaskBinaryOp::Subtract => Some("ku_int_sub"),
                    TaskBinaryOp::Multiply => Some("ku_int_mul"),
                    TaskBinaryOp::Divide => Some("ku_int_div"),
                    TaskBinaryOp::Remainder => Some("ku_int_rem"),
                    _ => None,
                };
                if self.slot_type(*dst)? == &IrType::Float {
                    let operator = match op {
                        TaskBinaryOp::Add => "+",
                        TaskBinaryOp::Subtract => "-",
                        TaskBinaryOp::Multiply => "*",
                        TaskBinaryOp::Divide => "/",
                        _ => return Err(unsupported("invalid floating Task operation")),
                    };
                    if *op == TaskBinaryOp::Divide {
                        out.push_str(&format!("  if ({} == 0) {{\n", self.place(*right)));
                        if self.scalar_direct_state(state) {
                            out.push_str(&format!("  frame->header.state={state}u;\n"));
                        }
                        self.emit_runtime_error(out, r#"ku_error_make((KuString){0},(KuString){0},ku_string_static((const uint8_t*)"division by zero",16))"#)?;
                        out.push_str("  }\n");
                    }
                    out.push_str(&format!(
                        "  {} = ({} {operator} {});\n",
                        self.place(*dst),
                        self.place(*left),
                        self.place(*right)
                    ));
                    self.set_init(out, *dst, true);
                } else if self.range_fast.get()
                    && self
                        .range_plan
                        .as_ref()
                        .unwrap()
                        .proves(state, operation_id)
                {
                    let operator = match op {
                        TaskBinaryOp::Add => "+",
                        TaskBinaryOp::Subtract => "-",
                        TaskBinaryOp::Multiply => "*",
                        TaskBinaryOp::Divide => "/",
                        TaskBinaryOp::Remainder => "%",
                        _ => unreachable!(),
                    };
                    if *op == TaskBinaryOp::Remainder
                        && self
                            .range_plan
                            .as_ref()
                            .unwrap()
                            .proves_unsigned_remainder(state, operation_id)
                    {
                        // The ordinary signed entry domain supplies the real
                        // guard and operand proof. Only this specific operation
                        // is certified nonnegative with a positive divisor;
                        // the rest of the frame retains its signed fast path.
                        out.push_str(&format!(
                            "  {} = (int64_t)((uint64_t){} % (uint64_t){});\n",
                            self.place(*dst),
                            self.place(*left),
                            self.place(*right)
                        ));
                    } else {
                        out.push_str(&format!(
                            "  {} = ({} {operator} {});\n",
                            self.place(*dst),
                            self.place(*left),
                            self.place(*right)
                        ));
                    }
                    self.set_init(out, *dst, true);
                } else if let Some(helper) = helper {
                    self.emit_checked_integer(
                        out,
                        *dst,
                        &format!(
                            "{helper}({}, {}, &{})",
                            self.place(*left),
                            self.place(*right),
                            self.place(*dst)
                        ),
                        state,
                    )?;
                } else if matches!(self.slot_type(*left)?, IrType::Nullable(_))
                    || matches!(self.slot_type(*right)?, IrType::Nullable(_))
                {
                    if !matches!(op, TaskBinaryOp::Equal | TaskBinaryOp::NotEqual) {
                        return Err(unsupported(
                            "nullable Task arithmetic requires a non-null proof",
                        ));
                    }
                    let left_type = self.slot_type(*left)?;
                    let right_type = self.slot_type(*right)?;
                    let inner = match (left_type, right_type) {
                        (IrType::Nullable(inner), _) | (_, IrType::Nullable(inner)) => {
                            inner.as_ref()
                        }
                        _ => unreachable!(),
                    };
                    let place = |slot: SlotId, ty: &IrType| -> KuResult<(String, String)> {
                        let place = self.place(slot);
                        Ok(match ty {
                            IrType::Nullable(_) => {
                                (format!("{place}.is_null"), format!("{place}.value"))
                            }
                            IrType::Null => ("true".into(), c_zero_initializer(inner)?),
                            _ => ("false".into(), place),
                        })
                    };
                    let (left_null, left_value) = place(*left, left_type)?;
                    let (right_null, right_value) = place(*right, right_type)?;
                    let equal = if inner == &IrType::Str {
                        format!("ku_string_equal({left_value},{right_value})")
                    } else {
                        format!("({left_value}=={right_value})")
                    };
                    let equal = format!(
                        "(({left_null} || {right_null}) ? ({left_null} && {right_null}) : {equal})"
                    );
                    out.push_str(&format!(
                        "  {}={}({equal});\n",
                        self.place(*dst),
                        if *op == TaskBinaryOp::NotEqual {
                            "!"
                        } else {
                            ""
                        }
                    ));
                    self.set_init(out, *dst, true);
                } else if self.slot_type(*left)? == &IrType::Str {
                    let negate = match op {
                        TaskBinaryOp::Equal => "",
                        TaskBinaryOp::NotEqual => "!",
                        _ => return Err(unsupported("non-equality Task string comparison")),
                    };
                    if self.slot_type(*right)? != &IrType::Str {
                        return Err(unsupported("mixed Task string comparison"));
                    }
                    out.push_str(&format!(
                        "  {} = {negate}ku_string_equal({}, {});\n",
                        self.place(*dst),
                        self.place(*left),
                        self.place(*right)
                    ));
                    self.set_init(out, *dst, true);
                } else {
                    let operator = match op {
                        TaskBinaryOp::Equal => "==",
                        TaskBinaryOp::NotEqual => "!=",
                        TaskBinaryOp::Less => "<",
                        TaskBinaryOp::LessEqual => "<=",
                        TaskBinaryOp::Greater => ">",
                        TaskBinaryOp::GreaterEqual => ">=",
                        _ => return Err(unsupported("unknown Task comparison")),
                    };
                    out.push_str(&format!(
                        "  {} = ({} {operator} {});\n",
                        self.place(*dst),
                        self.place(*left),
                        self.place(*right)
                    ));
                    self.set_init(out, *dst, true);
                }
            }
            TaskOp::Init { dst, value } => {
                out.push_str(&format!(
                    "  {} = {};\n",
                    self.place(*dst),
                    constant_expr(value, self.slot_type(*dst)?)?
                ));
                self.set_init(out, *dst, true);
            }
            TaskOp::InitCallable { dst, function } => {
                out.push_str(&format!("  {} = {}u;\n", self.place(*dst), function.0));
                self.set_init(out, *dst, true);
            }
            TaskOp::CloneCallable { dst, src } => {
                out.push_str(&format!("  {} = {};\n", self.place(*dst), self.place(*src)));
                self.set_init(out, *dst, true);
            }
            TaskOp::ArrayMake { dst, elements } => {
                let IrType::Array(element) = self.slot_type(*dst)? else {
                    return Err(unsupported("ArrayMake destination"));
                };
                let place = self.place(*dst);
                out.push_str(&format!("  {{ void* data=NULL; uint32_t allocated=ku_task_host_allocate_array((KuTaskAdapterHostV1*)clock->host,{}u,sizeof({}),&data);\n",elements.len(),c_type(element)?));
                self.emit_array_allocation_check(out, "allocated")?;
                out.push_str(&format!(
                    "  {place}=({}){{0,data,{}u}};\n",
                    c_type(self.slot_type(*dst)?)?,
                    elements.len()
                ));
                self.set_init(out, *dst, true);
                for (index, source) in elements.iter().enumerate() {
                    let source_type = self.slot_type(*source)?;
                    let boxed_pg = crate::ir::task::pg_params_array(self.slot_type(*dst)?);
                    let value = if boxed_pg {
                        // Construction is verifier-restricted to scalar leaves.
                        // Strings move into the vector; no generic clone occurs.
                        super::ku_value_wrap(
                            source_type,
                            &c_move_value(source_type, &self.place(*source))?,
                        )?
                    } else if crate::ir::task::element_needs_move(element) {
                        c_move_value(element, &self.place(*source))?
                    } else {
                        self.place(*source)
                    };
                    out.push_str(&format!(
                        "  {place}.data[{index}]={value}; {place}.len++;\n"
                    ));
                    if crate::ir::task::element_needs_move(source_type) {
                        self.set_init(out, *source, false);
                    }
                }
                out.push_str("  }\n");
            }
            TaskOp::ArrayClone { dst, src } => {
                let IrType::Array(element) = self.slot_type(*dst)? else {
                    return Err(unsupported("ArrayClone destination"));
                };
                let source = self.place(*src);
                let destination = self.place(*dst);
                out.push_str(&format!("  {{ void* data=NULL; uint32_t allocated=ku_task_host_allocate_array((KuTaskAdapterHostV1*)clock->host,{source}.len,sizeof({}),&data);\n",c_type(element)?));
                self.emit_array_allocation_check(out, "allocated")?;
                out.push_str(&format!(
                    "  {destination}=({}){{0,data,{source}.len}};\n",
                    c_type(self.slot_type(*dst)?)?
                ));
                self.set_init(out, *dst, true);
                if crate::ir::task::local_layers(self.slot_type(*dst)?) {
                    self.emit_nested_clone(out, element, &source, &destination, 0)?;
                    out.push_str("  }\n");
                    return Ok(());
                }
                out.push_str(&format!(
                    "  for (size_t index=0;index<{source}.len;index++) {{\n"
                ));
                if element.as_ref() == &IrType::Str {
                    out.push_str(&format!("    uint32_t cloned=ku_task_host_clone_string((KuTaskAdapterHostV1*)clock->host,{source}.data[index],&{destination}.data[index]);\n"));
                    self.emit_array_allocation_check(out, "cloned")?;
                } else if let IrType::Array(leaf) = element.as_ref() {
                    // Register the partially filled row before any other
                    // allocation. Reconciliation, cancellation and failure
                    // cleanup must see exactly the initialized prefix.
                    let row = format!("{destination}.data[index]");
                    let original = format!("{source}.data[index]");
                    out.push_str(&format!("    void* cells=NULL; uint32_t reserved=ku_task_host_allocate_array((KuTaskAdapterHostV1*)clock->host,{original}.len,sizeof({}),&cells);\n", c_type(leaf)?));
                    self.emit_array_allocation_check(out, "reserved")?;
                    out.push_str(&format!(
                        "    {row}=({}){{0,cells,{original}.len}}; {destination}.len++;\n",
                        c_type(element)?
                    ));
                    if leaf.as_ref() == &IrType::Str {
                        out.push_str(&format!("    for(size_t j=0;j<{original}.len;j++) {{\n      uint32_t cloned=ku_task_host_clone_string((KuTaskAdapterHostV1*)clock->host,{original}.data[j],&{row}.data[j]);\n"));
                        self.emit_array_allocation_check(out, "cloned")?;
                        out.push_str(&format!("      {row}.len++;\n    }}\n"));
                    } else {
                        out.push_str(&format!("    if({original}.len) {{ memcpy(cells,{original}.data,{original}.len*sizeof(*{original}.data)); }} {row}.len={original}.len;\n"));
                    }
                } else {
                    out.push_str(&format!(
                        "    {destination}.data[index]={source}.data[index];\n"
                    ));
                }
                if !crate::ir::task::flat_array(element) {
                    out.push_str(&format!("    {destination}.len++;\n"));
                }
                out.push_str("  }\n  }\n");
            }
            TaskOp::ArrayLen { dst, src } => {
                out.push_str(&format!(
                    "  {}=(int64_t){}.len;\n",
                    self.place(*dst),
                    self.place(*src)
                ));
                self.set_init(out, *dst, true);
            }
            TaskOp::Collection {
                dst,
                source,
                other,
                operation,
            } => {
                let destination = self.place(*dst);
                match operation {
                    TaskCollectionOperation::MapField => {
                        let source = source.ok_or_else(|| unsupported("map field receiver"))?;
                        let key = self.place(other.ok_or_else(|| unsupported("map field key"))?);
                        let IrType::Named(name) = self.slot_type(source)? else {
                            return Err(unsupported("map object layout"));
                        };
                        let layout = self
                            .layouts
                            .structs
                            .iter()
                            .find(|l| l.name == *name)
                            .ok_or_else(|| unsupported("map object layout"))?;
                        let object = self.place(source);
                        for field in &layout.fields {
                            out.push_str(&format!(
                                "  if (ku_string_equal({key},{})) {{\n",
                                c_static_utf8_string(&field.name)
                            ));
                            self.emit_record_field_clone(
                                out,
                                &field.ty,
                                &format!("{object}.{}", super::c_ident(&field.name)),
                                &destination,
                            )?;
                            out.push_str("  } else ");
                        }
                        // Reserve the full error string once, then shift the
                        // key over the last quote. Preserve the ordinary
                        // required-index diagnostic, including its key.
                        out.push_str(&format!("{{\n    KuString message={{0}};\n    uint32_t status=ku_task_host_concat_string((KuTaskAdapterHostV1*)clock->host,{},{key},&message);\n",
                            c_static_utf8_string("object has no key ''")));
                        self.emit_string_allocation_check(out, "status")?;
                        out.push_str(&format!("    if ({key}.len) memmove(message.ptr+message.len-{key}.len-1u,message.ptr+message.len-{key}.len,{key}.len);\n    message.ptr[message.len-1u]=39u;\n    if(cleanup)ku_string_drop(&message);\n"));
                        self.emit_runtime_error(
                            out,
                            &format!(
                                "ku_error_make({},{},message)",
                                c_static_utf8_string("object"),
                                c_static_utf8_string("missing_key")
                            ),
                        )?;
                        out.push_str("  }\n");
                        self.set_init(out, *dst, true);
                    }
                    TaskCollectionOperation::MapBuffer => {
                        let input = self.place(source.ok_or_else(|| unsupported("map input"))?);
                        let IrType::Array(element) = self.slot_type(*dst)? else {
                            return Err(unsupported("map result"));
                        };
                        out.push_str(&format!("  {{ size_t count={input}.len; void* data=NULL; uint32_t allocated=ku_task_host_allocate_array((KuTaskAdapterHostV1*)clock->host,count,sizeof({}),&data);\n",c_type(element)?));
                        self.emit_array_allocation_check(out, "allocated")?;
                        let initialized = if crate::ir::task::element_needs_move(element) {
                            "0"
                        } else {
                            "count"
                        };
                        out.push_str(&format!(
                            "  {destination}=({}){{{initialized},data,count}}; }}\n",
                            c_type(self.slot_type(*dst)?)?
                        ));
                        self.set_init(out, *dst, true);
                    }
                    TaskCollectionOperation::Time(method) => {
                        use crate::ir::task::TaskTime;
                        match method {
                            TaskTime::SteadyMillis
                            | TaskTime::Instant
                            | TaskTime::Now
                            | TaskTime::UnixNow => {
                                let expr = match method {
                                    TaskTime::SteadyMillis => "ku_time_steady_millis()",
                                    TaskTime::Instant => "ku_time_instant()",
                                    TaskTime::Now => "ku_time_now_millis()",
                                    _ => "(ku_time_now_millis() / INT64_C(1000))",
                                };
                                out.push_str(&format!("  {destination}={expr};\n"));
                                self.set_init(out, *dst, true);
                            }
                            TaskTime::FromUnix | TaskTime::FromMillis => {
                                let value = self
                                    .place(source.ok_or_else(|| unsupported("missing timestamp"))?);
                                if *method == TaskTime::FromUnix {
                                    out.push_str("  { int64_t millis;\n");
                                    self.emit_time_guard(
                                        out,
                                        state,
                                        &format!("ku_int_mul({value}, INT64_C(1000), &millis) != KU_INT_OK"),
                                        "time calculation overflow",
                                    )?;
                                } else {
                                    out.push_str(&format!("  {{ int64_t millis={value};\n"));
                                    self.emit_time_guard(
                                        out,
                                        state,
                                        super::time::MILLIS_OUTSIDE_RANGE,
                                        "time millis outside supported range",
                                    )?;
                                }
                                out.push_str(&format!(
                                    "  {destination}=(KuTime){{KU_TIME_TAG, millis}}; }}\n"
                                ));
                                self.set_init(out, *dst, true);
                            }
                            TaskTime::Unix | TaskTime::Millis | TaskTime::Elapsed => {
                                let value = self.place(
                                    source.ok_or_else(|| unsupported("missing Time value"))?,
                                );
                                let read = format!("ku_time_value_millis({value})");
                                if *method == TaskTime::Elapsed {
                                    self.emit_time_guard(
                                        out,
                                        state,
                                        &format!("ku_int_sub(ku_time_now_millis(), {read}, &{destination}) != KU_INT_OK"),
                                        "time calculation overflow",
                                    )?;
                                } else {
                                    // C11 signed division truncates toward zero even before 1970.
                                    let unit = if *method == TaskTime::Unix {
                                        " / INT64_C(1000)"
                                    } else {
                                        ""
                                    };
                                    out.push_str(&format!("  {destination}={read}{unit};\n"));
                                }
                                self.set_init(out, *dst, true);
                            }
                            TaskTime::Compare => {
                                let a = self
                                    .place(source.ok_or_else(|| unsupported("missing left Time"))?);
                                let b = self
                                    .place(other.ok_or_else(|| unsupported("missing right Time"))?);
                                out.push_str(&format!("  {{ int64_t left=ku_time_value_millis({a}), right=ku_time_value_millis({b});\n  {destination}=(left>right)-(left<right); }}\n"));
                                self.set_init(out, *dst, true);
                            }
                            TaskTime::IsLeap => {
                                let year =
                                    self.place(source.ok_or_else(|| unsupported("missing year"))?);
                                out.push_str(&format!(
                                    "  {destination}=__ku_time_is_leap({year});\n"
                                ));
                                self.set_init(out, *dst, true);
                            }
                            TaskTime::DaysInMonth => {
                                let year =
                                    self.place(source.ok_or_else(|| unsupported("missing year"))?);
                                let month =
                                    self.place(other.ok_or_else(|| unsupported("missing month"))?);
                                // Invalid dates can allocate an owned diagnostic.
                                // Reserve first, then reconcile the live Result
                                // even on cancellation or a rejected allocation.
                                self.emit_text_result(
                                    out,
                                    *dst,
                                    &format!("__ku_time_days_in_month({year}, {month})"),
                                )?;
                            }
                        }
                    }
                    TaskCollectionOperation::Math(id) => {
                        let &(method, _) = crate::stdlib::math::OPERATIONS
                            .get(*id as usize)
                            .ok_or_else(|| unsupported("unknown Task math operation"))?;
                        let args = source
                            .iter()
                            .chain(other.iter())
                            .map(|v| self.place(*v))
                            .collect::<Vec<_>>();
                        let expr = super::math_expression(method, &args)?;
                        out.push_str(&format!("  {destination}={expr};\n"));
                        self.set_init(out, *dst, true);
                    }
                    TaskCollectionOperation::Text(method) => {
                        let input = self.place(source.ok_or_else(|| unsupported("text receiver"))?);
                        let arg = other
                            .map(|id| self.place(id))
                            .unwrap_or_else(|| "(KuString){0}".to_owned());
                        let expr=match method {
                            TaskText::Slice|TaskText::Replace=>return Err(unsupported("missing text span operands")),
                            TaskText::Trim => format!("ku_string_unicode_trim({input})"),
                            TaskText::Lower => format!("ku_string_unicode_lower({input})"),
                            TaskText::Upper => format!("ku_string_unicode_upper({input})"),
                            TaskText::ParseInt => format!("ku_string_parse_int({input})"),
                            TaskText::ParseFloat => format!("ku_string_parse_float({input})"),
                            TaskText::StartsWith => format!("ku_string_starts_with({input},{arg})"),
                            TaskText::EndsWith => format!("ku_string_ends_with({input},{arg})"),
                            TaskText::IndexOf => format!("ku_task_text_index(cleanup?NULL:__ku_text_host,{input},{arg})"),
                            TaskText::Join => format!("ku_task_text_join(cleanup?NULL:__ku_text_host,{input},{arg})"),
                            TaskText::Split | TaskText::Lines | TaskText::Chars => format!("ku_task_text_parts(cleanup?NULL:__ku_text_host,{input},{arg},{},{})",*method==TaskText::Lines,*method==TaskText::Chars),
                        };
                        self.emit_text_result(out, *dst, &expr)?;
                    }
                    TaskCollectionOperation::Concat | TaskCollectionOperation::Push => {
                        let left_slot = source.ok_or_else(|| unsupported("concat source"))?;
                        let right_slot = other.ok_or_else(|| unsupported("concat other"))?;
                        let left = self.place(left_slot);
                        let right = self.place(right_slot);
                        let IrType::Array(element) = self.slot_type(*dst)? else {
                            return Err(unsupported("concat type"));
                        };
                        // Push shares concat's checked allocation and initialized-prefix
                        // cleanup. Read the tail value directly, never as a temporary array.
                        let (tail_len, tail) = if *operation == TaskCollectionOperation::Push {
                            ("1u".to_owned(), right)
                        } else {
                            (
                                format!("{right}.len"),
                                format!("{right}.data[index-{left}.len]"),
                            )
                        };
                        out.push_str(&format!("  if ({left}.len>SIZE_MAX-{tail_len} || {left}.len+{tail_len}>10000u) {{\n"));
                        self.emit_runtime_error(
                            out,
                            &format!(
                                "ku_error_make({},{},{})",
                                c_static_utf8_string("task"),
                                c_static_utf8_string("memory_limit"),
                                c_static_utf8_string("native Task array size limit exceeded")
                            ),
                        )?;
                        out.push_str(&format!("  }}\n  {{ size_t count={left}.len+{tail_len}; void* data=NULL; uint32_t allocated=ku_task_host_allocate_array((KuTaskAdapterHostV1*)clock->host,count,sizeof({}),&data);\n",c_type(element)?));
                        self.emit_array_allocation_check(out, "allocated")?;
                        out.push_str(&format!(
                            "  {destination}=({}){{0,data,count}};\n",
                            c_type(self.slot_type(*dst)?)?
                        ));
                        self.set_init(out, *dst, true);
                        out.push_str("  for (size_t index=0;index<count;index++) {\n");
                        let value = format!("(index<{left}.len ? {left}.data[index] : {tail})");
                        if element.as_ref() == &IrType::Str {
                            out.push_str(&format!("    uint32_t cloned=ku_task_host_clone_string((KuTaskAdapterHostV1*)clock->host,{value},&{destination}.data[index]);\n"));
                            self.emit_array_allocation_check(out, "cloned")?;
                        } else {
                            out.push_str(&format!("    {destination}.data[index]={value};\n"));
                        }
                        out.push_str(&format!("    {destination}.len++;\n  }}\n  }}\n"));
                    }
                    TaskCollectionOperation::First | TaskCollectionOperation::Last => {
                        let source = self.place(source.ok_or_else(|| unsupported("edge source"))?);
                        out.push_str(&format!(
                            "  {destination}={};\n",
                            c_zero_initializer(self.slot_type(*dst)?)?
                        ));
                        self.set_init(out, *dst, true);
                        if let IrType::Nullable(inner) = self.slot_type(*dst)? {
                            let index = if *operation == TaskCollectionOperation::First {
                                "0".into()
                            } else {
                                format!("{source}.len-1u")
                            };
                            out.push_str(&format!("  if ({source}.len) {{\n"));
                            if inner.as_ref() == &IrType::Str {
                                out.push_str(&format!("  uint32_t cloned=ku_task_host_clone_string((KuTaskAdapterHostV1*)clock->host,{source}.data[{index}],&{destination}.value);\n"));
                                self.emit_string_allocation_check(out, "cloned")?;
                            } else {
                                out.push_str(&format!(
                                    "  {destination}.value={source}.data[{index}];\n"
                                ));
                            }
                            out.push_str(&format!("  {destination}.is_null=false;\n  }}\n"));
                        }
                    }
                    TaskCollectionOperation::NullableNull => {
                        out.push_str(&format!(
                            "  {destination}={};\n",
                            c_zero_initializer(self.slot_type(*dst)?)?
                        ));
                        self.set_init(out, *dst, true);
                    }
                    TaskCollectionOperation::NullableSome => {
                        let source = source.ok_or_else(|| unsupported("nullable Some source"))?;
                        let ty = self.slot_type(source)?;
                        out.push_str(&format!(
                            "  {destination}=({}){{false,{}}};\n",
                            c_type(self.slot_type(*dst)?)?,
                            c_move_value(ty, &self.place(source))?
                        ));
                        if super::is_c_owned_type(ty) {
                            self.set_init(out, source, false);
                        }
                        self.set_init(out, *dst, true);
                    }
                    TaskCollectionOperation::NullableClone => {
                        let source =
                            self.place(source.ok_or_else(|| unsupported("nullable clone source"))?);
                        let IrType::Nullable(inner) = self.slot_type(*dst)? else {
                            return Err(unsupported("nullable clone type"));
                        };
                        out.push_str(&format!(
                            "  {destination}={};\n",
                            c_zero_initializer(self.slot_type(*dst)?)?
                        ));
                        self.set_init(out, *dst, true);
                        out.push_str(&format!("  if (!{source}.is_null) {{\n"));
                        if inner.as_ref() == &IrType::Str {
                            out.push_str(&format!("  uint32_t cloned=ku_task_host_clone_string((KuTaskAdapterHostV1*)clock->host,{source}.value,&{destination}.value);\n"));
                            self.emit_string_allocation_check(out, "cloned")?;
                        } else {
                            out.push_str(&format!("  {destination}.value={source}.value;\n"));
                        }
                        out.push_str(&format!("  {destination}.is_null=false;\n  }}\n"));
                    }
                    TaskCollectionOperation::NullableView
                    | TaskCollectionOperation::NullableTake => {
                        let source_slot =
                            source.ok_or_else(|| unsupported("nullable projection source"))?;
                        let source = self.place(source_slot);
                        out.push_str(&format!("  if ({source}.is_null) {{\n"));
                        self.emit_runtime_error(
                            out,
                            &format!(
                                "ku_error_make({},{},{})",
                                c_static_utf8_string("array"),
                                c_static_utf8_string("null_value"),
                                c_static_utf8_string("cannot read an empty array result")
                            ),
                        )?;
                        out.push_str("  }\n");
                        out.push_str(&format!("  {destination}={source}.value;\n"));
                        if *operation == TaskCollectionOperation::NullableTake {
                            out.push_str(&format!(
                                "  {source}={};\n",
                                c_zero_initializer(self.slot_type(source_slot)?)?
                            ));
                        }
                        self.set_init(out, *dst, true);
                    }
                    TaskCollectionOperation::NullableIsNull => {
                        let source_slot =
                            source.ok_or_else(|| unsupported("nullable predicate source"))?;
                        let source = self.place(source_slot);
                        let predicate =
                            if crate::ir::task::json_value_type(self.slot_type(source_slot)?) {
                                format!("({source}.tag==KU_NULL)")
                            } else {
                                format!("{source}.is_null")
                            };
                        out.push_str(&format!("  {destination}={predicate};\n"));
                        self.set_init(out, *dst, true);
                    }
                    TaskCollectionOperation::NullableViewEnd => {
                        // A projection owns no payload. End only its temporary
                        // witness; the nullable source retains the allocation.
                        self.set_init(out, *dst, false);
                    }
                }
            }
            TaskOp::StringLen { dst, src, bytes } => {
                let source = self.place(*src);
                let length = if *bytes {
                    format!("{source}.len")
                } else {
                    format!("ku_string_char_len({source})")
                };
                out.push_str(&format!("  {}=(int64_t)({length});\n", self.place(*dst)));
                self.set_init(out, *dst, true);
            }
            TaskOp::TextSpan {
                dst,
                source,
                left,
                right,
                kind,
            } => {
                let input = self.place(*source);
                let a = self.place(*left);
                let b = self.place(*right);
                let result = self.place(*dst);
                match kind {
                    TaskSpan::TrimStep | TaskSpan::TrimCopy => {
                        out.push_str(&format!("  if (!ku_task_text_edges({input},{a},{b})) {{frame->header.running=0;return KU_TASK_FRAME_INVALID_STATE;}}\n"));
                        if *kind == TaskSpan::TrimStep {
                            out.push_str(&format!(
                                "  {result}=ku_task_text_trim_step({input},&{a},&{b});\n"
                            ));
                        } else {
                            out.push_str(&format!("  {{ size_t n={input}.len-(size_t){a}-(size_t){b}; KuString piece=ku_string_static(n?{input}.ptr+{a}:NULL,n); uint32_t status=ku_task_host_concat_string((KuTaskAdapterHostV1*)clock->host,piece,(KuString){{0}},&{result});\n"));
                            self.emit_string_allocation_check(out, "status")?;
                            out.push_str("  }\n");
                        }
                        self.set_init(out, *dst, true);
                    }
                    TaskSpan::Slice | TaskSpan::Replace => {
                        let symbol = if *kind == TaskSpan::Slice {
                            "slice"
                        } else {
                            "replace"
                        };
                        self.emit_text_result(out,*dst,&format!("ku_task_text_{symbol}(cleanup?NULL:__ku_text_host,{input},{a},{b})"))?;
                    }
                }
            }
            TaskOp::StringContainsStep {
                dst,
                haystack,
                needle,
                offset,
                matched,
            } => {
                let status = self.place(*dst);
                out.push_str(&format!("  {status}=ku_task_string_contains_step({},{},&{},&{});\n  if ({status}==-2) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n",self.place(*haystack),self.place(*needle),self.place(*offset),self.place(*matched)));
                self.set_init(out, *dst, true);
            }
            TaskOp::StringClone { dst, src } => {
                out.push_str(&format!("  {{ uint32_t allocated=ku_task_host_clone_string((KuTaskAdapterHostV1*)clock->host,{},&{});\n",self.place(*src),self.place(*dst)));
                self.emit_string_allocation_check(out, "allocated")?;
                out.push_str("  }\n");
                self.set_init(out, *dst, true);
            }
            TaskOp::PrimitiveString { dst, src } => {
                let source = self.place(*src);
                let destination = self.place(*dst);
                match self.slot_type(*src)? {
                    IrType::Int => {
                        // int64 decimal needs at most 20 bytes plus NUL. The
                        // existing concat host copies this bounded read view
                        // before returning; the frame never stores its address.
                        out.push_str(&format!("  {{ char formatted[21];\n  int length=snprintf(formatted,sizeof(formatted),\"%lld\",(long long){source});\n  if(length<0 || (size_t)length>=sizeof(formatted)) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n  uint32_t allocated=ku_task_host_concat_string((KuTaskAdapterHostV1*)clock->host,(KuString){{(uint8_t*)formatted,(size_t)length,0,KU_STRING_STATIC}},(KuString){{0}},&{destination});\n"));
                        self.emit_string_allocation_check(out, "allocated")?;
                        out.push_str("  }\n");
                    }
                    IrType::Bool => out.push_str(&format!(
                        "  {destination}={source} ? {} : {};\n",
                        c_static_utf8_string("true"),
                        c_static_utf8_string("false")
                    )),
                    IrType::Null => out.push_str(&format!(
                        "  {destination}={};\n",
                        c_static_utf8_string("null")
                    )),
                    IrType::Str => {
                        out.push_str(&format!("  {{ uint32_t allocated=ku_task_host_clone_string((KuTaskAdapterHostV1*)clock->host,{source},&{destination});\n"));
                        self.emit_string_allocation_check(out, "allocated")?;
                        out.push_str("  }\n");
                    }
                    _ => {
                        return Err(unsupported(
                            "str() requires a supported primitive Task value",
                        ))
                    }
                }
                self.set_init(out, *dst, true);
            }
            TaskOp::StringConcat { dst, left, right } => {
                let operand = |slot| {
                    if self.map_concat.is_some_and(|proof| {
                        state == 0 && proof.concat == operation_id && proof.temporary == slot
                    }) {
                        "__ku_map_concat_view".to_string()
                    } else {
                        self.place(slot)
                    }
                };
                out.push_str(&format!("  {{ uint32_t allocated=ku_task_host_concat_string((KuTaskAdapterHostV1*)clock->host,{},{},&{});\n",operand(*left),operand(*right),self.place(*dst)));
                self.emit_string_allocation_check(out, "allocated")?;
                out.push_str("  }\n");
                self.set_init(out, *dst, true);
            }
            TaskOp::ArrayStore {
                array,
                index,
                value,
            } => {
                let a = self.place(*array);
                let i = self.place(*index);
                let v = self.place(*value);
                let ty = self.slot_type(*value)?;
                if crate::ir::task::element_needs_move(ty) {
                    let moved = c_move_value(ty, &v)?;
                    out.push_str(&format!("  if({i}<0 || (uint64_t){i}!={a}.len || {a}.len>={a}.capacity) {{frame->header.running=0;return KU_TASK_FRAME_INVALID_STATE;}}\n  {a}.data[{a}.len++]={moved};\n"));
                    self.set_init(out, *value, false);
                } else {
                    out.push_str(&format!("  if({i}<0 || (uint64_t){i}>={a}.len) {{frame->header.running=0;return KU_TASK_FRAME_INVALID_STATE;}}\n  {a}.data[{i}]={v};\n"));
                }
            }
            TaskOp::ArrayTake { dst, array, index } => {
                let source = self.place(*array);
                let index = self.place(*index);
                out.push_str(&format!(
                    "  if ({index}<0 || (uint64_t){index}>={source}.len) {{\n"
                ));
                self.emit_runtime_error(
                    out,
                    &format!(
                        "ku_error_make({},{},{})",
                        c_static_utf8_string("array"),
                        c_static_utf8_string("index_out_of_bounds"),
                        c_static_utf8_string("array loop index is out of bounds")
                    ),
                )?;
                out.push_str("  }\n");
                let element = self.slot_type(*dst)?;
                let value = if crate::ir::task::element_needs_move(element) {
                    c_move_value(element, &format!("{source}.data[{index}]"))?
                } else {
                    format!("{source}.data[{index}]")
                };
                out.push_str(&format!("  {}={value};\n", self.place(*dst)));
                self.set_init(out, *dst, true);
            }
            TaskOp::ArrayRead { dst, array, index } => {
                let a = self.place(*array);
                let i = self.place(*index);
                let result = self.place(*dst);
                out.push_str(&format!("  if ({i}<0 || (uint64_t){i}>={a}.len) {{\n"));
                self.emit_runtime_error(
                    out,
                    &format!(
                        "ku_error_make({},{},{})",
                        c_static_utf8_string("array"),
                        c_static_utf8_string("index_out_of_bounds"),
                        c_static_utf8_string("array index out of bounds")
                    ),
                )?;
                out.push_str("  }\n");
                if self.slot_type(*dst)? == &IrType::Str && self.owns_slot(*dst) {
                    out.push_str(&format!("  {{ uint32_t copied=ku_task_host_clone_string((KuTaskAdapterHostV1*)clock->host,{a}.data[{i}],&{result});\n"));
                    self.emit_string_allocation_check(out, "copied")?;
                    out.push_str("  }\n");
                } else if let IrType::Result(payload) = self.slot_type(*dst)? {
                    // Publish a valid zero prefix before a possible field
                    // allocation. A later rejection drops the active arm only.
                    let src = format!("{a}.data[{i}]");
                    out.push_str(&format!(
                        "  {result}={};\n  {result}.ok={src}.ok;\n",
                        c_zero_initializer(self.slot_type(*dst)?)?
                    ));
                    self.set_init(out, *dst, true);
                    out.push_str(&format!("  if ({src}.ok) {{\n"));
                    self.emit_record_field_clone(
                        out,
                        payload,
                        &format!("{src}.value"),
                        &format!("{result}.value"),
                    )?;
                    out.push_str("  } else {\n");
                    for key in ["domain", "code", "message"] {
                        self.emit_record_field_clone(
                            out,
                            &IrType::Str,
                            &format!("{src}.error.{key}"),
                            &format!("{result}.error.{key}"),
                        )?;
                    }
                    out.push_str("  }\n");
                    return out.check();
                } else if matches!(self.slot_type(*dst)?,IrType::Nullable(inner) if **inner==IrType::Str)
                {
                    // Apply exactly the same ownership and allocation gate as
                    // reading an optional string field. Null has no active payload.
                    out.push_str(&format!(
                        "  {result}={};\n",
                        c_zero_initializer(self.slot_type(*dst)?)?
                    ));
                    self.emit_record_field_clone(
                        out,
                        self.slot_type(*dst)?,
                        &format!("{a}.data[{i}]"),
                        &result,
                    )?;
                } else {
                    out.push_str(&format!("  {result}={a}.data[{i}];\n"));
                }
                self.set_init(out, *dst, true);
            }
            TaskOp::ArrayTryGet { dst, array, index } => {
                let IrType::Array(element) = self.slot_type(*array)? else {
                    return Err(unsupported("ArrayTryGet source"));
                };
                if !matches!(
                    element.as_ref(),
                    IrType::Int | IrType::Bool | IrType::Str | IrType::Float
                ) || self.slot_type(*index)? != &IrType::Int
                    || self.slot_type(*dst)? != &IrType::Result(element.clone())
                {
                    return Err(unsupported("ArrayTryGet value types"));
                }
                let source = self.place(*array);
                let index = self.place(*index);
                let destination = self.place(*dst);
                let result_type = c_type(self.slot_type(*dst)?)?;
                out.push_str(&format!(
                    "  if ({index}<0 || (uint64_t){index}>={source}.len) {{\n  {destination}=({result_type}){{false,{},ku_error_make({},{},{})}};\n  }} else {{\n",
                    c_zero_initializer(element)?,
                    c_static_utf8_string("array"),
                    c_static_utf8_string("index_out_of_bounds"),
                    c_static_utf8_string("array index out of bounds")
                ));
                let value = if element.as_ref() == &IrType::Str {
                    out.push_str(&format!("  KuString copied={{0}}; uint32_t allocated=ku_task_host_clone_string((KuTaskAdapterHostV1*)clock->host,{source}.data[(size_t){index}],&copied);\n"));
                    self.emit_string_allocation_check(out, "allocated")?;
                    "copied".to_string()
                } else {
                    format!("{source}.data[(size_t){index}]")
                };
                out.push_str(&format!(
                    "  {destination}=({result_type}){{true,{value},(KuError){{0}}}};\n  }}\n"
                ));
                self.set_init(out, *dst, true);
            }
            TaskOp::Bytes {
                operation,
                dst,
                src,
                index,
            } => {
                let source = self.place(*src);
                let destination = self.place(*dst);
                match operation {
                    TaskBytesOperation::Len => {
                        out.push_str(&format!("  {destination}=ku_bytes_len({source});\n"))
                    }
                    TaskBytesOperation::Get => out.push_str(&format!(
                        "  {destination}=ku_bytes_get({source},{});\n",
                        self.place(index.ok_or_else(|| unsupported("bytes.get index absent"))?)
                    )),
                    TaskBytesOperation::FromStr | TaskBytesOperation::Clone => {
                        if *operation == TaskBytesOperation::FromStr {
                            out.push_str(&format!("  if ({source}.len>(size_t)KU_BYTES_MAX_LENGTH) {destination}=(KuResult_bytes){{false,{{0}},ku_bytes_error(\"too_large\",\"bytes input exceeds 64 MiB\")}}; else\n"));
                        }
                        out.push_str("  { KuBytes copied={0};\n");
                        out.push_str(&format!("  uint32_t allocated=ku_task_host_copy_bytes((KuTaskAdapterHostV1*)clock->host,{source}.ptr,{source}.len,&copied);\n"));
                        self.emit_string_allocation_check(out, "allocated")?;
                        if *operation == TaskBytesOperation::Clone {
                            out.push_str(&format!("  {destination}=copied;\n"));
                        } else {
                            out.push_str(&format!(
                                "  {destination}=(KuResult_bytes){{true,copied,{{0}}}};\n"
                            ));
                        }
                        out.push_str("  }\n");
                    }
                    TaskBytesOperation::FromArray => {
                        out.push_str(&format!("  if ({source}.len>(size_t)KU_BYTES_MAX_LENGTH) {destination}=(KuResult_bytes){{false,{{0}},ku_bytes_error(\"too_large\",\"byte array exceeds 64 MiB\")}}; else {{ bool valid=true;\n  for (size_t i=0;valid && i<{source}.len;i++) valid={source}.data[i]>=0 && {source}.data[i]<=255;\n  if (!valid) {destination}=(KuResult_bytes){{false,{{0}},ku_bytes_error(\"invalid_byte\",\"byte values must be between 0 and 255\")}};\n  else {{ KuBytes copied={{0}}; uint32_t allocated=ku_task_host_copy_bytes((KuTaskAdapterHostV1*)clock->host,NULL,{source}.len,&copied);\n"));
                        self.emit_string_allocation_check(out, "allocated")?;
                        out.push_str(&format!("  for (size_t i=0;i<{source}.len;i++) copied.ptr[i]=(uint8_t){source}.data[i];\n  {destination}=(KuResult_bytes){{true,copied,{{0}}}}; }} }}\n"));
                    }
                    TaskBytesOperation::ToStr => {
                        out.push_str(&format!("  if (!ku_bytes_utf8_valid({source}.ptr,{source}.len)) {destination}=(KuResult_str){{false,{{0}},ku_bytes_error(\"invalid_utf8\",\"bytes value is not valid UTF-8\")}};\n  else {{ KuBytes copied={{0}}; uint32_t allocated=ku_task_host_copy_bytes((KuTaskAdapterHostV1*)clock->host,{source}.ptr,{source}.len,&copied);\n"));
                        self.emit_string_allocation_check(out, "allocated")?;
                        out.push_str(&format!("  {destination}=(KuResult_str){{true,{{copied.ptr,copied.len,copied.capacity,copied.storage}},{{0}}}}; }}\n"));
                    }
                }
                self.set_init(out, *dst, true);
            }
            TaskOp::Copy { dst, src } => {
                out.push_str(&format!("  {} = {};\n", self.place(*dst), self.place(*src)));
                self.set_init(out, *dst, true);
            }
            TaskOp::Move { dst, src } => {
                if matches!(self.function.slots[src.0].ty, TaskSlotType::Callable { .. }) {
                    out.push_str(&format!(
                        "  {} = {}; {} = 0;\n",
                        self.place(*dst),
                        self.place(*src),
                        self.place(*src)
                    ));
                    self.set_init(out, *src, false);
                    self.set_init(out, *dst, true);
                    return Ok(());
                }
                if self.task_slot(*src) {
                    out.push_str(&format!("  if (ku_task_value_move(&{}, &{}) != KU_TASK_DRIVER_OK) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n",self.place(*dst),self.place(*src)));
                    self.set_init(out, *src, false);
                    self.set_init(out, *dst, true);
                    return Ok(());
                }
                out.push_str(&format!(
                    "  {} = {};\n",
                    self.place(*dst),
                    c_move_value(self.slot_type(*src)?, &self.place(*src))?
                ));
                self.set_init(out, *src, false);
                self.set_init(out, *dst, true);
            }
            TaskOp::Read { slot } => {
                out.push_str(&format!("  (void)({});\n", self.place(*slot)));
            }
            TaskOp::CheckForLimit { slot } => {
                out.push_str(&format!("  if ({} < 0) {{\n", self.place(*slot)));
                self.emit_runtime_error(out,
                    "ku_error_make((KuString){0},(KuString){0},ku_string_static((const uint8_t*)\"for int iterator expects a non-negative int\",43))")?;
                out.push_str("  }\n");
            }
            TaskOp::WrapOk { dst, src } => {
                let payload = if self.owns_slot(*src) {
                    c_move_value(self.slot_type(*src)?, &self.place(*src))?
                } else {
                    self.place(*src)
                };
                out.push_str(&format!(
                    "  {} = ({}){{ true, {}, (KuError){{0}} }};\n",
                    self.place(*dst),
                    c_type(self.slot_type(*dst)?)?,
                    payload,
                ));
                if self.owns_slot(*src) {
                    self.set_init(out, *src, false);
                }
                self.set_init(out, *dst, true);
            }
            TaskOp::MakeError { dst, message } => {
                out.push_str(&format!("  {}=ku_error_make(ku_string_static((const uint8_t*)\"ku\",2),ku_string_static((const uint8_t*)\"fail\",4),ku_string_move(&{}));\n", self.place(*dst), self.place(*message)));
                self.set_init(out, *message, false);
                self.set_init(out, *dst, true);
            }
            TaskOp::WrapError { dst, src } => {
                let IrType::Result(inner) = self.slot_type(*dst)? else {
                    return Err(unsupported("WrapError requires Result destination"));
                };
                out.push_str(&format!(
                    "  {}=({}){{false,{},ku_error_move(&{})}};\n",
                    self.place(*dst),
                    c_type(self.slot_type(*dst)?)?,
                    c_zero_initializer(inner)?,
                    self.place(*src)
                ));
                self.set_init(out, *src, false);
                self.set_init(out, *dst, true);
            }
            TaskOp::RecordMake { dst, elements } => {
                let ty = self.slot_type(*dst)?;
                let layout = if crate::ir::task::error_type(ty) {
                    None
                } else {
                    let IrType::Named(name) = ty else {
                        return Err(unsupported("Task RecordMake requires a record layout"));
                    };
                    Some(
                        self.layouts
                            .structs
                            .iter()
                            .find(|layout| layout.name == *name)
                            .ok_or_else(|| unsupported("missing Task record layout"))?,
                    )
                };
                let destination = self.place(*dst);
                for (index, source) in elements.iter().enumerate() {
                    let (member, ty) = match layout {
                        Some(layout) => {
                            let field = &layout.fields[index];
                            (super::c_ident(&field.name), &field.ty)
                        }
                        None => (crate::ir::ERROR_FIELDS[index].to_owned(), &IrType::Str),
                    };
                    let value = c_move_value(ty, &self.place(*source))?;
                    out.push_str(&format!("  {destination}.{member}={value};\n"));
                    if self.owns_slot(*source) {
                        self.set_init(out, *source, false);
                    }
                }
                self.set_init(out, *dst, true);
            }
            TaskOp::RecordField {
                dst,
                src,
                path,
                take,
            } => {
                let mut ty = self.slot_type(*src)?;
                let mut field = self.place(*src);
                let mut guards = Vec::new();
                for (member, _) in path {
                    if let IrType::Nullable(inner) = ty {
                        guards.push(format!("!{field}.is_null"));
                        field.push_str(".value");
                        ty = inner;
                    }
                    let IrType::Named(name) = ty else {
                        return Err(unsupported("Task projection through a non-record field"));
                    };
                    let layout = self
                        .layouts
                        .structs
                        .iter()
                        .find(|layout| layout.name == *name)
                        .ok_or_else(|| unsupported("missing Task field layout"))?;
                    ty = &layout
                        .fields
                        .iter()
                        .find(|field| field.name == *member)
                        .ok_or_else(|| unsupported("unknown generated Task record field"))?
                        .ty;
                    field.push('.');
                    field.push_str(&super::c_ident(member));
                }
                let destination = self.place(*dst);
                let output_ty = self.slot_type(*dst)?;
                let lifted = ty != output_ty;
                if !guards.is_empty() {
                    out.push_str(&format!(
                        "  {destination}={};\n  if ({}) {{\n",
                        c_zero_initializer(output_ty)?,
                        guards.join(" && ")
                    ));
                }
                let present = if lifted && ty != &IrType::Null {
                    format!("{destination}.value")
                } else {
                    destination.clone()
                };
                if *take {
                    out.push_str(&format!("  {present}={};\n", c_move_value(ty, &field)?));
                } else if super::is_c_owned_type(ty) {
                    if guards.is_empty() {
                        out.push_str(&format!(
                            "  {destination}={};\n",
                            c_zero_initializer(output_ty)?
                        ));
                    }
                    // A fallible field clone can leave earlier owned fields
                    // initialized. Publish the zeroed destination to cleanup
                    // before cloning any leaf.
                    if lifted {
                        out.push_str(&format!("  {destination}.is_null=false;\n"));
                    }
                    self.set_init(out, *dst, true);
                    self.emit_record_field_clone(out, ty, &field, &present)?;
                } else {
                    out.push_str(&format!("  {present}={field};\n"));
                }
                if lifted && ty != &IrType::Null {
                    out.push_str(&format!("  {destination}.is_null=false;\n"));
                }
                if !guards.is_empty() {
                    out.push_str("  }\n");
                }
                self.set_init(out, *dst, true);
            }
            TaskOp::ErrorField { dst, src, field } => {
                if field == "status" {
                    out.push_str(&format!(
                        "  {}={}.status;\n",
                        self.place(*dst),
                        self.place(*src)
                    ));
                    self.set_init(out, *dst, true);
                    return Ok(());
                }
                if !matches!(
                    field.as_str(),
                    "domain" | "code" | "message" | "method" | "path" | "body"
                ) {
                    return Err(unsupported("unknown Task Error field"));
                }
                out.push_str(&format!("  {{ uint32_t cloned=ku_task_host_clone_string((KuTaskAdapterHostV1*)clock->host,{}.{field},&{});\n  if (cloned==KU_TASK_DRIVER_LIMIT || cloned==KU_TASK_HOST_ALLOCATION_FAILED) {{\n", self.place(*src), self.place(*dst)));
                self.emit_runtime_error(out, &format!("ku_error_make({},cloned==KU_TASK_DRIVER_LIMIT ? {} : {},cloned==KU_TASK_DRIVER_LIMIT ? {} : {})",
                    c_static_utf8_string("task"), c_static_utf8_string("memory_limit"), c_static_utf8_string("out_of_memory"), c_static_utf8_string("native Task allocation budget exceeded"), c_static_utf8_string("native Task allocation failed")))?;
                out.push_str("  }\n  if (cloned!=KU_TASK_DRIVER_OK) { frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }\n  }\n");
                self.set_init(out, *dst, true);
            }
            TaskOp::HttpMapGet {
                dst,
                request,
                key,
                map,
            } => {
                if self
                    .map_concat
                    .is_some_and(|proof| state == 0 && proof.lookup == operation_id)
                {
                    // Keep lookup and INVALID_ARGUMENT validation at their
                    // original point. Only the intermediate owned allocation,
                    // its charge and copy disappear; concat still reconciles
                    // the live request owner and allocates its own output.
                    out.push_str(&format!("  {{ KuValue* field_value=ku_object_get({}.{map},{});\n  __ku_map_concat_view=field_value && field_value->tag==KU_STR ? field_value->as.s : (KuString){{0}};\n",self.place(*request),self.place(*key)));
                    out.push_str("  KuTaskAdapterHostV1* view_host=(KuTaskAdapterHostV1*)clock->host;\n  if (!view_host || view_host->allocation_host_bytes!=sizeof(*view_host)\n      || view_host->allocation_host_abi!=KU_TASK_ALLOCATION_HOST_ABI_VERSION\n      || !view_host->allocation_context || !view_host->reconcile_charge\n      || !view_host->ticket || !view_host->control) { frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }\n  KuString view=__ku_map_concat_view;\n  if (view.storage==KU_STRING_STATIC) {\n    if (view.capacity || (view.len && !view.ptr)) { frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }\n  } else if (view.storage!=KU_STRING_OWNED || view.len>view.capacity\n      || (!view.ptr && (view.len || view.capacity))) { frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }\n  }\n");
                    return Ok(());
                }
                if crate::ir::task::http_response_type(self.slot_type(*request)?) {
                    out.push_str(&format!("  {{ KuString projected={{0}}; uint32_t cloned=ku_task_host_http_header_get((KuTaskAdapterHostV1*)clock->host,&{}, {},&projected);\n",self.place(*request),self.place(*key)));
                    out.push_str("  if(cloned==KU_TASK_HTTP_MISSING_HEADER) {\n");
                    self.emit_runtime_error(
                        out,
                        &format!(
                            "ku_error_make({},{},{})",
                            c_static_utf8_string("object"),
                            c_static_utf8_string("missing_key"),
                            c_static_utf8_string("object has no requested header key")
                        ),
                    )?;
                    out.push_str("  }\n");
                    self.emit_string_allocation_check(out, "cloned")?;
                    out.push_str(&format!("  {}=projected; }}\n", self.place(*dst)));
                    self.set_init(out, *dst, true);
                    return Ok(());
                }
                out.push_str(&format!("  {{ KuValue* field_value=ku_object_get({}.{map},{});\n  KuString field_string=field_value && field_value->tag==KU_STR ? field_value->as.s : (KuString){{0}};\n  uint32_t cloned=ku_task_host_clone_string((KuTaskAdapterHostV1*)clock->host,field_string,&{});\n  if(cloned==KU_TASK_DRIVER_LIMIT || cloned==KU_TASK_HOST_ALLOCATION_FAILED) {{\n",self.place(*request),self.place(*key),self.place(*dst)));
                self.emit_runtime_error(out,"ku_error_make(ku_string_static((const uint8_t*)\"task\",4),ku_string_static((const uint8_t*)\"memory_limit\",12),ku_string_static((const uint8_t*)\"request map projection allocation rejected\",42))")?;
                out.push_str("  }\n  if(cloned!=KU_TASK_DRIVER_OK) {frame->header.running=0;return KU_TASK_FRAME_INVALID_STATE;}\n  }\n");
                self.set_init(out, *dst, true);
            }
            TaskOp::HttpHeaderSet {
                response,
                key,
                value,
            } => {
                out.push_str(&format!("  {{ uint32_t stored=ku_task_host_http_header_set((KuTaskAdapterHostV1*)clock->host,&{},{},{});\n",self.place(*response),self.place(*key),self.place(*value)));
                self.emit_string_allocation_check(out, "stored")?;
                out.push_str("  }\n");
            }
            TaskOp::HttpResponse {
                dst,
                body,
                status,
                kind,
            } => {
                let status = status.map(|slot| self.place(slot)).unwrap_or_else(|| {
                    if *kind == 3 {
                        "302"
                    } else if *kind == 2 {
                        "204"
                    } else {
                        "200"
                    }
                    .into()
                });
                let content = if *kind == 1 {
                    "text/html; charset=utf-8"
                } else if *kind == 2 || *kind == 3 {
                    ""
                } else {
                    "text/plain; charset=utf-8"
                };
                let value = if let Some(body) = body {
                    c_move_value(&IrType::Str, &self.place(*body))?
                } else {
                    "(KuString){0}".into()
                };
                let (body_value, location) = if *kind == 3 {
                    ("(KuString){0}".to_string(), value)
                } else {
                    (value, "(KuString){0}".into())
                };
                out.push_str(&format!(
                    "  {}=(KuStruct___ku_http_response){{{status},{},{body_value},{location}}};\n",
                    self.place(*dst),
                    c_static_utf8_string(content)
                ));
                if let Some(body) = body {
                    self.set_init(out, *body, false);
                }
                self.set_init(out, *dst, true);
            }
            TaskOp::PgResult {
                dst,
                source,
                row,
                col,
                operation,
            } => {
                use crate::ir::task::TaskPgResultOperation as Pg;
                let source = self.place(*source);
                let call = match operation {
                    Pg::Rows => format!("ku_pg_rows({source})"),
                    Pg::Cols => format!("ku_pg_cols({source})"),
                    Pg::Value => format!(
                        "ku_task_host_pg_value((KuTaskAdapterHostV1*)clock->host,{source},{},{})",
                        self.place(row.unwrap()),
                        self.place(col.unwrap())
                    ),
                    Pg::ValueInt => format!(
                        "ku_pg_value_int({source},{},{})",
                        self.place(row.unwrap()),
                        self.place(col.unwrap())
                    ),
                    Pg::ValueBool => format!(
                        "ku_pg_value_bool({source},{},{})",
                        self.place(row.unwrap()),
                        self.place(col.unwrap())
                    ),
                    Pg::IsNull => format!(
                        "ku_pg_is_null({source},{},{})",
                        self.place(row.unwrap()),
                        self.place(col.unwrap())
                    ),
                };
                out.push_str(&format!("  {}={call};\n", self.place(*dst)));
                self.set_init(out, *dst, true);
            }
            TaskOp::JsonDecode { dst, text } => {
                out.push_str(&format!(
                    "  {}=ku_task_host_json_decode((KuTaskAdapterHostV1*)clock->host,{});\n",
                    self.place(*dst),
                    self.place(*text)
                ));
                self.set_init(out, *dst, true);
            }
            TaskOp::JsonValue {
                dst,
                source,
                key,
                operation,
            } => {
                let (function, consumes) = match operation {
                    TaskJsonOperation::Encode => ("encode", false),
                    TaskJsonOperation::Get => ("get", false),
                    TaskJsonOperation::GetOr(default) => {
                        let key = key.ok_or_else(|| unsupported("missing object lookup key"))?;
                        return self.emit_object_default(out, *dst, *source, key, *default);
                    }
                    TaskJsonOperation::RequiredGet => {
                        let key = key.ok_or_else(|| unsupported("missing Task projection key"))?;
                        return self.emit_required_object_field(out, *dst, *source, key);
                    }
                    TaskJsonOperation::Take => ("take", true),
                    TaskJsonOperation::AsInt => ("as_int", true),
                    TaskJsonOperation::AsStr => ("as_str", true),
                };
                let argument = if consumes {
                    format!("&{}", self.place(*source))
                } else if *operation == TaskJsonOperation::Encode
                    && crate::ir::task::json_scalar(self.slot_type(*source)?)
                {
                    // Encoding borrows until the prepaid writer returns.
                    super::ku_value_wrap(self.slot_type(*source)?, &self.place(*source))?
                } else {
                    self.place(*source)
                };
                let key = key
                    .map(|slot| format!(",{}", self.place(slot)))
                    .unwrap_or_default();
                out.push_str(&format!("  {}=ku_task_host_json_{function}((KuTaskAdapterHostV1*)clock->host,{argument}{key});\n",self.place(*dst)));
                if consumes {
                    self.set_init(out, *source, false);
                }
                self.set_init(out, *dst, true);
            }
            TaskOp::JsonObject { dst, fields } => {
                let mut keys = Vec::new();
                let mut values = Vec::new();
                for (key, slot) in fields {
                    keys.push(c_static_utf8_string(key));
                    values.push(match self.slot_type(*slot)? {
                        IrType::Int => format!("ku_v_int({})", self.place(*slot)),
                        IrType::Bool => format!("ku_v_bool({})", self.place(*slot)),
                        IrType::Null => "ku_v_null()".into(),
                        IrType::Str => format!("ku_v_str({})", self.place(*slot)),
                        IrType::Nullable(inner) => {
                            let wrapper = match inner.as_ref() {
                                IrType::Int => "ku_v_int",
                                IrType::Bool => "ku_v_bool",
                                IrType::Str => "ku_v_str",
                                _ => return Err(unsupported("Task object nullable field type")),
                            };
                            let place = self.place(*slot);
                            format!(
                                "(({place}).is_null ? ku_v_null() : {wrapper}(({place}).value))"
                            )
                        }
                        IrType::Named(name) if name == "__ku_value" => self.place(*slot),
                        _ => return Err(unsupported("Task JSON object field type")),
                    });
                }
                // The array initially aliases registered frame owners. The
                // host first reserves while those owners are still visible,
                // then consumes every field on success and on failure. It
                // cannot reconcile between that move and this publication.
                let call = if fields.is_empty() {
                    "ku_task_host_json_build_object((KuTaskAdapterHostV1*)clock->host,NULL,NULL,0u)"
                        .to_string()
                } else {
                    format!("ku_task_host_json_build_object((KuTaskAdapterHostV1*)clock->host,(KuString[]){{{}}},(KuValue[]){{{}}},{}u)",keys.join(","),values.join(","),fields.len())
                };
                out.push_str(&format!(
                    "  {{ KuResult_kuvalue json_object_result={call};\n"
                ));
                for (_, slot) in fields {
                    if self.owns_slot(*slot) {
                        out.push_str(&format!(
                            "  {}={};\n",
                            self.place(*slot),
                            c_zero_initializer(self.slot_type(*slot)?)?
                        ));
                        self.set_init(out, *slot, false);
                    }
                }
                out.push_str("  if(!json_object_result.ok) {\n  if(cleanup)ku_error_drop(&json_object_result.error);\n");
                self.emit_runtime_error(out, "ku_error_move(&json_object_result.error)")?;
                out.push_str("  }\n");
                out.push_str(&format!(
                    "  {}=ku_value_move(&json_object_result.value);\n",
                    self.place(*dst)
                ));
                self.set_init(out, *dst, true);
                out.push_str("  }\n");
            }
            TaskOp::JsonEncodeObject { dst, fields } => {
                let mut keys = Vec::new();
                let mut values = Vec::new();
                for (key, slot) in fields {
                    keys.push(c_static_utf8_string(key));
                    let wrapper = match self.slot_type(*slot)? {
                        IrType::Int => "ku_v_int",
                        IrType::Bool => "ku_v_bool",
                        IrType::Str => "ku_v_str",
                        IrType::Null => "ku_v_null",
                        _ => return Err(unsupported("Task JSON field type")),
                    };
                    values.push(if wrapper == "ku_v_null" {
                        "ku_v_null()".into()
                    } else {
                        format!("{wrapper}({})", self.place(*slot))
                    });
                }
                let call = if fields.is_empty() {
                    "ku_task_host_json_object((KuTaskAdapterHostV1*)clock->host,NULL,NULL,0u)"
                        .to_string()
                } else {
                    format!("ku_task_host_json_object((KuTaskAdapterHostV1*)clock->host,(KuString[]){{{}}},(KuValue[]){{{}}},{}u)",keys.join(","),values.join(","),fields.len())
                };
                out.push_str(&format!("  {}={call};\n", self.place(*dst)));
                self.set_init(out, *dst, true);
            }
            TaskOp::Drop { slot } | TaskOp::DropIfInit { slot } => {
                self.emit_slot_drop(out, *slot)?;
            }
            TaskOp::Start {
                dst,
                function,
                arguments,
            } => {
                out.push_str(&format!("  {{ uint32_t started=ku_task_{}_start_hosted((const KuTaskAdapterHostV1*)clock->host",function.0));
                for argument in arguments {
                    out.push_str(&format!(", &{}", self.place(*argument)));
                }
                out.push_str(&format!(", &{});\n  if (started!=KU_TASK_DRIVER_OK) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }} }}\n",self.place(*dst)));
                for argument in arguments {
                    if self.owns_slot(*argument) {
                        self.set_init(out, *argument, false);
                    }
                }
                self.set_init(out, *dst, true);
            }
            TaskOp::StartIndirect {
                dst,
                callee,
                arguments,
            } => {
                let index = self
                    .indirect_calls
                    .binary_search_by_key(&(state, operation_id), |call| {
                        (call.state.0, call.operation)
                    })
                    .map_err(|_| unsupported("indirect Start has no verified target plan"))?;
                out.push_str(&format!(
                    "  {{ uint32_t started; switch ({}) {{\n",
                    self.place(*callee)
                ));
                for target in &self.indirect_calls[index].targets {
                    out.push_str(&format!("  case {}u: started=ku_task_{}_start_hosted((const KuTaskAdapterHostV1*)clock->host", target.0, target.0));
                    for argument in arguments {
                        out.push_str(&format!(", &{}", self.place(*argument)));
                    }
                    out.push_str(&format!(", &{}); break;\n", self.place(*dst)));
                }
                // Invalid identities must fail before any owned input moves.
                out.push_str("  default: frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE;\n  }\n  if (started!=KU_TASK_DRIVER_OK) { frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; } }\n");
                for argument in arguments {
                    if self.owns_slot(*argument) {
                        self.set_init(out, *argument, false);
                    }
                }
                self.set_init(out, *dst, true);
            }
            TaskOp::Print { value, newline } => {
                let place = self.place(*value);
                let print_type = self.slot_type(*value)?;
                let expression = match print_type {
                    IrType::Array(_) if crate::ir::task::array_layers(print_type) >= 2 => {
                        out.push_str("  { int print_failed=0;\n");
                        Self::emit_nested_print(out, print_type, &place, 0)?;
                        "print_failed".to_owned()
                    }
                    IrType::Array(element) if crate::ir::task::flat_array(print_type) => {
                        let item = format!("({place}).data[print_index]");
                        let output = match element.as_ref() {
                            IrType::Int => format!("ku_output_printf(\"%lld\",(long long){item})"),
                            IrType::Bool => {
                                format!("ku_output_write({item}?\"true\":\"false\",{item}?4u:5u)")
                            }
                            IrType::Str => format!("ku_output_write({item}.ptr,{item}.len)"),
                            IrType::Float => format!("ku_task_print_float({item})"),
                            _ => unreachable!("verified flat row"),
                        };
                        // Stream a borrowed row directly, retaining the existing Task
                        // write-error unwind and avoiding an allocated display string.
                        out.push_str(&format!(
                            "  {{ int print_failed=ku_output_write(\"[\",1u)<0;\n  for(size_t print_index=0;!print_failed && print_index<({place}).len;print_index++) {{\n    print_failed=(print_index && ku_output_write(\", \",2u)<0) || {output}<0;\n  }}\n"
                        ));
                        "print_failed || ku_output_write(\"]\",1u)<0".to_owned()
                    }
                    IrType::Nullable(inner) => {
                        let payload = match inner.as_ref() {
                            IrType::Int => format!("ku_output_printf(\"%lld\",(long long){place}.value) < 0"),
                            IrType::Bool => format!("ku_output_write({place}.value ? \"true\" : \"false\",{place}.value ? 4u : 5u) < 0"),
                            IrType::Str => format!("ku_output_write({place}.value.ptr,{place}.value.len) < 0"),
                            IrType::Null => "ku_output_write(\"null\",4u) < 0".into(),
                            _ => return Err(unsupported("unsupported Task nullable output")),
                        };
                        format!(
                            "({place}.is_null ? (ku_output_write(\"null\",4u)<0) : ({payload}))"
                        )
                    }
                    IrType::Int => format!("ku_output_printf(\"%lld\",(long long){place}) < 0"),
                    IrType::Bool => format!(
                        "ku_output_write({place} ? \"true\" : \"false\",{place} ? 4u : 5u) < 0"
                    ),
                    IrType::Null => "ku_output_write(\"null\",4u) < 0".to_string(),
                    IrType::Str => format!("ku_output_write({place}.ptr,{place}.len) < 0"),
                    IrType::Float => format!("ku_task_print_float({place}) < 0"),
                    ty if crate::ir::task::json_value_type(ty) => format!(
                        "({place}.tag==KU_STR ? ku_output_write({place}.as.s.ptr,{place}.as.s.len) : \
                         {place}.tag==KU_INT ? ku_output_printf(\"%lld\",(long long){place}.as.i) : \
                         {place}.tag==KU_FLOAT ? ku_output_printf(\"%.17g\",{place}.as.f) : \
                         {place}.tag==KU_BOOL ? ku_output_write({place}.as.b?\"true\":\"false\",{place}.as.b?4u:5u) : \
                         {place}.tag==KU_OBJECT ? ku_output_write(\"[object]\",8u) : \
                         {place}.tag==KU_ARRAY ? ku_output_write(\"[array]\",7u) : ku_output_write(\"null\",4u)) < 0"
                    ),
                    ty if crate::ir::task_lower::sums::valid_layout(ty, self.layouts) => {
                        use crate::ir::task_lower::sums::{mask, BOOL, FLOAT, INT, NIL, STR};
                        let mask = mask(ty).expect("validated Task sum");
                        let arms = [
                            (INT,format!("ku_output_printf(\"%lld\",(long long){place}.integer)")),
                            (BOOL,format!("ku_output_write({place}.boolean?\"true\":\"false\",{place}.boolean?4u:5u)")),
                            (STR,format!("ku_output_write({place}.text.ptr,{place}.text.len)")),
                            (NIL,"ku_output_write(\"null\",4u)".to_owned()),
                            (FLOAT,format!("ku_task_print_float({place}.real)")),
                        ];
                        let mut body = String::from("-1");
                        for (tag, write) in arms {
                            if mask & tag != 0 {
                                body = format!("{place}.tag=={tag} ? {write} : {body}")
                            }
                        }
                        format!("({body}) < 0")
                    }
                    _ => return Err(unsupported("Task print requires primitive value")),
                };
                out.push_str(&format!(
                    "  if ({expression}{} || ku_output_flush()<0) {{\n",
                    if *newline {
                        " || ku_output_printf(\"\\n\")<0"
                    } else {
                        ""
                    }
                ));
                self.emit_runtime_error(out,"ku_error_make(ku_string_static((const uint8_t*)\"io\",2),ku_string_static((const uint8_t*)\"write_failed\",12),ku_string_static((const uint8_t*)\"output write failed\",19))")?;
                out.push_str("  }\n");
                if crate::ir::task::frame_array(print_type) {
                    out.push_str("  }\n");
                }
            }
        }
        Ok(())
    }

    fn emit_checked_integer(
        &self,
        out: &mut COutput,
        dst: SlotId,
        call: &str,
        state: usize,
    ) -> KuResult<()> {
        // Inputs are already materialized Copy slots. The helper neither exits
        // nor writes the destination on failure; cleanup follows the same
        // outer-runtime-failure path as native Task output errors.
        out.push_str(&format!(
            "  {{ uint32_t arithmetic_status = {call};\n  if (arithmetic_status != KU_INT_OK) {{\n"
        ));
        if self.scalar_direct_state(state) {
            out.push_str(&format!("  frame->header.state={state}u;\n"));
        }
        self.emit_runtime_error(out,
            "ku_error_make((KuString){0},(KuString){0},arithmetic_status==KU_INT_DIV_ZERO ? ku_string_static((const uint8_t*)\"division by zero\",16) : ku_string_static((const uint8_t*)\"integer overflow\",16))")?;
        out.push_str("  } }\n");
        self.set_init(out, dst, true);
        Ok(())
    }

    fn emit_string_allocation_check(&self, out: &mut COutput, status: &str) -> KuResult<()> {
        out.push_str(&format!("  if ({status}==KU_TASK_DRIVER_LIMIT || {status}==KU_TASK_HOST_ALLOCATION_FAILED) {{\n"));
        self.emit_runtime_error(out,&format!("ku_error_make({},{status}==KU_TASK_DRIVER_LIMIT ? {} : {},{status}==KU_TASK_DRIVER_LIMIT ? {} : {})",c_static_utf8_string("task"),c_static_utf8_string("memory_limit"),c_static_utf8_string("out_of_memory"),c_static_utf8_string("native Task allocation budget exceeded"),c_static_utf8_string("native Task allocation failed")))?;
        out.push_str(&format!("  }}\n  if ({status}!=KU_TASK_DRIVER_OK) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n"));
        Ok(())
    }

    // Stream the live prefix without cloning rows or materializing a display
    // string. The caller flushes once and takes the normal I/O error edge.
    fn emit_nested_print(
        out: &mut COutput,
        ty: &IrType,
        place: &str,
        depth: usize,
    ) -> KuResult<()> {
        if let IrType::Array(inner) = ty {
            let i = format!("print_layer_{depth}");
            out.push_str(&format!("  print_failed=ku_output_write(\"[\",1u)<0;\n  for(size_t {i}=0;!print_failed && {i}<({place}).len;{i}++) {{\n    if ({i} && ku_output_write(\", \",2u)<0) {{ print_failed=1; break; }}\n"));
            Self::emit_nested_print(out, inner, &format!("({place}).data[{i}]"), depth + 1)?;
            out.push_str("  }\n  print_failed=print_failed || ku_output_write(\"]\",1u)<0;\n");
        } else {
            let write = match ty {
                IrType::Int => format!("ku_output_printf(\"%lld\",(long long){place})"),
                IrType::Bool => {
                    format!("ku_output_write({place}?\"true\":\"false\",{place}?4u:5u)")
                }
                IrType::Str => format!("ku_output_write({place}.ptr,{place}.len)"),
                IrType::Float => format!("ku_task_print_float({place})"),
                _ => return Err(unsupported("nested array print leaf")),
            };
            out.push_str(&format!("    print_failed={write}<0;\n"));
        }
        out.check()
    }

    // Only explicit .clone() reaches this path. Publish each child's
    // initialized header before its first fallible write, so reconciliation
    // and cancellation can always walk the initialized prefix.
    fn emit_nested_clone(
        &self,
        out: &mut COutput,
        element: &IrType,
        source: &str,
        destination: &str,
        depth: usize,
    ) -> KuResult<()> {
        let index = format!("deep_index_{depth}");
        let src = format!("{source}.data[{index}]");
        let dst = format!("{destination}.data[{index}]");
        out.push_str(&format!(
            "  for(size_t {index}=0; {index}<{source}.len; {index}++) {{\n"
        ));
        match element {
            IrType::Array(inner) => {
                out.push_str(&format!("    void* child=NULL; uint32_t reserved=ku_task_host_allocate_array((KuTaskAdapterHostV1*)clock->host,{src}.len,sizeof({}),&child);\n", c_type(inner)?));
                self.emit_array_allocation_check(out, "reserved")?;
                out.push_str(&format!(
                    "    {dst}=({}){{0,child,{src}.len}}; {destination}.len++;\n",
                    c_type(element)?
                ));
                self.emit_nested_clone(out, inner, &src, &dst, depth + 1)?;
            }
            IrType::Str => {
                out.push_str(&format!("    uint32_t cloned=ku_task_host_clone_string((KuTaskAdapterHostV1*)clock->host,{src},&{dst});\n"));
                self.emit_array_allocation_check(out, "cloned")?;
                out.push_str(&format!("    {destination}.len++;\n"));
            }
            IrType::Int | IrType::Bool => {
                out.push_str(&format!("    {dst}={src}; {destination}.len++;\n"))
            }
            _ => return Err(unsupported("nested array clone leaf")),
        }
        out.push_str("  }\n");
        out.check()
    }

    fn emit_array_allocation_check(&self, out: &mut COutput, status: &str) -> KuResult<()> {
        out.push_str(&format!("  if ({status}==KU_TASK_DRIVER_LIMIT || {status}==KU_TASK_HOST_ALLOCATION_FAILED) {{\n"));
        self.emit_runtime_error(out,&format!("ku_error_make({},{status}==KU_TASK_DRIVER_LIMIT ? {} : {},{status}==KU_TASK_DRIVER_LIMIT ? {} : {})",c_static_utf8_string("task"),c_static_utf8_string("memory_limit"),c_static_utf8_string("out_of_memory"),c_static_utf8_string("native Task array allocation budget exceeded"),c_static_utf8_string("native Task array allocation failed")))?;
        out.push_str(&format!("  }}\n  if ({status}!=KU_TASK_DRIVER_OK) {{ frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }}\n"));
        Ok(())
    }

    fn emit_runtime_error(&self, out: &mut COutput, error: &str) -> KuResult<()> {
        if self.outline_active.get() {
            return Err(unsupported("unproved runtime error in outlined Task loop"));
        }
        // A loop block has reserved capacity, not charged future work. A
        // failing operation settles the states actually entered up to and
        // including this state, and publishes only its preceding Copy effects.
        // Later operations in that same state have not run.
        let prefix = self.loop_error_prefix.take();
        let transfer = self.loop_init_transfer.take();
        let operations = self.reservation_error_operations.take();
        if let Some(prefix) = prefix {
            out.push_str(&format!(
                "  __ku_dispatch_budget-=__ku_loop_cost+{prefix}u;\n"
            ));
            self.emit_loop_init_transfer(out, transfer.unwrap());
        }
        if let Some(operations) = operations {
            self.emit_reservation_state_operations(out, operations);
        }
        let result = self.emit_runtime_error_body(out, error);
        self.loop_error_prefix.set(prefix);
        self.loop_init_transfer.set(transfer);
        self.reservation_error_operations.set(operations);
        result
    }

    fn emit_runtime_error_body(&self, out: &mut COutput, error: &str) -> KuResult<()> {
        self.emit_compute_close(out);
        self.emit_scalar_region_header_flush(out);
        self.emit_reservation_close(out, true);
        let IrType::Result(inner) = &self.function.result else {
            return Err(unsupported("runtime exit requires Result"));
        };
        if self.exit_bridge {
            // Cleanup already has a genuine R2 reason. Do not evaluate/consume
            // a new error expression or replace that reason with a staged exit.
            out.push_str(if self.finally.state_cleanup.is_empty() {
                "    if (cleanup) goto ku_task_terminated;\n"
            } else {
                "    if (cleanup) goto ku_task_protected_failure;\n"
            });
        }
        out.push_str(&format!("    frame->result=({}){{false,{}, {error}}};\n    frame->header.result_initialized=1;\n    frame->header.exit_class=KU_TASK_EXIT_RUNTIME_FAILURE;\n",c_type(&self.function.result)?,c_zero_initializer(inner)?));
        if self.exit_bridge {
            // Await has already copied the inherited absolute deadline. Keep
            // it unchanged here; arithmetic/Print do not create a new budget.
            self.emit_exit_staged(out);
        } else {
            self.emit_all_slot_drops(out, true)?;
            out.push_str("    frame->header.status=KU_TASK_FRAME_READY; frame->header.running=0; return KU_TASK_FRAME_READY;\n");
        }
        Ok(())
    }

    fn emit_exit_staged(&self, out: &mut COutput) {
        // The Result and current ownership bitmap no longer match any prior
        // Suspend/Await cleanup edge. Cancellation must use the bitmap fallback
        // after the adapter has durably handed off every remaining Task owner.
        if self.finally.state_cleanup.is_empty() {
            out.push_str("  frame->header.cleanup_state = UINT32_MAX;\n");
        } else {
            out.push_str(&format!("  frame->header.cleanup_state = frame->header.exit_class==KU_TASK_EXIT_RUNTIME_FAILURE && frame->header.has_exit_deadline ? {}_finally_cleanup(frame->header.state) : UINT32_MAX;\n",self.prefix));
        }
        out.push_str("  frame->header.status=KU_TASK_FRAME_EXIT_STAGED; frame->header.running=0; return KU_TASK_FRAME_EXIT_STAGED;\n");
    }

    fn emit_slot_drop(&self, out: &mut COutput, slot: SlotId) -> KuResult<()> {
        if self.map_concat.is_some_and(|proof| proof.temporary == slot) {
            // The eliminated slot is never written or initialized. Its local
            // view is not an owner and must not reach any cleanup destructor.
            return Ok(());
        }
        if self.task_slot(slot) {
            return Ok(());
        }
        if self.loop_init_transfer.get().is_some() {
            // Loop eligibility admits only Copy scalars: conditional drop has
            // no destructor and its complete effect is clearing this one bit.
            self.set_init(out, slot, false);
            return Ok(());
        }
        let bitmap = self.bitmap(slot);
        let bit = Self::bit(slot);
        out.push_str(&format!("  if ({bitmap} & {bit}) {{\n"));
        // Clear the ownership bit before destruction. Existing helpers clear
        // their header too; neither an error path nor later frame destruction
        // can become a second owner of the same payload.
        self.set_init(out, slot, false);
        if matches!(
            self.function.slots[slot.0].ty,
            TaskSlotType::Callable { .. }
        ) {
            out.push_str(&format!("  {} = 0;\n", self.place(slot)));
        } else if self.owns_slot(slot) {
            out.push_str(&format!(
                "  {}\n",
                drop_statement(self.slot_type(slot)?, &self.place(slot))?
            ));
        }
        out.push_str("  }\n");
        Ok(())
    }

    fn emit_all_slot_drops(&self, out: &mut COutput, include_stack: bool) -> KuResult<()> {
        for index in (0..self.function.slots.len()).rev() {
            out.check()?;
            if include_stack || self.persistent.contains(&index) {
                self.emit_slot_drop(out, SlotId(index))?;
            }
        }
        Ok(())
    }

    fn emit_resume(&self, out: &mut COutput) {
        let prefix = &self.prefix;
        let frame_type = &self.frame_type;
        out.push_str(&format!(
            "static uint32_t {prefix}_resume(void* storage, size_t bytes, uint32_t abi, const KuTaskFrameClockV1* clock) {{\n\
               uint32_t checked = {prefix}_check(storage, bytes, abi);\n\
               if (checked != KU_TASK_FRAME_OK) return checked;\n\
               {frame_type}* frame = ({frame_type}*)storage;\n\
               if (ku_task_frame_is_terminal(frame->header.status) || frame->header.status == KU_TASK_FRAME_EXIT_STAGED || frame->header.status == KU_TASK_FRAME_SCOPE_REQUEST) return frame->header.status;\n\
               if (!clock || !clock->now_ms || ({hosted} && !clock->host)) return KU_TASK_FRAME_INVALID_ARGUMENT;\n\
               frame->header.running = 1;\n\
               return {prefix}_drive(frame, clock, 0);\n\
             }}\n",
            hosted=if self.hosted { "1" } else { "0" }
        ));
    }

    fn emit_finish_exit_values(&self, out: &mut COutput) -> KuResult<()> {
        let prefix = &self.prefix;
        let frame_type = &self.frame_type;
        out.push_str(&format!(
            "static uint32_t {prefix}_finish_exit_values(void* storage, size_t bytes, uint32_t abi) {{\n\
               uint32_t checked = {prefix}_check(storage, bytes, abi);\n\
               if (checked != KU_TASK_FRAME_OK) return checked;\n"
        ));
        if !self.exit_bridge {
            out.push_str("  return KU_TASK_FRAME_INVALID_STATE;\n}\n");
            return out.check();
        }
        out.push_str(&format!(
            "  {frame_type}* frame = ({frame_type}*)storage;\n\
               if (frame->header.status != KU_TASK_FRAME_EXIT_STAGED || (frame->header.initialized & UINT64_C({task_mask}))) return KU_TASK_FRAME_INVALID_STATE;\n\
               frame->header.running = 1;\n",
            task_mask = self.task_mask
        ));
        if !self.finally.state_cleanup.is_empty() {
            out.push_str("  if (frame->header.cleanup_state!=UINT32_MAX) { frame->header.running=0; return KU_TASK_FRAME_INVALID_STATE; }\n");
        }
        // All owned Values are persistent in a bridge, including an empty
        // Task set. Typed drops cannot invoke Ku callbacks or fail halfway;
        // clear their bits once, retaining the independently staged Result.
        self.emit_all_slot_drops(out, false)?;
        if !self.finally.state_cleanup.is_empty() {
            out.push_str("  frame->finally_unwind_active=0; frame->finally_unwind_deadline=0;\n");
        }
        out.push_str(
            "  frame->header.status = KU_TASK_FRAME_READY;\n\
               frame->header.running = 0;\n\
               return KU_TASK_FRAME_OK;\n}\n",
        );
        out.check()
    }

    fn emit_finish_finally(&self, out: &mut COutput) -> KuResult<()> {
        if self.finally.state_cleanup.is_empty() {
            return Ok(());
        }
        let prefix = &self.prefix;
        let frame_type = &self.frame_type;
        out.push_str(&format!(r#"/* All Task headers were transferred before protected user code. The entry
 * witness is consumed before drive, so receipt retries cannot replay finally. */
static uint32_t {prefix}_finish_finally(void* storage, size_t bytes, uint32_t abi,
    uint64_t absolute_deadline, const KuTaskFrameClockV1* clock) {{
  uint32_t checked={prefix}_check(storage,bytes,abi);
  if (checked!=KU_TASK_FRAME_OK) return checked;
  {frame_type}* frame=({frame_type}*)storage;
  if (frame->header.status!=KU_TASK_FRAME_EXIT_STAGED || (frame->header.initialized & UINT64_C({mask}))) return KU_TASK_FRAME_INVALID_STATE;
  if (frame->header.cleanup_state==UINT32_MAX) return KU_TASK_FRAME_OK;
  if (!clock || !clock->now_ms || !clock->host || absolute_deadline==UINT64_MAX) return KU_TASK_FRAME_INVALID_ARGUMENT;
  frame->header.state=frame->header.cleanup_state;
  frame->header.cleanup_state=UINT32_MAX;
  frame->header.cleanup_deadline_ms=absolute_deadline;
  frame->header.running=1;
  checked={prefix}_drive(frame,clock,1);
  return checked==KU_TASK_FRAME_EXIT_STAGED ? KU_TASK_FRAME_OK : KU_TASK_FRAME_INVALID_STATE;
}}
"#,mask=self.task_mask));
        out.check()
    }

    fn emit_terminate(&self, out: &mut COutput) -> KuResult<()> {
        let prefix = &self.prefix;
        let frame_type = &self.frame_type;
        let finally_host = if self.finally.state_cleanup.is_empty() {
            0
        } else {
            1
        };
        out.push_str(&format!(
            "static uint32_t {prefix}_terminate(void* storage, size_t bytes, uint32_t abi, uint32_t reason, uint64_t absolute_cleanup_deadline_ms, const KuTaskFrameClockV1* clock) {{\n\
               uint32_t checked = {prefix}_check(storage, bytes, abi);\n\
               if (checked != KU_TASK_FRAME_OK) return checked;\n\
               if (reason != KU_TASK_FRAME_CANCELLED && reason != KU_TASK_FRAME_TIMED_OUT) return KU_TASK_FRAME_INVALID_ARGUMENT;\n\
               {frame_type}* frame = ({frame_type}*)storage;\n\
               if (frame->header.initialized & UINT64_C({task_mask})) return KU_TASK_FRAME_INVALID_STATE;\n\
               if (ku_task_frame_is_terminal(frame->header.status)) return frame->header.status;\n\
               if (!clock || !clock->now_ms || ({finally_host} && !clock->host)) return KU_TASK_FRAME_INVALID_ARGUMENT;\n\
               frame->header.status = reason;\n\
               frame->header.cleanup_deadline_ms = absolute_cleanup_deadline_ms;\n\
               frame->header.running = 1;\n\
               if (frame->header.cleanup_state != UINT32_MAX) {{\n\
                 frame->header.state = frame->header.cleanup_state;\n\
                 return {prefix}_drive(frame, clock, 1);\n\
               }}\n\
               /* Entry, mid-drive cancellation and staged exits use current bitmap facts. */\n\
               if (clock->now_ms(clock->context) >= absolute_cleanup_deadline_ms) frame->header.cleanup_timed_out = 1;\n"
        ,task_mask=self.task_mask));
        // Every owned value reaching this fallback is persistent. A staged
        // Result remains independently owned until the all-Task handoff check
        // above succeeds; cancellation then discards it exactly once.
        self.emit_all_slot_drops(out, false)?;
        if self.exit_bridge {
            out.push_str(&format!(
                "  if (frame->header.result_initialized) {{\n\
                     frame->header.result_initialized = 0;\n\
                     {}\n\
                   }}\n",
                drop_statement(&self.function.result, "frame->result")?
            ));
        }
        out.push_str(
            "  frame->header.running = 0;\n\
               return frame->header.status;\n}\n",
        );
        Ok(())
    }

    fn emit_take_result(&self, out: &mut COutput) -> KuResult<()> {
        let prefix = &self.prefix;
        let frame_type = &self.frame_type;
        let result_type = c_type(&self.function.result)?;
        let tag_check = match &self.function.result {
            IrType::Result(inner) => crate::ir::task::enum_layout(self.layouts, inner)
                .filter(|layout| crate::ir::task::enum_int_variant(layout).is_some())
                .map(|layout| format!(
                    "if (frame->result.ok && (uint32_t)frame->result.value.tag>={}u) return KU_TASK_FRAME_INVALID_STATE;\n",
                    layout.variants.len(),
                ))
                .unwrap_or_default(),
            _ => String::new(),
        };
        let string_enum = match &self.function.result {
            IrType::Result(inner) => crate::ir::task::enum_layout(self.layouts, inner)
                .filter(|layout| crate::ir::task::enum_str_variant(layout).is_some()),
            _ => None,
        };
        let owned_preflight = if let Some(layout) = string_enum {
            let alias_checks = super::task_adapter::string_enum_result_strings(self.layouts, &self.function.result, "frame->result", &|leaf| {
                format!("  checked=ku_task_adapter_string_charge({leaf},&payload_bytes);\n  if (checked!=KU_TASK_DRIVER_OK || ku_task_adapter_string_overlaps({leaf},output,sizeof(*output))) return KU_TASK_FRAME_INVALID_ARGUMENT;\n")
            }).ok_or_else(|| unsupported("missing Task result string alias check"))?;
            format!("if (frame->result.ok && (uint32_t)frame->result.value.tag>={}u) return KU_TASK_FRAME_INVALID_STATE;\n  size_t payload_bytes=0;\n{alias_checks}", layout.variants.len())
        } else {
            String::new()
        };
        out.push_str(&format!(
            "static uint32_t {prefix}_take_result(void* storage, size_t bytes, uint32_t abi, {result_type}* output) {{\n\
               uint32_t checked = {prefix}_check(storage, bytes, abi);\n\
               if (checked != KU_TASK_FRAME_OK) return checked;\n\
               {frame_type}* frame = ({frame_type}*)storage;\n\
               if (frame->header.status != KU_TASK_FRAME_READY || !frame->header.result_initialized) return KU_TASK_FRAME_INVALID_STATE;\n\
               if (!ku_task_frame_storage_valid(output, sizeof(*output), sizeof(*output), KU_TASK_FRAME_ALIGNOF({result_type})) || ku_task_frame_ranges_overlap(storage, bytes, output, sizeof(*output))) return KU_TASK_FRAME_INVALID_ARGUMENT;\n\
               {owned_preflight}if (!({})) return KU_TASK_FRAME_INVALID_ARGUMENT;\n\
               {tag_check}*output = {};\n\
               frame->header.result_initialized = 0;\n\
               return KU_TASK_FRAME_OK;\n\
             }}\n",
            super::task_adapter::outcome_empty_expr(self.layouts, &self.function.result, "(*output)")?,
            c_move_value(&self.function.result, "frame->result")?
        ));
        Ok(())
    }

    fn emit_destroy(&self, out: &mut COutput) -> KuResult<()> {
        let prefix = &self.prefix;
        let frame_type = &self.frame_type;
        out.push_str(&format!(
            "static uint32_t {prefix}_destroy(void* storage, size_t bytes, uint32_t abi) {{\n\
               uint32_t checked = {prefix}_check(storage, bytes, abi);\n\
               if (checked != KU_TASK_FRAME_OK) return checked;\n\
               {frame_type}* frame = ({frame_type}*)storage;\n\
               if (!ku_task_frame_is_terminal(frame->header.status)) return KU_TASK_FRAME_INVALID_STATE;\n"
        ));
        out.push_str(&format!(
            "  if (frame->header.initialized & UINT64_C({})) return KU_TASK_FRAME_INVALID_STATE;\n",
            self.task_mask
        ));
        self.emit_all_slot_drops(out, false)?;
        out.push_str(&format!(
            "  if (frame->header.result_initialized) {{\n\
                 frame->header.result_initialized = 0;\n\
                 {}\n\
               }}\n\
               frame->header.status = KU_TASK_FRAME_DESTROYED;\n\
               return KU_TASK_FRAME_OK;\n\
             }}\n",
            drop_statement(&self.function.result, "frame->result")?
        ));
        Ok(())
    }
}

fn require_slot_type(ty: &IrType) -> KuResult<()> {
    if crate::ir::task::local_time_type(ty)
        || crate::ir::task::error_type(ty)
        || crate::ir::task::local_bytes_type(ty)
        || crate::ir::task::local_net_type(ty)
        || crate::ir::task::http_type(ty)
        || crate::ir::task::local_pg_type(ty)
        || crate::ir::task::local_json_type(ty)
        || crate::ir::task::record_type(ty)
        || crate::ir::task::nullable_record(ty)
        || crate::ir::task::enum_name(ty).is_some()
    {
        return Ok(());
    }
    match ty {
        IrType::Nullable(inner) if crate::ir::task::nullable_leaf(ty) => require_slot_type(inner),
        IrType::Float | IrType::Int | IrType::Bool | IrType::Null | IrType::Str => Ok(()),
        IrType::Array(_)
            if crate::ir::task::stored_array(ty) || crate::ir::task::pg_params_array(ty) =>
        {
            Ok(())
        }
        IrType::Result(_) => require_result_type(ty),
        _ => Err(unsupported(
            "native task frame R1 does not support this slot type",
        )),
    }
}

fn require_result_type(ty: &IrType) -> KuResult<()> {
    if matches!(ty, IrType::Result(inner) if matches!(**inner, IrType::Float | IrType::Int | IrType::Bool | IrType::Null | IrType::Str) || crate::ir::task::nullable_leaf(inner) || crate::ir::task::frame_array(inner) || crate::ir::task::http_response_type(inner) || crate::ir::task::record_type(inner) || crate::ir::task::enum_name(inner).is_some() || matches!(inner.as_ref(), IrType::Named(name) if name == "__ku_pg_result"))
    {
        Ok(())
    } else {
        Err(unsupported(
            "native task frame requires Result of a supported primitive or flat array",
        ))
    }
}

pub(super) fn drop_statement(ty: &IrType, place: &str) -> KuResult<String> {
    if let IrType::Result(inner) = ty {
        Ok(format!(
            "ku_result_drop_{}(&{place});",
            c_type_suffix(inner)?
        ))
    } else {
        c_drop_value(ty, place)
    }
}

// Empty typed output is checked by fields, not indeterminate C struct padding.
// This neither dereferences payload pointers nor drops an existing output.
pub(super) fn empty_value_expr(ty: &IrType, place: &str) -> KuResult<String> {
    if crate::ir::task::enum_name(ty).is_some() {
        return Ok(format!(
            "({place}).tag == 0 && ({place}).payload.empty == 0"
        ));
    }
    if matches!(ty, IrType::Named(name) if name == "__ku_value") {
        return Ok(format!("({place}).tag == KU_NULL"));
    }
    if matches!(ty, IrType::Named(name) if name == "__ku_pg_result") {
        return Ok(format!("({place}) == NULL"));
    }
    if crate::ir::task::pg_capture_type(ty) {
        return Ok(format!(
            "!({place}).client && !({place}).env && !({place}).deadline"
        ));
    }
    if crate::ir::task::http_response_type(ty) {
        let leaves = ["content_type", "body", "location"]
            .iter()
            .map(|name| empty_value_expr(&IrType::Str, &format!("({place}).{name}")))
            .collect::<KuResult<Vec<_>>>()?;
        return Ok(format!(
            "!({place}).status && !KU_HTTP_RESPONSE_MAP({place}) && ({})",
            leaves.join(") && (")
        ));
    }
    if crate::ir::task::http_request_type(ty) {
        let leaves = ["method", "path", "body"]
            .iter()
            .map(|name| empty_value_expr(&IrType::Str, &format!("({place}).{name}")))
            .collect::<KuResult<Vec<_>>>()?;
        return Ok(format!(
            "!({place}).params && !({place}).query && !({place}).headers && ({})",
            leaves.join(") && (")
        ));
    }
    if crate::ir::task::error_type(ty) {
        return Ok(format!(
            "({}) && ({}) && ({})",
            empty_value_expr(&IrType::Str, &format!("({place}).domain"))?,
            empty_value_expr(&IrType::Str, &format!("({place}).code"))?,
            empty_value_expr(&IrType::Str, &format!("({place}).message"))?
        ));
    }
    match ty {
        IrType::Nullable(_) => Ok(format!("({place}).is_null")),
        IrType::Named(name) if name == "__ku_net_client" => Ok(format!("({place}) == NULL")),
        IrType::Named(name) if name == "__ku_bytes" => Ok(format!("({place}).ptr == NULL && ({place}).len == 0 && ({place}).capacity == 0 && ({place}).storage == 0")),
        IrType::Float | IrType::Int | IrType::Bool | IrType::Null => Ok(format!("({place}) == 0")),
        IrType::Str => Ok(format!(
            "({place}).ptr == NULL && ({place}).len == 0 && ({place}).capacity == 0 && ({place}).storage == 0"
        )),
        IrType::Array(_) if crate::ir::task::stored_array(ty) || crate::ir::task::pg_params_array(ty) => Ok(format!(
            "({place}).data == NULL && ({place}).len == 0 && ({place}).capacity == 0"
        )),
        IrType::Result(inner) => Ok(format!(
            "!({place}).ok && ({}) && ({}) && ({}) && ({})",
            empty_value_expr(inner, &format!("({place}).value"))?,
            empty_value_expr(&IrType::Str, &format!("({place}).error.domain"))?,
            empty_value_expr(&IrType::Str, &format!("({place}).error.code"))?,
            empty_value_expr(&IrType::Str, &format!("({place}).error.message"))?
        )),
        _ => Err(unsupported("native task output has an unsupported type")),
    }
}

fn constant_expr(value: &TaskConstant, ty: &IrType) -> KuResult<String> {
    match value {
        TaskConstant::FloatBits(bits) => {
            let value = f64::from_bits(*bits);
            if !value.is_finite() {
                return Err(unsupported("nonfinite Task constant"));
            }
            Ok(format!("{value:e}"))
        }
        TaskConstant::Int(i64::MIN) => Ok("INT64_MIN".to_string()),
        TaskConstant::Int(value) => Ok(format!("INT64_C({value})")),
        TaskConstant::Bool(value) => Ok(value.to_string()),
        TaskConstant::Null => Ok("0".to_string()),
        TaskConstant::Str(value) => Ok(c_static_utf8_string(value)),
        TaskConstant::UnitEnum { tag } => Ok(format!("({}){{.tag={tag}}}", c_type(ty)?)),
        TaskConstant::Ok(value) => {
            let IrType::Result(inner) = ty else {
                return Err(unsupported(
                    "native task Ok constant requires a Result slot",
                ));
            };
            Ok(format!(
                "({}){{ true, {}, (KuError){{0}} }}",
                c_type(ty)?,
                constant_expr(value, inner)?
            ))
        }
        TaskConstant::Err {
            result,
            domain,
            code,
            message,
        } => {
            if result != ty {
                return Err(unsupported(
                    "native task Err constant has the wrong Result type",
                ));
            }
            let IrType::Result(inner) = ty else {
                return Err(unsupported(
                    "native task Err constant requires a Result slot",
                ));
            };
            Ok(format!(
                "({}){{ false, {}, ku_error_make({}, {}, {}) }}",
                c_type(ty)?,
                c_zero_initializer(inner)?,
                c_static_utf8_string(domain),
                c_static_utf8_string(code),
                c_static_utf8_string(message)
            ))
        }
    }
}

const FRAME_ABI: &str = r#"
/* Internal frame ABI v5: single owner/executor, externally serialized calls.
 * Storage must be zero-filled, suitably aligned, caller-owned and live until
 * destroy finishes; destroy drops payloads but never frees that storage. Do not
 * mutate/copy a live frame. Owned argument headers and their deep payloads must
 * have unique, disjoint ownership. A successful init consumes Owned Str/Result/array
 * parameters; failures consume nothing. Result output must be initialized empty and
 * disjoint. Pending -> terminate -> destroy is frame-layer cleanup, NOT a Ku
 * Task handle-drop implementation. Clock callbacks are trusted non-reentrant,
 * monotonic internal hooks. Hosted child owners must be transferred before
 * terminate/destroy; host pointers are borrowed only during a callback.
 * EXIT_STAGED is stopped but nonterminal: resume cannot replay it, take/destroy
 * reject it. After all Task owners are handed off, finish_exit_values drops
 * Values and makes the retained Result READY. Genuine cancellation may instead
 * terminate, dropping both current Values and the staged Result once.
 * SCOPE_REQUEST is another stopped, nonterminal boundary: repeated resume
 * returns the same request without replaying source operations. Its static
 * descriptor comes from the verified current state; no runtime scope stack is
 * allocated. Continue requires the selected Task bitmap empty and a trusted
 * adapter end/empty witness, then leaves PENDING for a later dispatch phase
 * check. Cancellation retains the request cleanup CFG. Only a real scope-timeout
 * witness stages RuntimeFailure with the supplied original D and invalidates
 * that CFG. Descriptor outputs are exclusive NULL-initialized pointer slots,
 * disjoint from frame and every Owned deep allocation; interval guards do not
 * authenticate arbitrary raw C storage. No helper changes R2 cancellation. */
#define KU_TASK_FRAME_ABI_VERSION 5u
#if defined(_MSC_VER)
#define KU_TASK_FRAME_ALIGNOF(T) __alignof(T)
#else
#define KU_TASK_FRAME_ALIGNOF(T) _Alignof(T)
#endif
enum {
  KU_TASK_FRAME_OK = 0u,
  KU_TASK_FRAME_PENDING = 1u,
  KU_TASK_FRAME_READY = 2u,
  KU_TASK_FRAME_CANCELLED = 3u,
  KU_TASK_FRAME_TIMED_OUT = 4u,
  KU_TASK_FRAME_ABI_MISMATCH = 5u,
  KU_TASK_FRAME_INVALID_STORAGE = 6u,
  KU_TASK_FRAME_INVALID_STATE = 7u,
  KU_TASK_FRAME_LIMIT = 8u,
  KU_TASK_FRAME_INVALID_ARGUMENT = 9u,
  KU_TASK_FRAME_DESTROYED = 10u,
  KU_TASK_FRAME_EXIT_STAGED = 11u,
  KU_TASK_FRAME_SCOPE_REQUEST = 12u
};
typedef struct KuTaskFrameScopeDescriptorV1 {
  uint64_t scope_id, task_mask;
  uint32_t request_state, ready_state, cleanup_state;
} KuTaskFrameScopeDescriptorV1;
typedef struct KuTaskFrameClockV1 {
  uint64_t (*now_ms)(void* context);
  void* context;
  void* host;
} KuTaskFrameClockV1;
typedef struct KuTaskFrameHeaderV1 {
  uint32_t abi_version;
  uint32_t status;
  size_t storage_size;
  uint64_t function_id;
  uint64_t initialized;
  uint64_t cleanup_deadline_ms;
  uint32_t state;
  uint32_t cleanup_state;
  uint32_t running;
  uint32_t result_initialized;
  uint32_t cleanup_timed_out;
  uint32_t exit_class;
  uint32_t has_exit_deadline;
  uint64_t exit_deadline;
} KuTaskFrameHeaderV1;
static int ku_task_frame_storage_valid(const void* storage, size_t bytes,
                                     size_t required, size_t alignment) {
  uintptr_t address = (uintptr_t)storage;
  return storage && alignment && address % alignment == 0 && bytes >= required
      && bytes <= UINTPTR_MAX - address;
}
static int ku_task_frame_ranges_overlap(const void* a, size_t a_size,
                                       const void* b, size_t b_size) {
  uintptr_t a_start = (uintptr_t)a, b_start = (uintptr_t)b;
  /* Callers validate each interval before reaching this helper. */
  return a_start < b_start + b_size && b_start < a_start + a_size;
}
static int ku_task_frame_zero_bytes(const void* storage, size_t bytes) {
  const uint8_t* data = (const uint8_t*)storage;
  /* memcpy permits unaligned storage and preserves the byte-wise aliasing
   * contract. Check complete words only; the tail never reads past bytes. */
  while (bytes >= sizeof(uint64_t)) {
    uint64_t word;
    memcpy(&word, data, sizeof(word));
    if (word) return 0;
    data += sizeof(word);
    bytes -= sizeof(word);
  }
  for (size_t index = 0; index < bytes; index++) if (data[index]) return 0;
  return 1;
}
static int ku_task_frame_is_terminal(uint32_t status) {
  return status == KU_TASK_FRAME_READY || status == KU_TASK_FRAME_CANCELLED
      || status == KU_TASK_FRAME_TIMED_OUT;
}
"#;

#[cfg(test)]
mod scalar_spill_tests {
    use super::*;

    #[test]
    fn loop_copy_transfer_composes_each_taken_prefix_without_touching_other_bits() {
        let changes = [(1u64, true), (2, false), (1, false), (4, true), (2, true)];
        for initial in 0u64..16 {
            let mut expected = initial;
            let mut transfer = CopyInitTransfer::default();
            for (bit, initialized) in changes {
                transfer.record(bit, true, initialized);
                if initialized {
                    expected |= bit;
                } else {
                    expected &= !bit;
                }
                let actual = (initial & !transfer.cached_kill) | transfer.cached_gen;
                assert_eq!(actual, expected); // Includes every cold error prefix.
                assert_eq!(actual & 8, initial & 8); // Nonparticipating/owned bit.
                assert_eq!(transfer.local_gen | transfer.local_kill, 0);
            }
        }
    }

    #[test]
    fn scalar_spill_rewrites_code_and_preserves_quoted_data_comments_and_bounds() {
        let input = r#"const char* text="return KU_TASK_FRAME_READY;";
char quote='\\'; /* return KU_TASK_FRAME_PENDING; */
// return frame->header.status;
if (ready) return KU_TASK_FRAME_READY;
return frame->header.status;
"#;
        let mut out = COutput::new(4096);
        emit_scalar_spill_returns(&mut out, input, "spill(frame,cached_1").unwrap();
        let text = out.finish().unwrap();
        assert!(text.contains("if (ready) return spill(frame,cached_1,KU_TASK_FRAME_READY);"));
        assert!(text.contains("return spill(frame,cached_1,frame->header.status);"));
        assert!(text.contains("\"return KU_TASK_FRAME_READY;\""));
        assert!(text.contains("/* return KU_TASK_FRAME_PENDING; */"));
        assert!(text.contains("// return frame->header.status;"));
        let mut unknown = COutput::new(4096);
        assert!(
            emit_scalar_spill_returns(&mut unknown, "return unexpected;", "spill(frame").is_err()
        );
        let mut bounded = COutput::new(1);
        assert!(emit_scalar_spill_returns(
            &mut bounded,
            "return KU_TASK_FRAME_READY;",
            "spill(frame"
        )
        .is_err());
    }
}
