//! Conservative closed-source proof that every response keeps its legacy
//! content-type/location representation. This is an optimization certificate,
//! not an IR verifier: failure always retains the full public representation.
//! Raw Task/host generation must never use this certificate.

use std::{cell::Cell, collections::HashSet};

use crate::ir::{
    task::{TaskFunction, TaskNetOperation, TaskOp, TaskProgram, TaskSlotType, TaskTerminator},
    FunctionId, IrCallKind, IrExpr, IrExprKind, IrFunction, IrInst, IrLValue, IrProgram,
    IrTerminator, IrType,
};

const RESPONSE: &str = "__ku_http_response";
const MAX_WORK: usize = 100_000;
const MAX_DEPTH: usize = 64;

pub(super) fn proven(program: &IrProgram, tasks: &TaskProgram) -> bool {
    // This is an optional specialization. Bound table widths before making
    // temporary sets or scanning names; larger valid programs retain full ABI.
    const MAX_TABLE_ITEMS: usize = 256;
    if tasks.functions.is_empty()
        || program.functions.len() > MAX_TABLE_ITEMS
        || tasks.functions.len() > MAX_TABLE_ITEMS
        || program.layouts.structs.len() > MAX_TABLE_ITEMS
        || program.layouts.enums.len() > MAX_TABLE_ITEMS
    {
        return false;
    }
    let unique = |ids: Vec<usize>, names: Vec<&str>| {
        ids.iter().copied().collect::<HashSet<_>>().len() == ids.len()
            && names.iter().copied().collect::<HashSet<_>>().len() == names.len()
    };
    if !unique(
        program.functions.iter().map(|f| f.id.0).collect(),
        program.functions.iter().map(|f| f.name.as_str()).collect(),
    ) || !unique(
        tasks.functions.iter().map(|f| f.id.0).collect(),
        tasks.functions.iter().map(|f| f.name.as_str()).collect(),
    ) {
        return false;
    }
    let proof = Proof {
        program,
        tasks,
        remaining: Cell::new(MAX_WORK),
        routes: Cell::new(0),
    };
    // The complete bounded walk must precede recursive emitter visitors. Each
    // expression is depth-bounded, every MakeClosure names a real definition,
    // and empty blocks/states also consume work. Thus their subsequent scans
    // visit at most MAX_WORK nodes and their closure-ID lists contain <=256
    // identities; they cannot hide unbounded quadratic visitor work.
    if !program.functions.iter().all(|f| proof.function(f))
        || !tasks.functions.iter().all(|f| proof.task(f))
        || proof.routes.get() == 0
    {
        return false;
    }
    // Match the factory set actually published by the HTTP emitter. Its thunk
    // visitor omits BindError/Store projections; seeing a closure only there
    // must not enable compact layout while synchronous dispatch remains.
    let thunk_targets = super::closure_thunk_targets(program);
    let mut factories = HashSet::new();
    for task in &tasks.functions {
        if !proof.spend()
            || task
                .parameters
                .iter()
                .any(|slot| slot.0 >= task.slots.len())
        {
            return false;
        }
        if !super::task_http::is_handler(task) {
            continue;
        }
        let Some(setup) = proof.definition_named(&task.name) else {
            continue;
        };
        let mut emitted = setup.is_closure_body;
        if !emitted {
            for target in &thunk_targets {
                if !proof.spend() {
                    return false;
                }
                if target.id == setup.id {
                    emitted = true;
                    break;
                }
            }
        }
        if emitted {
            factories.insert(setup.id);
        }
    }
    !factories.is_empty()
        && proof.remaining.get() != 0
        && super::program_has_intrinsic(program, |name, _| name.starts_with("__ku_http_route:"))
        && !super::program_uses_unproven_http_task_route(program, &factories)
}

struct Proof<'a> {
    program: &'a IrProgram,
    tasks: &'a TaskProgram,
    remaining: Cell<usize>,
    routes: Cell<usize>,
}

impl<'a> Proof<'a> {
    fn spend(&self) -> bool {
        let Some(left) = self.remaining.get().checked_sub(1) else {
            return false;
        };
        self.remaining.set(left);
        true
    }

    fn definition(&self, id: FunctionId) -> Option<&'a IrFunction> {
        self.find(&self.program.functions, |f| f.id == id)
    }

    fn definition_named(&self, name: &str) -> Option<&'a IrFunction> {
        self.find(&self.program.functions, |f| f.name == name)
    }

    fn find<T>(&self, values: &'a [T], matches: impl Fn(&T) -> bool) -> Option<&'a T> {
        for value in values {
            if !self.spend() {
                return None;
            }
            if matches(value) {
                return Some(value);
            }
        }
        None
    }

    // Unknown external layouts/callable signatures fail closed. A dynamic
    // object can contain public JSON, but cannot become a native response
    // without an explicitly rejected conversion below.
    fn no_response_input(&self, ty: &IrType, depth: usize) -> bool {
        if depth == 0 || !self.spend() {
            return false;
        }
        match ty {
            IrType::Int
            | IrType::Float
            | IrType::Bool
            | IrType::Str
            | IrType::Null
            | IrType::Void => true,
            IrType::Array(inner)
            | IrType::Result(inner)
            | IrType::Nullable(inner)
            | IrType::Cell(inner) => self.no_response_input(inner, depth - 1),
            IrType::Closure { params, ret, .. } => {
                params
                    .iter()
                    .all(|ty| self.no_response_input(ty, depth - 1))
                    && self.no_response_input(ret, depth - 1)
            }
            IrType::Named(name) if name == RESPONSE => false,
            IrType::Named(name)
                if matches!(
                    name.as_str(),
                    "__ku_http_request"
                        | "__ku_http_headers"
                        | "__ku_http_server"
                        | "__ku_pg_client"
                        | "__ku_pg_capture"
                        | "__ku_pg_result"
                        | "__ku_net_client"
                        | "__ku_bytes"
                        | "__ku_value"
                        | "__ku_object"
                        | "__ku_error_type"
                        | "__ku_time"
                        | "__ku_duration"
                        | "__ku_calendar_date"
                        | "__ku_calendar_parts"
                ) =>
            {
                true
            }
            IrType::Named(name) => {
                if let Some(enum_name) = name.strip_prefix("__ku_enum_type:") {
                    return self
                        .find(&self.program.layouts.enums, |l| l.name == enum_name)
                        .is_some_and(|layout| {
                            layout.variants.iter().all(|v| {
                                self.spend()
                                    && v.fields
                                        .iter()
                                        .all(|f| self.no_response_input(&f.ty, depth - 1))
                            })
                        });
                }
                self.find(&self.program.layouts.structs, |l| l.name == *name)
                    .is_some_and(|layout| {
                        layout
                            .fields
                            .iter()
                            .all(|f| self.no_response_input(&f.ty, depth - 1))
                    })
            }
            IrType::Function | IrType::Unknown => false,
        }
    }

    fn function(&self, f: &IrFunction) -> bool {
        self.spend()
            && f.params
                .iter()
                .all(|p| self.no_response_input(&p.ty, MAX_DEPTH))
            && f.captures
                .iter()
                .all(|(_, ty)| self.no_response_input(ty, MAX_DEPTH))
            && f.blocks.iter().all(|block| {
                block.instructions.iter().all(|inst| self.instruction(inst))
                    && self.terminator(&block.terminator)
            })
    }

    fn instruction(&self, inst: &IrInst) -> bool {
        if !self.spend() {
            return false;
        }
        match inst {
            IrInst::Temp { value, .. }
            | IrInst::Let { value, .. }
            | IrInst::Print(value)
            | IrInst::Expr(value)
            | IrInst::Fail(value)
            | IrInst::Panic(value)
            | IrInst::CellNew { init: value, .. }
            | IrInst::BindOk { result: value, .. }
            | IrInst::BindError { result: value, .. } => self.expression(value, MAX_DEPTH),
            IrInst::Store { target, value } => {
                self.lvalue(target) && self.expression(value, MAX_DEPTH)
            }
            IrInst::CellStore { cell, value } => {
                self.expression(cell, MAX_DEPTH) && self.expression(value, MAX_DEPTH)
            }
            IrInst::DefineClosure {
                function_id,
                captures,
                ..
            } => self.definition(*function_id).is_some_and(|target| {
                captures.len() == target.captures.len()
                    && captures
                        .iter()
                        .zip(&target.captures)
                        .all(|(name, (expected, ty))| {
                            name == expected && self.no_response_input(ty, MAX_DEPTH)
                        })
            }),
            IrInst::BeginTry { .. } | IrInst::EndTry | IrInst::CellRelease(_) => true,
            IrInst::Unsupported { .. } => false,
        }
    }

    fn lvalue(&self, value: &IrLValue) -> bool {
        match value {
            IrLValue::Local(_) => true,
            IrLValue::Field { target, name } => {
                !(name == "headers" && response(&target.ty)) && self.expression(target, MAX_DEPTH)
            }
            IrLValue::Index { target, index } => {
                self.expression(target, MAX_DEPTH) && self.expression(index, MAX_DEPTH)
            }
        }
    }

    fn terminator(&self, term: &IrTerminator) -> bool {
        if !self.spend() {
            return false;
        }
        match term {
            IrTerminator::Branch {
                condition: value, ..
            }
            | IrTerminator::ForEach {
                iterable: value, ..
            }
            | IrTerminator::ResultBranch { result: value, .. }
            | IrTerminator::JumpErr { result: value, .. }
            | IrTerminator::PropagateErr(value)
            | IrTerminator::Return(Some(value)) => self.expression(value, MAX_DEPTH),
            IrTerminator::Next
            | IrTerminator::Jump(_)
            | IrTerminator::Safepoint { .. }
            | IrTerminator::SyncGuard { .. }
            | IrTerminator::Return(None)
            | IrTerminator::Unreachable => true,
        }
    }

    fn expression(&self, expr: &IrExpr, depth: usize) -> bool {
        if depth == 0 || !self.spend() {
            return false;
        }
        let child = |e| self.expression(e, depth - 1);
        match &expr.kind {
            IrExprKind::Call { callee, args, kind } => {
                let closed = match kind {
                    IrCallKind::Direct(id) => self.definition(*id).is_some_and(|f| {
                        matches!(&callee.kind, IrExprKind::Local(name) if *name == f.name)
                            && args.len() == f.params.len()
                            && args.iter().zip(&f.params).all(|(a, p)| a.ty == p.ty)
                            && expr.ty == f.return_type
                    }),
                    IrCallKind::Intrinsic(name) => self.intrinsic(name, args, &expr.ty),
                    IrCallKind::Indirect => false,
                };
                closed && child(callee) && args.iter().all(child)
            }
            IrExprKind::MakeClosure {
                function_id,
                captures,
            } => self.definition(*function_id).is_some_and(|f| {
                captures.len() == f.captures.len()
                    && captures
                        .iter()
                        .zip(&f.captures)
                        .all(|((name, ty, _), (n, t))| {
                            name == n && ty == t && self.no_response_input(ty, MAX_DEPTH)
                        })
            }),
            // Even a literal empty headers map changes public semantics.
            IrExprKind::StructLiteral { name, fields } => {
                name != RESPONSE && !response(&expr.ty) && fields.iter().all(|(_, e)| child(e))
            }
            IrExprKind::Field { target, name } => {
                // Lowered readonly access uses headers_read, not this raw member.
                !(response(&target.ty) && name == "headers") && child(target)
            }
            IrExprKind::Borrow(e)
            | IrExprKind::Unary { expr: e, .. }
            | IrExprKind::TryUnwrap(e)
            | IrExprKind::CellLoad(e) => child(e),
            IrExprKind::Binary { left, right, .. } => child(left) && child(right),
            IrExprKind::Array(values) => values.iter().all(child),
            IrExprKind::Index { target, index } => child(target) && child(index),
            IrExprKind::Literal(_)
            | IrExprKind::Local(_)
            | IrExprKind::BorrowedParam(_)
            | IrExprKind::BorrowedTemp(_)
            | IrExprKind::Temp(_)
            | IrExprKind::CapturedCell(_) => true,
        }
    }

    fn route(&self, name: &str, args: &[IrExpr]) -> bool {
        let Some((method, abi)) = name
            .strip_prefix("__ku_http_route:")
            .and_then(|value| value.split_once(':'))
        else {
            return false;
        };
        if !matches!(
            method,
            "GET" | "POST" | "PUT" | "DELETE" | "PATCH" | "HEAD" | "OPTIONS"
        ) || !matches!(abi, "0:1" | "1:1")
            || args.len() != 3
        {
            return false;
        }
        let IrExprKind::MakeClosure { function_id, .. } = &args[2].kind else {
            return false;
        };
        let Some(setup) = self.definition(*function_id) else {
            return false;
        };
        let Some(task) = self.find(&self.tasks.functions, |f| f.name == setup.name) else {
            return false;
        };
        // is_handler indexes slots, so guard those indexes before using it.
        if task
            .parameters
            .iter()
            .any(|slot| slot.0 >= task.slots.len())
            || !super::task_http::is_handler(task)
        {
            return false;
        }
        let has_request = task.parameters.first().is_some_and(|slot| {
            matches!(&task.slots[slot.0].ty, TaskSlotType::Value { ty, borrowed: false }
                if crate::ir::task::http_request_type(ty))
        });
        let request_arity = usize::from(has_request);
        if abi != if has_request { "1:1" } else { "0:1" }
            || setup.params.len() != request_arity
            || setup.return_type != task.result
            || setup.captures.len() + request_arity != task.parameters.len()
            || setup
                .params
                .iter()
                .any(|p| !crate::ir::task::http_request_type(&p.ty))
            || setup.captures.iter().any(|(_, ty)| {
                !matches!(ty, IrType::Cell(inner) if matches!(inner.as_ref(),
                    IrType::Named(name) if name == "__ku_pg_client"))
            })
        {
            return false;
        }
        self.routes.set(self.routes.get() + 1);
        true
    }

    fn intrinsic(&self, name: &str, args: &[IrExpr], output: &IrType) -> bool {
        if name.starts_with("__ku_http_route:") {
            return self.route(name, args);
        }
        // No broad http./__ku_ prefix: new producers must be reviewed explicitly.
        if matches!(
            name,
            "http.text"
                | "http.html"
                | "http.empty"
                | "http.redirect"
                | "__ku_http_json_response"
                | "__ku_clone"
                | "__ku_clone_nullable"
                | "ok"
                | "err"
                | "__ku_optional_select"
                | "__ku_nullable_get"
                | "__ku_nullable_null"
                | "__ku_for_element"
                | "array.first"
                | "array.last"
                | "array.try_get"
                | "array.push"
                | "array.concat"
                | "__ku_array_push_reuse"
        ) {
            return true;
        }
        // All other accepted operations produce non-response values. This
        // also rejects a generic object conversion specialized to a response.
        if !self.no_response_input(output, MAX_DEPTH) {
            return false;
        }
        matches!(
            name,
            "http.server"
                | "http.service"
                | "http.statusText"
                | "__ku_http_listen"
                | "__ku_http_map_get"
                | "__ku_http_response_headers_read"
                | "__ku_http_response_public_value"
                | "__ku_http_json_status"
                | "__ku_http_constant_get"
                | "__ku_http_headers_get"
                | "__ku_http_code_object"
                | "__ku_http_status_object"
                | "len"
                | "str"
                | "int"
                | "float"
                | "bool"
                | "print"
                | "println"
                | "fail"
                | "string.len"
                | "string.byte_len"
                | "string.chars"
                | "string.split"
                | "string.lines"
                | "string.index_of"
                | "string.parse_int"
                | "string.parse_float"
                | "array.join"
                | "string.trim"
                | "string.lower"
                | "string.upper"
                | "string.contains"
                | "string.starts_with"
                | "string.ends_with"
                | "string.replace"
                | "string.slice"
                | "array.len"
                | "array.is_empty"
                | "object.get_or"
                | "json.parse"
                | "json.try_parse"
                | "json.decode"
                | "json.stringify"
                | "json.encode"
                | "kuvalue.as_int"
                | "kuvalue.as_str"
                | "kuvalue.take"
                | "config.env"
                | "config.env_file"
                | "config.yaml"
                | "fs.read"
                | "fs.try_read"
                | "fs.write"
                | "fs.try_write"
                | "fs.exists"
                | "fs.read_dir"
                | "time.now"
                | "time.instant"
                | "time.steady_millis"
                | "time.date"
                | "time.elapsed"
                | "time.unix"
                | "time.millis"
                | "time.from_unix"
                | "time.from_millis"
                | "time.is_leap"
                | "time.duration"
                | "time.add"
                | "time.sub"
                | "time.diff"
                | "time.compare"
                | "time.days_in_month"
                | "time.datetime"
                | "time.format"
                | "time.parse"
                | "time.parts"
                | "time.weekday"
                | "time.sleep"
                | "pg.client"
                | "pg_client.query"
                | "pg_client.query_one_typed"
                | "pg_client.close"
                | "pg_result.rows"
                | "pg_result.cols"
                | "pg_result.value"
                | "pg_result.value_int"
                | "pg_result.value_bool"
                | "pg_result.is_null"
                | "__ku_object"
                | "__ku_object_get"
                | "__ku_object_required_field"
                | "__ku_object_take_required"
                | "__ku_object_optional_field"
                | "__ku_object_optional_field_view"
                | "__ku_object_pattern_convert"
                | "__ku_value_get"
                | "__ku_value_index"
                | "__ku_value_optional_field"
                | "__ku_value_optional_field_view"
                | "__ku_nullable_is_null"
                | "__ku_error_make"
                | "__ku_error_field"
                | "__ku_enum_tag"
                | "__ku_calendar_field_int"
                | "__ku_calendar_field_str"
                | "__ku_drop_borrow_temp"
                | "__ku_loop_scope_cleanup"
                | "__ku_retire_foreach"
                | "__ku_string_concat_reuse"
        )
    }

    fn slot_input(&self, ty: &TaskSlotType) -> bool {
        match ty {
            TaskSlotType::Value { ty, .. } => self.no_response_input(ty, MAX_DEPTH),
            TaskSlotType::Task { result } => self.no_response_input(result, MAX_DEPTH),
            TaskSlotType::Callable { parameters, result } => {
                parameters
                    .iter()
                    .all(|ty| self.no_response_input(ty, MAX_DEPTH))
                    && self.no_response_input(result, MAX_DEPTH)
            }
        }
    }

    fn task(&self, task: &TaskFunction) -> bool {
        self.spend()
            && task.parameters.iter().all(|id| {
                task.slots
                    .get(id.0)
                    .is_some_and(|slot| self.slot_input(&slot.ty))
            })
            && task.states.iter().all(|state| {
                state.operations.iter().all(|op| self.task_op(task, op))
                    && self.task_terminator(&state.terminator)
            })
    }

    fn task_op(&self, task: &TaskFunction, op: &TaskOp) -> bool {
        if !self.spend() {
            return false;
        }
        match op {
            TaskOp::SyncCall {
                function,
                name,
                parameters,
                result,
                arguments,
                ..
            } => self.definition(*function).is_some_and(|f| {
                f.name == *name
                    && f.return_type == *result
                    && f.params.len() == parameters.len()
                    && arguments.len() == parameters.len()
                    && f.params
                        .iter()
                        .zip(parameters)
                        .all(|(p, ty)| self.spend() && p.ty == *ty)
            }),
            TaskOp::Start {
                function,
                arguments,
                ..
            } => self
                .find(&self.tasks.functions, |f| f.id == *function)
                .is_some_and(|f| arguments.len() == f.parameters.len()),
            TaskOp::InitCallable { function, .. } => self
                .find(&self.tasks.functions, |f| f.id == *function)
                .is_some(),
            TaskOp::HttpResponse { kind, .. } => *kind <= 3,
            // Today's record verifier excludes response fields. Keep that
            // invariant explicit here as well: future nested response support
            // must not silently turn a field projection into a header import.
            TaskOp::RecordMake { dst: slot, .. } | TaskOp::RecordField { src: slot, .. } => {
                task.slots.get(slot.0).is_some_and(|slot| {
                    matches!(&slot.ty, TaskSlotType::Value { ty, .. }
                        if self.no_response_input(ty, MAX_DEPTH))
                })
            }
            TaskOp::HttpMapGet { map, .. } => {
                matches!(map.as_str(), "params" | "query" | "headers")
            }
            TaskOp::EnumStringMove { .. }
            | TaskOp::Collection { .. }
            | TaskOp::FinallyEnter { .. }
            | TaskOp::FinallyLeave { .. }
            | TaskOp::FinallyUnwindBegin
            | TaskOp::FinallyUnwindEnd
            | TaskOp::ScopeExitBegin { .. }
            | TaskOp::ScopeExitEnd { .. }
            | TaskOp::ScopeEnter { .. }
            | TaskOp::Init { .. }
            | TaskOp::CloneCallable { .. }
            | TaskOp::ArrayMake { .. }
            | TaskOp::ArrayClone { .. }
            | TaskOp::ArrayLen { .. }
            | TaskOp::StringLen { .. }
            | TaskOp::StringContainsStep { .. }
            | TaskOp::StringClone { .. }
            | TaskOp::PrimitiveString { .. }
            | TaskOp::ArrayStore { .. }
            | TaskOp::TextSpan { .. }
            | TaskOp::StringConcat { .. }
            | TaskOp::ArrayRead { .. }
            | TaskOp::ArrayTryGet { .. }
            | TaskOp::ArrayTake { .. }
            | TaskOp::Bytes { .. }
            | TaskOp::Copy { .. }
            | TaskOp::Move { .. }
            | TaskOp::Unary { .. }
            | TaskOp::Binary { .. }
            | TaskOp::WrapOk { .. }
            | TaskOp::MakeError { .. }
            | TaskOp::WrapError { .. }
            | TaskOp::ErrorField { .. }
            | TaskOp::PgResult { .. }
            | TaskOp::JsonDecode { .. }
            | TaskOp::JsonValue { .. }
            | TaskOp::JsonObject { .. }
            | TaskOp::JsonEncodeObject { .. }
            | TaskOp::Read { .. }
            | TaskOp::CheckForLimit { .. }
            | TaskOp::Drop { .. }
            | TaskOp::DropIfInit { .. }
            | TaskOp::Print { .. } => true,
            // HttpHeaderSet, StartIndirect, and future operations need a new proof.
            _ => false,
        }
    }

    fn task_terminator(&self, term: &TaskTerminator) -> bool {
        if !self.spend() {
            return false;
        }
        match term {
            TaskTerminator::BlockingNet { operation, .. } => matches!(
                operation,
                TaskNetOperation::Connect
                    | TaskNetOperation::Read
                    | TaskNetOperation::Write
                    | TaskNetOperation::Close
            ),
            TaskTerminator::ScopeDrain { .. }
            | TaskTerminator::Jump { .. }
            | TaskTerminator::Branch { .. }
            | TaskTerminator::Suspend { .. }
            | TaskTerminator::Await { .. }
            | TaskTerminator::Timer { .. }
            | TaskTerminator::BlockingWrite { .. }
            | TaskTerminator::BlockingRead { .. }
            | TaskTerminator::BlockingReadDir { .. }
            | TaskTerminator::BlockingExists { .. }
            | TaskTerminator::PgQuery { .. }
            | TaskTerminator::TryResult { .. }
            | TaskTerminator::Complete { .. }
            | TaskTerminator::Exit { .. }
            | TaskTerminator::Terminate => true,
        }
    }
}

fn response(ty: &IrType) -> bool {
    matches!(ty, IrType::Named(name) if name == RESPONSE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ast::ParamMode,
        ir::{
            task::{SlotId, StateId, TaskFunctionId, TaskSlot, TaskState},
            BlockId, IrBlock, IrFieldLayout, IrLayoutTable, IrParam, IrStructLayout,
        },
    };

    fn literal() -> IrExpr {
        IrExpr {
            kind: IrExprKind::Literal("0".into()),
            ty: IrType::Int,
        }
    }

    fn call(name: &str, output: IrType) -> IrExpr {
        IrExpr {
            kind: IrExprKind::Call {
                callee: Box::new(IrExpr {
                    kind: IrExprKind::Local(name.into()),
                    ty: IrType::Function,
                }),
                args: vec![],
                kind: IrCallKind::Intrinsic(name.into()),
            },
            ty: output,
        }
    }

    fn fixture() -> (IrProgram, TaskProgram) {
        let result = IrType::Result(Box::new(IrType::Named(RESPONSE.into())));
        let closure = IrExpr {
            kind: IrExprKind::MakeClosure {
                function_id: FunctionId(1),
                captures: vec![],
            },
            ty: IrType::Closure {
                params: vec![],
                param_modes: vec![],
                ret: Box::new(result.clone()),
            },
        };
        let route = IrExpr {
            kind: IrExprKind::Call {
                callee: Box::new(literal()),
                args: vec![literal(), literal(), closure],
                kind: IrCallKind::Intrinsic("__ku_http_route:GET:0:1".into()),
            },
            ty: IrType::Null,
        };
        let main = IrFunction {
            id: FunctionId(0),
            name: "main".into(),
            params: vec![],
            return_type: IrType::Null,
            is_closure_body: false,
            captures: vec![],
            blocks: vec![IrBlock {
                id: BlockId(0),
                name: "entry".into(),
                instructions: vec![IrInst::Expr(route)],
                terminator: IrTerminator::Return(None),
            }],
        };
        let handler = IrFunction {
            id: FunctionId(1),
            name: "Ready".into(),
            params: vec![],
            return_type: result.clone(),
            is_closure_body: false,
            captures: vec![],
            blocks: vec![IrBlock {
                id: BlockId(0),
                name: "entry".into(),
                instructions: vec![],
                terminator: IrTerminator::Return(None),
            }],
        };
        (
            IrProgram {
                functions: vec![main, handler],
                layouts: IrLayoutTable {
                    structs: vec![],
                    enums: vec![],
                },
            },
            TaskProgram {
                functions: vec![TaskFunction {
                    id: TaskFunctionId(0),
                    name: "Ready".into(),
                    parameters: vec![],
                    entry: StateId(0),
                    result: result.clone(),
                    slots: vec![
                        TaskSlot {
                            ty: TaskSlotType::Value {
                                ty: IrType::Named(RESPONSE.into()),
                                borrowed: false,
                            },
                        },
                        TaskSlot {
                            ty: TaskSlotType::Value {
                                ty: result,
                                borrowed: false,
                            },
                        },
                    ],
                    states: vec![TaskState {
                        operations: vec![
                            TaskOp::HttpResponse {
                                dst: SlotId(0),
                                body: None,
                                status: None,
                                kind: 2,
                            },
                            TaskOp::WrapOk {
                                dst: SlotId(1),
                                src: SlotId(0),
                            },
                        ],
                        terminator: TaskTerminator::Complete { value: SlotId(1) },
                    }],
                }],
            },
        )
    }

    #[test]
    fn fixed_response_route_and_readonly_projection_qualify() {
        let (mut p, t) = fixture();
        assert!(proven(&p, &t));
        for name in [
            "__ku_http_response_headers_read",
            "__ku_http_response_public_value",
        ] {
            p.functions[0].blocks[0]
                .instructions
                .push(IrInst::Expr(call(name, IrType::Named("__ku_value".into()))));
        }
        assert!(proven(&p, &t));
    }

    #[test]
    fn lookup_comparisons_exhaust_the_shared_proof_budget() {
        let (p, t) = fixture();
        let proof = Proof {
            program: &p,
            tasks: &t,
            remaining: Cell::new(1),
            routes: Cell::new(0),
        };
        assert!(proof.definition(FunctionId(1)).is_none());
        assert_eq!(proof.remaining.get(), 0);
        assert!(!proof.function(&p.functions[0]));
        let proof = Proof {
            program: &p,
            tasks: &t,
            remaining: Cell::new(2),
            routes: Cell::new(0),
        };
        assert!(proof.definition(FunctionId(1)).is_some());
        assert_eq!(proof.remaining.get(), 0);
        // The same charged lookup backs Task/name/layout resolution.
        let proof = Proof {
            program: &p,
            tasks: &t,
            remaining: Cell::new(1),
            routes: Cell::new(0),
        };
        assert!(proof.definition_named("Ready").is_none());
        assert_eq!(proof.remaining.get(), 0);
    }

    #[test]
    fn input_width_and_expression_depth_fall_back_to_full() {
        let (mut p, t) = fixture();
        let mut deep = literal();
        for _ in 0..MAX_DEPTH {
            deep = IrExpr {
                ty: IrType::Int,
                kind: IrExprKind::Borrow(Box::new(deep)),
            };
        }
        p.functions[0].blocks[0]
            .instructions
            .push(IrInst::Expr(deep));
        assert!(!proven(&p, &t));
        p.functions[0].blocks[0].instructions.pop();
        while p.functions.len() <= 256 {
            let mut f = p.functions[1].clone();
            f.id = FunctionId(p.functions.len());
            f.name = format!("extra_{}", f.id.0);
            p.functions.push(f);
        }
        assert!(!proven(&p, &t));
    }

    #[test]
    fn empty_blocks_and_states_still_consume_work() {
        let (p, t) = fixture();
        let proof = Proof {
            program: &p,
            tasks: &t,
            remaining: Cell::new(1),
            routes: Cell::new(0),
        };
        assert!(!proof.function(&p.functions[1]));
        assert_eq!(proof.remaining.get(), 0);
        let proof = Proof {
            program: &p,
            tasks: &t,
            remaining: Cell::new(0),
            routes: Cell::new(0),
        };
        assert!(!proof.task_terminator(&TaskTerminator::Terminate));
        assert!(!proof.terminator(&IrTerminator::Return(None)));
    }

    #[test]
    fn imports_mutations_outbound_and_unknown_intrinsics_retain_storage() {
        for name in [
            "__ku_http_response_from_object_owned",
            "__ku_http_response_from_object_view",
            "__ku_http_response_from_value_owned",
            "__ku_http_response_from_value_view",
            "__ku_http_response_headers_prepare",
            "http.get",
            "http.post",
            "http.request",
            "http.client",
            "__ku_future_response",
            "http.future",
        ] {
            let (mut p, t) = fixture();
            p.functions[0].blocks[0]
                .instructions
                .push(IrInst::Expr(call(name, IrType::Null)));
            assert!(!proven(&p, &t), "{name}");
        }
    }

    #[test]
    fn error_binding_and_both_lvalue_projections_are_scanned() {
        let dangerous = call("__ku_http_response_headers_prepare", IrType::Int);
        let cases = [
            IrInst::BindError {
                name: "error".into(),
                result: dangerous.clone(),
            },
            IrInst::Store {
                target: IrLValue::Field {
                    target: dangerous.clone(),
                    name: "x".into(),
                },
                value: literal(),
            },
            IrInst::Store {
                target: IrLValue::Index {
                    target: dangerous.clone(),
                    index: literal(),
                },
                value: literal(),
            },
            IrInst::Store {
                target: IrLValue::Index {
                    target: literal(),
                    index: dangerous,
                },
                value: literal(),
            },
        ];
        for inst in cases {
            let (mut p, t) = fixture();
            p.functions[0].blocks[0].instructions.push(inst);
            assert!(!proven(&p, &t));
        }
    }

    #[test]
    fn response_parameters_and_captures_are_checked_through_containers() {
        let response = IrType::Named(RESPONSE.into());
        for ty in [
            response.clone(),
            IrType::Result(Box::new(response.clone())),
            IrType::Nullable(Box::new(response.clone())),
            IrType::Array(Box::new(response.clone())),
            IrType::Cell(Box::new(response.clone())),
            IrType::Closure {
                params: vec![],
                param_modes: vec![],
                ret: Box::new(response),
            },
        ] {
            let (mut p, t) = fixture();
            p.functions[0].params.push(IrParam {
                name: "external".into(),
                ty: ty.clone(),
                mode: ParamMode::Owned,
            });
            assert!(!proven(&p, &t));
            p.functions[0].params.clear();
            p.functions[0].captures.push(("external".into(), ty));
            assert!(!proven(&p, &t));
        }
    }

    #[test]
    fn nested_record_and_enum_imports_retain_storage() {
        let (mut p, t) = fixture();
        let field = IrFieldLayout {
            name: "payload".into(),
            ty: IrType::Named(RESPONSE.into()),
            offset: 0,
            is_async_callable: false,
        };
        p.layouts.structs.push(IrStructLayout {
            name: "Box".into(),
            fields: vec![field.clone()],
        });
        p.layouts.enums.push(crate::ir::IrEnumLayout {
            name: "Choice".into(),
            variants: vec![crate::ir::IrVariantLayout {
                name: "Some".into(),
                tag: 0,
                fields: vec![field],
            }],
        });
        for name in ["Box", "__ku_enum_type:Choice", "UnknownExternal"] {
            p.functions[0].params = vec![IrParam {
                name: "external".into(),
                ty: IrType::Named(name.into()),
                mode: ParamMode::Owned,
            }];
            assert!(!proven(&p, &t), "{name}");
        }
    }

    #[test]
    fn dynamic_unknown_and_unpaired_routes_retain_storage() {
        for name in [
            "__ku_http_route:GET:0:0",
            "__ku_http_route:GET:0:3",
            "__ku_http_route:GET:0:4",
            "__ku_http_route:GET:0:5",
            "__ku_http_route:GET:0:6",
            "__ku_http_route:GET:2:1",
        ] {
            let (mut p, t) = fixture();
            let IrInst::Expr(IrExpr {
                kind: IrExprKind::Call { kind, .. },
                ..
            }) = &mut p.functions[0].blocks[0].instructions[0]
            else {
                unreachable!()
            };
            *kind = IrCallKind::Intrinsic(name.into());
            assert!(!proven(&p, &t), "{name}");
        }
        let (mut p, mut t) = fixture();
        t.functions[0].name = "Different".into();
        assert!(!proven(&p, &t));
        t.functions[0].name = "Ready".into();
        let IrInst::Expr(IrExpr {
            kind: IrExprKind::Call { args, .. },
            ..
        }) = &mut p.functions[0].blocks[0].instructions[0]
        else {
            unreachable!()
        };
        args[2].kind = IrExprKind::Local("indirect".into());
        assert!(!proven(&p, &t));
    }

    #[test]
    fn malformed_parameter_index_fails_closed_without_panicking() {
        let (p, mut t) = fixture();
        t.functions[0].parameters.push(SlotId(999));
        assert!(!proven(&p, &t));
    }

    #[test]
    fn compact_requires_a_route_and_factory_seen_by_the_actual_emitter() {
        let (p, t) = fixture();
        let IrInst::Expr(route) = &p.functions[0].blocks[0].instructions[0] else {
            unreachable!()
        };
        let hidden = [
            IrInst::BindError {
                name: "error".into(),
                result: route.clone(),
            },
            IrInst::Store {
                target: IrLValue::Field {
                    target: route.clone(),
                    name: "member".into(),
                },
                value: literal(),
            },
            IrInst::Store {
                target: IrLValue::Index {
                    target: literal(),
                    index: route.clone(),
                },
                value: literal(),
            },
        ];
        for inst in hidden {
            let mut hidden_only = p.clone();
            hidden_only.functions[0].blocks[0].instructions = vec![inst.clone()];
            assert!(!proven(&hidden_only, &t));
            // Closure bodies do not need thunks, but the existing emitter
            // must still observe an ordinary route before dispatch is removed.
            hidden_only.functions[1].is_closure_body = true;
            assert!(!proven(&hidden_only, &t));

            // A visible registration of this same factory supplies both
            // emission prerequisites; the complete proof still scans the
            // hidden expression instead of rejecting all such syntax.
            let mut visible_too = p.clone();
            visible_too.functions[0].blocks[0].instructions.push(inst);
            assert!(proven(&visible_too, &t));
        }
    }

    #[test]
    fn hidden_second_route_cannot_invent_an_unemitted_top_level_factory() {
        let (mut p, mut t) = fixture();
        let mut second_setup = p.functions[1].clone();
        second_setup.id = FunctionId(2);
        second_setup.name = "Second".into();
        p.functions.push(second_setup);
        let mut second_task = t.functions[0].clone();
        second_task.id = TaskFunctionId(1);
        second_task.name = "Second".into();
        t.functions.push(second_task);
        let IrInst::Expr(mut hidden_route) = p.functions[0].blocks[0].instructions[0].clone()
        else {
            unreachable!()
        };
        let IrExprKind::Call { args, .. } = &mut hidden_route.kind else {
            unreachable!()
        };
        let IrExprKind::MakeClosure { function_id, .. } = &mut args[2].kind else {
            unreachable!()
        };
        *function_id = FunctionId(2);
        p.functions[0].blocks[0]
            .instructions
            .push(IrInst::BindError {
                name: "error".into(),
                result: hidden_route,
            });
        assert!(!proven(&p, &t));
        // Lifted bodies have a directly emitted invoke symbol, so this
        // arrangement has a real factory and is safe for the same scanner.
        p.functions[2].is_closure_body = true;
        assert!(proven(&p, &t));
    }

    #[test]
    fn record_operations_reject_nested_response_storage_explicitly() {
        for leaf in [IrType::Named(RESPONSE.into()), IrType::Int] {
            for nullable in [false, true] {
                let (mut p, mut t) = fixture();
                p.layouts.structs.push(IrStructLayout {
                    name: "Nested".into(),
                    fields: vec![IrFieldLayout {
                        name: "payload".into(),
                        ty: leaf.clone(),
                        offset: 0,
                        is_async_callable: false,
                    }],
                });
                p.layouts.structs.push(IrStructLayout {
                    name: "Outer".into(),
                    fields: vec![IrFieldLayout {
                        name: "nested".into(),
                        ty: IrType::Named("Nested".into()),
                        offset: 0,
                        is_async_callable: false,
                    }],
                });
                let record = IrType::Named("Outer".into());
                t.functions[0].slots.push(TaskSlot {
                    ty: TaskSlotType::Value {
                        ty: if nullable {
                            IrType::Nullable(Box::new(record))
                        } else {
                            record
                        },
                        borrowed: false,
                    },
                });
                for op in [
                    TaskOp::RecordMake {
                        dst: SlotId(2),
                        elements: vec![],
                    },
                    TaskOp::RecordField {
                        dst: SlotId(0),
                        src: SlotId(2),
                        path: vec![("nested".into(), false), ("payload".into(), false)],
                        take: false,
                    },
                ] {
                    let mut operations = t.clone();
                    operations.functions[0].states[0].operations.push(op);
                    assert_eq!(proven(&p, &operations), leaf == IrType::Int);
                }
            }
        }
    }

    #[test]
    fn task_mutation_indirect_start_and_outbound_transport_retain_storage() {
        for op in [
            TaskOp::HttpHeaderSet {
                response: SlotId(0),
                key: SlotId(0),
                value: SlotId(0),
            },
            TaskOp::StartIndirect {
                dst: SlotId(0),
                callee: SlotId(0),
                arguments: vec![],
            },
        ] {
            let (p, mut t) = fixture();
            t.functions[0].states[0].operations.push(op);
            assert!(!proven(&p, &t));
        }
        for operation in [
            TaskNetOperation::HttpGet,
            TaskNetOperation::HttpPost,
            TaskNetOperation::HttpRequest,
            TaskNetOperation::HttpRequestObject,
        ] {
            let (p, mut t) = fixture();
            t.functions[0].states[0].terminator = TaskTerminator::BlockingNet {
                operation,
                inputs: [None; 9],
                dst: SlotId(0),
                ready: StateId(0),
                cleanup: StateId(0),
            };
            assert!(!proven(&p, &t));
        }
    }

    #[test]
    fn direct_header_store_and_raw_response_literal_retain_storage() {
        let response_value = IrExpr {
            kind: IrExprKind::Local("r".into()),
            ty: IrType::Named(RESPONSE.into()),
        };
        let (mut p, t) = fixture();
        p.functions[0].blocks[0].instructions.push(IrInst::Store {
            target: IrLValue::Field {
                target: response_value,
                name: "headers".into(),
            },
            value: literal(),
        });
        assert!(!proven(&p, &t));
        p.functions[0].blocks[0].instructions.pop();
        p.functions[0].blocks[0]
            .instructions
            .push(IrInst::Expr(IrExpr {
                kind: IrExprKind::StructLiteral {
                    name: RESPONSE.into(),
                    fields: vec![],
                },
                ty: IrType::Named(RESPONSE.into()),
            }));
        assert!(!proven(&p, &t));
    }

    #[test]
    fn missing_and_indirect_sync_calls_retain_storage() {
        for kind in [IrCallKind::Direct(FunctionId(999)), IrCallKind::Indirect] {
            let (mut p, t) = fixture();
            let mut value = call("unknown", IrType::Null);
            if let IrExprKind::Call { kind: actual, .. } = &mut value.kind {
                *actual = kind;
            }
            p.functions[0].blocks[0]
                .instructions
                .push(IrInst::Expr(value));
            assert!(!proven(&p, &t));
        }
    }

    fn lowered_source(source: &str) -> (IrProgram, crate::ir::task_lower::NativeTaskProgram) {
        let mut ast = crate::parser::Parser::new(crate::lexer::Lexer::new(source).lex().unwrap())
            .parse_program()
            .unwrap();
        ast.items
            .retain(|item| !matches!(item, crate::ast::Item::Import(_)));
        for name in ["std:http", "std:json", "std:string", "std:fs", "std:time"] {
            ast.items.insert(
                0,
                crate::ast::Item::Module(crate::ast::ModuleDecl {
                    name: name.into(),
                    span: Default::default(),
                }),
            );
        }
        let fields = crate::checker::Checker::new()
            .check_with_native_fields(&ast)
            .unwrap();
        let (ir, bindings) = crate::ir::lower_mixed_http_setup_with_fields(&ast, fields).unwrap();
        let ir = crate::ir::optimize_program(&ir);
        let native =
            crate::ir::task_lower::lower_bound_service_handlers_with_sync(&ast, &bindings, &ir)
                .unwrap();
        (ir, native)
    }

    #[test]
    fn source_entry_specializes_but_public_raw_entry_stays_full() {
        let (ir, native) = lowered_source(
            r#"
async fn Ready():HttpResponse! { return ok(http.text("ok")) }
fn main() { app=http.server(); app.get("/",Ready); app.listen("127.0.0.1:8080") }
"#,
        );
        assert!(proven(&ir, &native.tasks));
        let options = super::super::CBackendOptions::default();
        let compact =
            super::super::generate_mixed_http_task_c_source(&ir, &native, &options).unwrap();
        assert!(compact.contains("#define KU_HTTP_RESPONSE_HAS_HEADER_MAP 0"));
        let raw = super::super::generate_mixed_http_c_source(&ir, &native.tasks, &options).unwrap();
        assert!(raw.contains("#define KU_HTTP_RESPONSE_HAS_HEADER_MAP 1"));
    }

    #[test]
    fn source_owned_await_readonly_and_error_paths_keep_compact_storage() {
        let (ir, native) = lowered_source(include_str!(
            "../../tests/fixtures/http_response_storage_owned_await.ku"
        ));
        assert!(
            proven(&ir, &native.tasks),
            "owned/readonly source must satisfy the closed proof"
        );
        let options = super::super::CBackendOptions::default();
        let compact =
            super::super::generate_mixed_http_task_c_source(&ir, &native, &options).unwrap();
        let raw = super::super::generate_mixed_http_c_source(&ir, &native.tasks, &options).unwrap();
        assert!(compact.contains("#define KU_HTTP_RESPONSE_HAS_HEADER_MAP 0"));
        assert!(raw.contains("#define KU_HTTP_RESPONSE_HAS_HEADER_MAP 1"));
        // Optional local-validation export uses the same source entry as CLI.
        // It does not change emitted C or run a service inside this unit test.
        if let Some(directory) = std::env::var_os("KU_TEST_RESPONSE_STORAGE_EMIT_DIR") {
            let directory = std::path::PathBuf::from(directory);
            assert!(directory.is_absolute() && directory.is_dir());
            std::fs::write(directory.join("compact-owned-await.c"), compact).unwrap();
            std::fs::write(directory.join("raw-owned-await.c"), raw).unwrap();
        }
    }

    #[test]
    fn source_header_mutation_retains_full_representation() {
        let (ir, native) = lowered_source(
            r#"
async fn Ready():HttpResponse! { r=http.text("ok"); r.headers["x-test"]="present"; return ok(r) }
fn main() { app=http.server(); app.get("/",Ready); app.listen("127.0.0.1:8080") }
"#,
        );
        assert!(!proven(&ir, &native.tasks));
        let full = super::super::generate_mixed_http_task_c_source(
            &ir,
            &native,
            &super::super::CBackendOptions::default(),
        )
        .unwrap();
        assert!(full.contains("#define KU_HTTP_RESPONSE_HAS_HEADER_MAP 1"));
    }
}
