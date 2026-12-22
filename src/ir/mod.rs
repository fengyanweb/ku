use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    fmt,
    rc::Rc,
};

use crate::{
    ast::{
        is_pure_append_argument, AssignTarget, BinaryOp, EnumDecl, Expr, ExprKind, Item, Literal,
        MatchArm, MatchPattern, ParamMode, Program, Stmt, StructDecl, TypeName, UnaryOp,
    },
    error::{KuError, KuResult},
    span::Span,
    stdlib::metadata::{self, ArgRule, Signature, TypePattern},
};

mod borrow;
#[cfg(test)]
mod borrow_roots;
mod budget;
pub(crate) mod input;
use budget::{LowerBudget, LowerLimits};

// Reserve before constructing an instruction payload, including synthetic ones.
macro_rules! emit_ir_instruction {
    ($lower:expr, $instruction:expr) => {{
        $lower.admit_instruction()?;
        let instruction = $instruction;
        $lower.record_scope_owner(&instruction);
        $lower.current.instructions.push(instruction);
    }};
}
mod monomorph;
mod nullable;
mod object_pattern;
mod optional_field;
/// Internal typed frame IR. This does not open the CLI's native async boundary.
pub mod task;
/// Experimental bounded source Task lowering, distinct from synchronous IR.
pub mod task_lower;
pub(crate) mod union;
pub use borrow::verify_borrow_contract;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrProgram {
    pub functions: Vec<IrFunction>,
    pub layouts: IrLayoutTable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrFunction {
    pub id: FunctionId,
    pub name: String,
    pub params: Vec<IrParam>,
    pub return_type: IrType,
    pub blocks: Vec<IrBlock>,
    /// True for lifted closure-body functions (Stage 6a). Their C signature
    /// carries a leading `void* __env` and they are invoked directly through a
    /// `KuClosure` `invoke` slot; top-level functions (false) are reached via a
    /// generated `__thunk` adapter instead.
    pub is_closure_body: bool,
    /// Stage 6b: the cells this closure body captures, in the same (sorted)
    /// order the enclosing `MakeClosure` passes them to `ku_env_{id}_new`. Each
    /// entry's type is `Cell(payload)`. Empty for top-level functions and for
    /// non-capturing closure bodies (Stage 6a).
    pub captures: Vec<(String, IrType)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FunctionId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockId(pub usize);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TempId(pub usize);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrLayoutTable {
    pub structs: Vec<IrStructLayout>,
    pub enums: Vec<IrEnumLayout>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrStructLayout {
    pub name: String,
    pub fields: Vec<IrFieldLayout>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrEnumLayout {
    pub name: String,
    pub variants: Vec<IrVariantLayout>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrVariantLayout {
    pub name: String,
    pub tag: usize,
    pub fields: Vec<IrFieldLayout>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrFieldLayout {
    pub name: String,
    pub ty: IrType,
    pub offset: usize,
    /// Async and synchronous function declarations share the closure shape in
    /// `IrType` but require distinct calling conventions.
    pub is_async_callable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrParam {
    pub name: String,
    pub ty: IrType,
    pub mode: ParamMode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrBlock {
    pub id: BlockId,
    pub name: String,
    pub instructions: Vec<IrInst>,
    pub terminator: IrTerminator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrInst {
    Temp {
        id: TempId,
        ty: IrType,
        value: IrExpr,
    },
    BindOk {
        id: TempId,
        ty: IrType,
        result: IrExpr,
    },
    Let {
        name: String,
        ty: IrType,
        value: IrExpr,
    },
    Store {
        target: IrLValue,
        value: IrExpr,
    },
    Print(IrExpr),
    Expr(IrExpr),
    Fail(IrExpr),
    Panic(IrExpr),
    BeginTry {
        catch_block: Option<BlockId>,
        finally_block: Option<BlockId>,
        after_block: BlockId,
    },
    EndTry,
    BindError {
        name: String,
        result: IrExpr,
    },
    DefineClosure {
        name: String,
        function_id: FunctionId,
        captures: Vec<String>,
    },
    /// Stage 6b: box a captured Copy local into a heap `KuCell` (rc=1). `ty` is
    /// the payload type (Int/Float/Bool/Null); the local's IR type becomes
    /// `Cell(ty)`.
    CellNew {
        name: String,
        ty: IrType,
        init: IrExpr,
    },
    /// Stage 6b: write through a cell pointer (`cell->value = value`). `cell`
    /// evaluates to a `KuCell*` (a `Local` cell or a `CapturedCell`).
    CellStore {
        cell: IrExpr,
        value: IrExpr,
    },
    /// Stage 6b: release the outer scope's reference to a boxed local's cell.
    CellRelease(String),
    Unsupported {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrTerminator {
    Next,
    Jump(BlockId),
    Branch {
        condition: IrExpr,
        then_block: BlockId,
        else_block: BlockId,
    },
    ForEach {
        name: String,
        iterable: IrExpr,
        body_block: BlockId,
        after_block: BlockId,
    },
    ResultBranch {
        result: IrExpr,
        ok_block: BlockId,
        err_block: BlockId,
    },
    JumpErr {
        result: IrExpr,
        target: BlockId,
    },
    PropagateErr(IrExpr),
    /// Cooperative native-handler cancellation branch. The backend only polls a
    /// thread-local deadline and chooses one edge; the explicit timeout edge is
    /// lowered through `return_terminator`, so every enclosing `finally` keeps
    /// its normal structured-control-flow semantics.
    Safepoint {
        continue_block: BlockId,
        timeout_block: BlockId,
    },
    /// Consume a synchronous native return signal before using a fresh result.
    /// C routes ordinary fatal errors to its structural owner epilogue; only an
    /// already-selected cleanup abort takes the explicit cleanup edge. LLVM
    /// preserves this CFG but does not implement the C-only signal guarantee.
    SyncGuard {
        continue_block: BlockId,
        cleanup_block: BlockId,
    },
    Return(Option<IrExpr>),
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrLValue {
    Local(String),
    Index { target: IrExpr, index: IrExpr },
    Field { target: IrExpr, name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrExpr {
    pub kind: IrExprKind,
    pub ty: IrType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrExprKind {
    Literal(String),
    Local(String),
    /// A synchronous read of a non-owning parameter. This is never a move place.
    BorrowedParam(String),
    /// A shallow projected temporary whose owner remains outside this frame.
    BorrowedTemp(TempId),
    /// An argument passed to a View parameter. The operand remains caller-owned.
    Borrow(Box<IrExpr>),
    Temp(TempId),
    StructLiteral {
        name: String,
        fields: Vec<(String, IrExpr)>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<IrExpr>,
    },
    Binary {
        left: Box<IrExpr>,
        op: BinaryOp,
        right: Box<IrExpr>,
    },
    Call {
        callee: Box<IrExpr>,
        args: Vec<IrExpr>,
        kind: IrCallKind,
    },
    Array(Vec<IrExpr>),
    Index {
        target: Box<IrExpr>,
        index: Box<IrExpr>,
    },
    Field {
        target: Box<IrExpr>,
        name: String,
    },
    TryUnwrap(Box<IrExpr>),
    /// A closure value (Stage 6a): a function pointer paired with an env. In 6a
    /// `captures` is always empty and the env is NULL at runtime. `function_id`
    /// points either at a lifted closure body or at a top-level function (reached
    /// through a `__thunk`). Each captured cell records whether its pointer comes
    /// from a local cell variable or the current closure body's enclosing env;
    /// nested closures must not emit a nonexistent bare local for the latter.
    MakeClosure {
        function_id: FunctionId,
        captures: Vec<(String, IrType, IrCaptureSource)>,
    },
    /// Stage 6b: read a cell's payload (`cell->value`). The inner expr evaluates
    /// to a `KuCell*`; the result type is the payload type.
    CellLoad(Box<IrExpr>),
    /// Stage 6b: inside a closure body, the captured cell pointer for `name`
    /// (resolves to `__e->{name}`). Its type is `Cell(payload)`.
    CapturedCell(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrCaptureSource {
    Local,
    EnclosingEnvironment,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrCallKind {
    Direct(FunctionId),
    Intrinsic(String),
    Indirect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrType {
    Int,
    Float,
    Bool,
    Str,
    Null,
    Array(Box<IrType>),
    Result(Box<IrType>),
    /// A flat null tag and one typed payload. Existing non-null ABIs stay unchanged.
    Nullable(Box<IrType>),
    Named(String),
    Function,
    Closure {
        params: Vec<IrType>,
        param_modes: Vec<ParamMode>,
        ret: Box<IrType>,
    },
    /// Stage 6b: a heap-boxed Copy local shared with the closures that capture
    /// it. Backend type is `KuCell_{suffix}*`.
    Cell(Box<IrType>),
    Unknown,
    Void,
}

#[derive(Debug, Clone)]
struct FunctionSig {
    id: FunctionId,
    params: Vec<IrType>,
    param_modes: Vec<ParamMode>,
    returns: IrType,
}

/// Whether an expression names a place (variable/field/index/cell) rather than a
/// fresh owned rvalue (a literal, call, or arithmetic result). A place is still owned
/// by its binding, so it must not be materialized/moved when only borrowed.
fn ir_expr_is_place(expr: &IrExpr) -> bool {
    matches!(&expr.kind, IrExprKind::Call { kind: IrCallKind::Intrinsic(name), .. } if name == "__ku_nullable_get")
        || matches!(
            expr.kind,
            IrExprKind::Local(_)
                | IrExprKind::Temp(_)
                | IrExprKind::Field { .. }
                | IrExprKind::Index { .. }
                | IrExprKind::CapturedCell(_)
                | IrExprKind::CellLoad(_)
        )
}

/// A fresh root created while evaluating this call must outlive its borrowed
/// projection, but not an argument evaluation that exits through `?`.
fn borrow_temporary_owner<'a>(
    expr: &'a IrExpr,
    first_argument_temp: usize,
    index_roots: &'a HashMap<TempId, Option<IrExpr>>,
) -> Option<&'a IrExpr> {
    let mut owner = expr;
    while let IrExprKind::Field { target, .. } | IrExprKind::Index { target, .. } = &owner.kind {
        owner = target;
    }
    // A materialized array lookup copies a header, not the element's ownership.
    // Its source may be an earlier argument or an outer call's temporary.
    if let IrExprKind::Temp(id) = owner.kind {
        if let Some(root) = index_roots.get(&id) {
            owner = root.as_ref()?;
        }
    }
    match owner.kind {
        IrExprKind::Temp(id) if id.0 >= first_argument_temp && ir_type_is_owned(&owner.ty) => {
            Some(owner)
        }
        _ => None,
    }
}

/// Read-only provenance follows transparent projections, never an owning call
/// result (including an explicit clone).
pub(crate) fn ir_expr_is_borrowed(expr: &IrExpr) -> bool {
    match &expr.kind {
        IrExprKind::BorrowedParam(_) | IrExprKind::BorrowedTemp(_) | IrExprKind::Borrow(_) => true,
        IrExprKind::Field { target, .. } | IrExprKind::Index { target, .. } => {
            ir_expr_is_borrowed(target)
        }
        IrExprKind::Call {
            kind: IrCallKind::Intrinsic(name),
            args,
            ..
        } if name == "__ku_nullable_get" => args.first().is_some_and(ir_expr_is_borrowed),
        IrExprKind::Call {
            kind: IrCallKind::Intrinsic(name),
            args,
            ..
        } if name == "__ku_optional_select" => args.get(1).is_some_and(ir_expr_is_borrowed),
        IrExprKind::Call {
            kind: IrCallKind::Intrinsic(name),
            args,
            ..
        } if matches!(
            name.as_str(),
            "__ku_object_optional_field_view" | "__ku_value_optional_field_view"
        ) =>
        {
            args.first().is_some_and(ir_expr_is_borrowed)
        }
        _ => false,
    }
}

/// Whether a value of this type owns heap memory and therefore needs a clone/drop
/// (rather than being a trivially-copyable Copy value). Matches the set of types
/// `c_clone_expr` / `c_drop_value` know how to handle in the backend.
fn ir_type_is_owned(ty: &IrType) -> bool {
    match ty {
        IrType::Str | IrType::Array(_) | IrType::Result(_) | IrType::Closure { .. } => true,
        IrType::Nullable(inner) => ir_type_is_owned(inner),
        // Native Time/Duration are tagged, by-value pairs, distinct from
        // dynamic objects and carrying no heap ownership.
        IrType::Named(name) => name != TIME_TYPE && name != DURATION_TYPE && !union::copy_sum(ty),
        _ => false,
    }
}

pub fn lower_program(program: &Program) -> KuResult<IrProgram> {
    lower_program_with_budget(
        program,
        Rc::new(RefCell::new(LowerBudget::new(LowerLimits::default()))),
    )
}

/// A checked service-local async declaration, tied to its ordinary closure
/// identity and existing typed capture cells. No second free-variable analysis
/// or public reference type is introduced for native HTTP.
#[derive(Debug, Clone)]
pub struct MixedAsyncHandler {
    pub declaration: crate::ast::FnDecl,
    pub captures: Vec<(String, String, IrType)>,
}

pub fn lower_mixed_http_setup(program: &Program) -> KuResult<(IrProgram, Vec<MixedAsyncHandler>)> {
    lower_mixed_http_setup_with_fields(program, Default::default())
}

pub(crate) fn lower_mixed_http_setup_with_fields(
    program: &Program,
    fields: crate::checker::NativeFieldFacts,
) -> KuResult<(IrProgram, Vec<MixedAsyncHandler>)> {
    let handlers = Rc::new(RefCell::new(Vec::new()));
    let lowered = lower_program_mode(
        program,
        Rc::new(RefCell::new(LowerBudget::new(LowerLimits::default()))),
        Some(handlers.clone()),
        Rc::new(fields),
    )?;
    let handlers = std::mem::take(&mut *handlers.borrow_mut());
    if handlers.is_empty() {
        // The mixed path may erase only real async HTTP declarations. Without
        // one, retain the ordinary lowering contract, including async function
        // types in otherwise synchronous signatures and layouts.
        crate::ast::reject_compiled_async(
            program,
            "async/await is not supported by IR/native lowering yet",
        )?;
    }
    Ok((lowered, handlers))
}

fn async_signature_placeholder(span: Span) -> Vec<Stmt> {
    vec![Stmt::Fail {
        value: Expr::new(
            ExprKind::Literal(Literal::String(
                "async HTTP handlers must be registered with app.get/post/put/del".into(),
            )),
            span,
        ),
        span,
    }]
}

pub(crate) fn lower_sync_with_fields(
    program: &Program,
    fields: crate::checker::NativeFieldFacts,
) -> KuResult<IrProgram> {
    lower_program_mode(
        program,
        Rc::new(RefCell::new(LowerBudget::new(LowerLimits::default()))),
        None,
        Rc::new(fields),
    )
}

fn lower_program_with_budget(
    program: &Program,
    budget: Rc<RefCell<LowerBudget>>,
) -> KuResult<IrProgram> {
    lower_program_mode(program, budget, None, Default::default())
}

fn lower_program_mode(
    program: &Program,
    budget: Rc<RefCell<LowerBudget>>,
    mixed_async: Option<Rc<RefCell<Vec<MixedAsyncHandler>>>>,
    fields: Rc<crate::checker::NativeFieldFacts>,
) -> KuResult<IrProgram> {
    if mixed_async.is_none() {
        crate::ast::reject_compiled_async(
            program,
            "async/await is not supported by IR/native lowering yet",
        )?;
    }
    let mut fields = fields;
    let specialized = monomorph::specialize_with_fields(program, Some(&mut fields))?;
    let program = specialized.as_ref().unwrap_or(program);
    let mut layouts = lower_layouts(program);
    let mut signatures = HashMap::new();
    let mut next_function_id = 0;
    for item in &program.items {
        if let Item::Function(function) = item {
            let id = FunctionId(next_function_id);
            next_function_id += 1;
            signatures.insert(
                function.name.clone(),
                FunctionSig {
                    id,
                    param_modes: function.params.iter().map(|p| p.mode).collect(),
                    params: function
                        .params
                        .iter()
                        .map(|p| lower_optional_type(&p.ty, &layouts))
                        .collect(),
                    returns: function
                        .return_type
                        .as_ref()
                        .map(|ty| lower_type(ty, &layouts))
                        .unwrap_or(IrType::Void),
                },
            );
        }
    }

    // Seed the shared FunctionId allocator past the top-level function ids so
    // lifted closure bodies get fresh, globally-unique ids.
    let next_function_id = Rc::new(Cell::new(next_function_id));
    let lifted_functions = Rc::new(RefCell::new(Vec::new()));

    // Stage 8e: infer the return type of a top-level function declared without a
    // `: T` annotation from the body's `return <value>` — the same body-based
    // inference closures already use. Without this, an unannotated function
    // lowered with a `void` return type, so referencing it as a value (e.g. a
    // named HTTP route handler `app.get("/x", handler)`) produced a
    // `Closure { ret: void }` the C backend cannot emit. The checker already
    // infers unannotated returns, so this keeps native == checker (rule 8).
    //
    // Lower each unannotated body in a throwaway probe (Unknown seed,
    // like a closure literal, so `try`/`finally` return slots are still created)
    // and the first concrete `return` type is recovered. Non-resource probe
    // failures and value-less bodies retain the previous `void` fallback.
    // Resource refusal is sticky and aborts before real lowering repeats it.
    // A forward reference can still have the provisional void ABI. Observe
    // such uses in the original probe, including through aliases and lifted
    // bodies. Only re-probe dependents of pending declarations. Edges
    // use dense top-level FunctionIds, never lifted ids or names alone.
    let declarations: Vec<_> = program
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Function(f) => Some(f),
            _ => None,
        })
        .collect();
    // Postorder handles forward references without repeatedly probing a
    // whole chain. In recursive components a caller may already be resolved
    // when a callee gets its first concrete return ABI. Revisit only those
    // callers on changes, using the same lowering budget as the initial pass.
    let mut callers = vec![Vec::new(); declarations.len()];
    let mut revisions = vec![0usize; declarations.len()];
    let mut work: Vec<_> = (0..declarations.len()).rev().collect();
    let mut visiting = vec![false; declarations.len()];
    let mut resolved: Vec<_> = declarations
        .iter()
        .map(|f| f.return_type.is_some())
        .collect();
    while let Some(index) = work.pop() {
        if resolved[index] {
            continue;
        }
        let function = declarations[index];
        let mut pending = Vec::new();
        let saved_id = next_function_id.get();
        let inferred = {
            let throwaway_lifted: Rc<RefCell<Vec<IrFunction>>> = Rc::new(RefCell::new(Vec::new()));
            let mut probe = FunctionLowerer::new(
                &signatures,
                &layouts,
                IrType::Unknown,
                next_function_id.clone(),
                throwaway_lifted,
                budget.clone(),
                function.span,
            )?;
            // Probe-only nested handlers must not escape into real lowering.
            probe.mixed_async = mixed_async.as_ref().map(|_| Rc::default());
            if !visiting[index] {
                probe.pending_signatures = Some(Rc::default());
            }
            probe.inferred_closure_returns = Some(Vec::new());
            probe.native_fields = fields.clone();
            if let Some(sig) = signatures.get(&function.name) {
                budget
                    .borrow_mut()
                    .spend(function.params.len(), function.span)?;
                for (param, ty) in function.params.iter().zip(sig.params.iter()) {
                    probe.locals.insert(param.name.clone(), ty.clone());
                }
            }
            let probe_result = probe.lower_block_body("entry", &function.body, &function.params);
            // Inference may retain its old unsupported-type fallback, but must
            // never swallow a resource refusal and repeat expensive lowering.
            budget.borrow().check()?;
            if let Some(dependencies) = &probe.pending_signatures {
                pending = dependencies.take();
            }
            if probe_result.is_ok() {
                // Fold the body's `return <value>` types the way the checker's
                // merge_return_types does: `null` is the identity element, so a
                // body that returns `null` on one path and a concrete type on
                // another has the concrete type -- taking the first return
                // instead would infer `null` where the checker says `int`. Only
                // an all-`null` body is `null`; a body with no value return (or
                // one whose returns route through a `try`/`finally` slot, which
                // the Unknown seed leaves untyped) stays `void`, which is the
                // pre-existing behaviour.
                let mut found = IrType::Void;
                for block in &probe.blocks {
                    let IrTerminator::Return(Some(value)) = &block.terminator else {
                        continue;
                    };
                    if value.ty == IrType::Unknown {
                        continue;
                    }
                    // An untyped err() carries no success-payload evidence.
                    // Retain it for err-only bodies, but let a later ok(value)
                    // determine the real Result ABI before real lowering.
                    if matches!(&value.ty, IrType::Result(inner) if **inner == IrType::Unknown) {
                        if matches!(found, IrType::Void | IrType::Null) {
                            found = value.ty.clone();
                        }
                        continue;
                    }
                    if value.ty == IrType::Null {
                        if found == IrType::Void {
                            found = IrType::Null;
                        }
                        continue;
                    }
                    found = value.ty.clone();
                    break;
                }
                if matches!(found, IrType::Void | IrType::Null) {
                    // A finally slot with an Unknown seed can hide the
                    // actual return type. Inspect source returns on live
                    // blocks only, excluding synthetic timeout zeroes.
                    let observed = probe.inferred_closure_returns.unwrap_or_default();
                    if !observed.is_empty() {
                        let live = reachable_block_ids(&probe.blocks);
                        for (block, ty) in observed {
                            if live.contains(&block)
                                && !matches!(ty, IrType::Null | IrType::Void | IrType::Unknown)
                            {
                                found = ty;
                                break;
                            }
                        }
                    }
                }
                found
            } else {
                IrType::Void
            }
        };
        // Give back the FunctionId range the probe consumed for nested closures
        // so the real lowering re-allocates identical ids; the probe's lifted
        // bodies and blocks are dropped.
        next_function_id.set(saved_id);
        if !visiting[index] {
            visiting[index] = true;
            pending.retain(|id| {
                declarations
                    .get(id.0)
                    .is_some_and(|f| f.return_type.is_none())
            });
            pending.sort_unstable_by_key(|id| id.0);
            pending.dedup();
            for id in &pending {
                callers[id.0].push(index);
            }
            pending.retain(|id| !resolved[id.0] && !visiting[id.0]);
            if !pending.is_empty() {
                work.push(index);
                work.extend(pending.into_iter().rev().map(|id| id.0));
                continue;
            }
        }
        let sig = signatures
            .get_mut(&function.name)
            .ok_or_else(|| KuError::runtime("missing function signature", function.span))?;
        if sig.returns != inferred {
            // Reject a recursively expanding type rather than emitting a
            // stale signature. Self references also have to reach a fixed point.
            borrow::check_type(&inferred)?;
            revisions[index] += 1;
            if revisions[index] > declarations.len().saturating_add(1) {
                return Err(KuError::runtime(
                    "recursive return type does not converge",
                    function.span,
                ));
            }
            sig.returns = inferred;
            resolved[index] = true;
            for &caller in &callers[index] {
                if resolved[caller] {
                    resolved[caller] = false;
                    work.push(caller);
                }
            }
            continue;
        }
        resolved[index] = true;
    }

    // Direct arithmetic on a numeric sum can produce either an integer or
    // a float. Preserve that runtime tag across annotated call boundaries.
    let callbacks = Rc::new(RefCell::new(union::CallbackRules::default()));
    let mut numeric_sites: HashMap<String, union::Sites> = HashMap::new();
    let functions = loop {
        let mut locals_changed = false;
        let seed = next_function_id.get();
        let prior_handlers = mixed_async.as_ref().map_or(0, |h| h.borrow().len());
        let mut functions = Vec::new();
        for item in &program.items {
            if let Item::Function(function) = item {
                let signature = signatures
                    .get(&function.name)
                    .ok_or_else(|| KuError::runtime("missing function signature", function.span))?;
                budget
                    .borrow_mut()
                    .spend(function.params.len(), function.span)?;
                let params = function
                    .params
                    .iter()
                    .zip(signature.params.iter())
                    .map(|(param, ty)| IrParam {
                        name: param.name.clone(),
                        ty: ty.clone(),
                        mode: param.mode,
                    })
                    .collect::<Vec<_>>();
                let mut lower = FunctionLowerer::new(
                    &signatures,
                    &layouts,
                    signature.returns.clone(),
                    next_function_id.clone(),
                    lifted_functions.clone(),
                    budget.clone(),
                    function.span,
                )?;
                lower.mixed_async = mixed_async.clone();
                lower.native_fields = fields.clone();
                let sites = numeric_sites.entry(function.name.clone()).or_default();
                let previous = sites.borrow().len();
                lower.numeric_locals.begin(sites.clone());
                lower.numeric_locals.callbacks = Some(callbacks.clone());
                for param in &params {
                    lower.locals.insert(param.name.clone(), param.ty.clone());
                }
                if let Some(handlers) = mixed_async.as_ref().filter(|_| function.is_async) {
                    handlers.borrow_mut().push(MixedAsyncHandler {
                        declaration: function.clone(),
                        captures: Vec::new(),
                    });
                    lower.lower_block_body(
                        "entry",
                        &async_signature_placeholder(function.span),
                        &function.params,
                    )?;
                } else {
                    lower.lower_block_body("entry", &function.body, &function.params)?;
                }
                locals_changed |= sites.borrow().len() != previous;
                functions.push(IrFunction {
                    id: signature.id,
                    name: function.name.clone(),
                    params,
                    return_type: signature.returns.clone(),
                    blocks: lower.blocks,
                    is_closure_body: false,
                    captures: Vec::new(),
                });
            }
        }
        functions.append(&mut lifted_functions.borrow_mut());
        if !union::refine_numeric(&functions, &mut signatures, &mut callbacks.borrow_mut())
            && !locals_changed
        {
            break functions;
        }
        next_function_id.set(seed);
        if let Some(h) = &mixed_async {
            h.borrow_mut().truncate(prior_handlers);
        }
    };
    input::register_layouts(&functions, &mut layouts);
    let mut program = IrProgram { functions, layouts };
    union::register(&mut program)?;
    verify_borrow_contract(&program)?;
    Ok(program)
}

pub fn optimize_program(program: &IrProgram) -> IrProgram {
    optimize_owned_program(program.clone())
}

/// CLI lowering transfers the IR to the optimizer. Reuse the block, layout
/// and expression storage instead of holding two full trees through codegen.
pub(crate) fn optimize_owned_program(mut program: IrProgram) -> IrProgram {
    for function in &mut program.functions {
        for block in &mut function.blocks {
            for inst in &mut block.instructions {
                optimize_inst(inst);
            }
            optimize_terminator(&mut block.terminator);
        }
        remove_unreachable_blocks(function);
    }
    program
}

fn optimize_inst(inst: &mut IrInst) {
    match inst {
        IrInst::Temp { value, .. }
        | IrInst::BindOk { result: value, .. }
        | IrInst::Let { value, .. }
        | IrInst::Store { value, .. }
        | IrInst::Print(value)
        | IrInst::Expr(value)
        | IrInst::Fail(value)
        | IrInst::Panic(value) => {
            optimize_expr(value);
        }
        IrInst::CellNew { init, .. } => {
            optimize_expr(init);
        }
        IrInst::CellStore { cell, value } => {
            optimize_expr(cell);
            optimize_expr(value);
        }
        IrInst::BeginTry { .. }
        | IrInst::EndTry
        | IrInst::BindError { .. }
        | IrInst::DefineClosure { .. }
        | IrInst::CellRelease(_)
        | IrInst::Unsupported { .. } => {}
    }
}

fn optimize_terminator(terminator: &mut IrTerminator) {
    match terminator {
        IrTerminator::Branch {
            condition,
            then_block,
            else_block,
        } => {
            optimize_expr(condition);
            if let Some(value) = bool_literal_value(condition) {
                *terminator = IrTerminator::Jump(if value { *then_block } else { *else_block });
            }
        }
        IrTerminator::ForEach { iterable, .. } => {
            optimize_expr(iterable);
        }
        IrTerminator::ResultBranch { result, .. }
        | IrTerminator::JumpErr { result, .. }
        | IrTerminator::PropagateErr(result)
        | IrTerminator::Return(Some(result)) => {
            optimize_expr(result);
        }
        IrTerminator::Next
        | IrTerminator::Jump(_)
        | IrTerminator::Safepoint { .. }
        | IrTerminator::SyncGuard { .. }
        | IrTerminator::Return(None)
        | IrTerminator::Unreachable => {}
    }
}

fn optimize_expr(expr: &mut IrExpr) {
    match &mut expr.kind {
        IrExprKind::Unary { op, expr: inner } => {
            optimize_expr(inner);
            let replacement = match op {
                UnaryOp::Negate => int_literal_value(inner)
                    .and_then(i64::checked_neg)
                    .map(int_literal),
                UnaryOp::Not => bool_literal_value(inner).map(|v| bool_literal(!v)),
            };
            if let Some(folded) = replacement {
                *expr = folded;
            }
        }
        IrExprKind::Binary { left, op, right } => {
            optimize_expr(left);
            optimize_expr(right);
            if let Some(folded) = fold_binary(left, *op, right) {
                *expr = folded;
            }
        }
        IrExprKind::Call { callee, args, .. } => {
            optimize_expr(callee);
            for arg in args {
                optimize_expr(arg);
            }
        }
        IrExprKind::Array(values) => {
            for value in values {
                optimize_expr(value);
            }
        }
        IrExprKind::Index { target, index } => {
            optimize_expr(target);
            optimize_expr(index);
        }
        IrExprKind::Field { target, .. }
        | IrExprKind::TryUnwrap(target)
        | IrExprKind::CellLoad(target)
        | IrExprKind::Borrow(target) => optimize_expr(target),
        IrExprKind::StructLiteral { fields, .. } => {
            for (_, value) in fields {
                optimize_expr(value);
            }
        }
        IrExprKind::Literal(_)
        | IrExprKind::BorrowedParam(_)
        | IrExprKind::BorrowedTemp(_)
        | IrExprKind::Local(_)
        | IrExprKind::Temp(_)
        | IrExprKind::MakeClosure { .. }
        | IrExprKind::CapturedCell(_) => {}
    }
}

fn fold_binary(left: &IrExpr, op: BinaryOp, right: &IrExpr) -> Option<IrExpr> {
    if let (Some(left_value), Some(right_value)) =
        (int_literal_value(left), int_literal_value(right))
    {
        let folded = match op {
            BinaryOp::Add => left_value.checked_add(right_value).map(int_literal),
            BinaryOp::Subtract => left_value.checked_sub(right_value).map(int_literal),
            BinaryOp::Multiply => left_value.checked_mul(right_value).map(int_literal),
            BinaryOp::Divide if right_value != 0 => {
                left_value.checked_div(right_value).map(int_literal)
            }
            BinaryOp::Remainder if right_value != 0 => {
                left_value.checked_rem(right_value).map(int_literal)
            }
            BinaryOp::Equal => Some(bool_literal(left_value == right_value)),
            BinaryOp::NotEqual => Some(bool_literal(left_value != right_value)),
            BinaryOp::Less => Some(bool_literal(left_value < right_value)),
            BinaryOp::LessEqual => Some(bool_literal(left_value <= right_value)),
            BinaryOp::Greater => Some(bool_literal(left_value > right_value)),
            BinaryOp::GreaterEqual => Some(bool_literal(left_value >= right_value)),
            BinaryOp::Divide | BinaryOp::Remainder | BinaryOp::And | BinaryOp::Or => None,
        };
        if let Some(expr) = folded {
            return Some(expr);
        }
    }
    if let (Some(left_value), Some(right_value)) =
        (bool_literal_value(left), bool_literal_value(right))
    {
        let folded = match op {
            BinaryOp::And => Some(bool_literal(left_value && right_value)),
            BinaryOp::Or => Some(bool_literal(left_value || right_value)),
            BinaryOp::Equal => Some(bool_literal(left_value == right_value)),
            BinaryOp::NotEqual => Some(bool_literal(left_value != right_value)),
            _ => None,
        };
        if let Some(expr) = folded {
            return Some(expr);
        }
    }
    None
}

fn remove_unreachable_blocks(function: &mut IrFunction) {
    let reachable = reachable_block_ids(&function.blocks);
    function
        .blocks
        .retain(|block| reachable.contains(&block.id));
}

fn reachable_block_ids(blocks: &[IrBlock]) -> HashSet<BlockId> {
    let Some(entry) = blocks.first().map(|block| block.id) else {
        return HashSet::new();
    };
    let mut index_by_id = HashMap::new();
    for (index, block) in blocks.iter().enumerate() {
        index_by_id.insert(block.id, index);
    }
    let mut stack = vec![entry];
    let mut reachable = HashSet::new();
    while let Some(id) = stack.pop() {
        if !reachable.insert(id) {
            continue;
        }
        let Some(&index) = index_by_id.get(&id) else {
            continue;
        };
        for target in terminator_successors(
            &blocks[index].terminator,
            blocks.get(index + 1).map(|block| block.id),
        ) {
            stack.push(target);
        }
    }
    reachable
}

fn terminator_successors(terminator: &IrTerminator, next: Option<BlockId>) -> Vec<BlockId> {
    match terminator {
        IrTerminator::Next => next.into_iter().collect(),
        IrTerminator::Jump(target) | IrTerminator::JumpErr { target, .. } => vec![*target],
        IrTerminator::Branch {
            then_block,
            else_block,
            ..
        } => vec![*then_block, *else_block],
        IrTerminator::ForEach {
            body_block,
            after_block,
            ..
        }
        | IrTerminator::ResultBranch {
            ok_block: body_block,
            err_block: after_block,
            ..
        }
        | IrTerminator::Safepoint {
            continue_block: body_block,
            timeout_block: after_block,
        }
        | IrTerminator::SyncGuard {
            continue_block: body_block,
            cleanup_block: after_block,
        } => vec![*body_block, *after_block],
        IrTerminator::PropagateErr(_) | IrTerminator::Return(_) | IrTerminator::Unreachable => {
            Vec::new()
        }
    }
}

fn int_literal(value: i64) -> IrExpr {
    IrExpr {
        kind: IrExprKind::Literal(value.to_string()),
        ty: IrType::Int,
    }
}

fn int_literal_value(expr: &IrExpr) -> Option<i64> {
    if expr.ty != IrType::Int {
        return None;
    }
    let IrExprKind::Literal(value) = &expr.kind else {
        return None;
    };
    value.parse().ok()
}

fn bool_literal_value(expr: &IrExpr) -> Option<bool> {
    if expr.ty != IrType::Bool {
        return None;
    }
    let IrExprKind::Literal(value) = &expr.kind else {
        return None;
    };
    match value.as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

impl fmt::Display for IrProgram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.layouts.structs.is_empty() || !self.layouts.enums.is_empty() {
            writeln!(f, "layouts {{")?;
            for layout in &self.layouts.structs {
                write!(f, "  struct {} {{", layout.name)?;
                for (index, field) in layout.fields.iter().enumerate() {
                    if index > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}@{}: {}", field.name, field.offset, field.ty)?;
                }
                writeln!(f, "}}")?;
            }
            for layout in &self.layouts.enums {
                writeln!(f, "  enum {} {{", layout.name)?;
                for variant in &layout.variants {
                    write!(f, "    #{} {}(", variant.tag, variant.name)?;
                    for (index, field) in variant.fields.iter().enumerate() {
                        if index > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{}@{}: {}", field.name, field.offset, field.ty)?;
                    }
                    writeln!(f, ")")?;
                }
                writeln!(f, "  }}")?;
            }
            writeln!(f, "}}")?;
        }
        for function in &self.functions {
            write!(f, "fn {}(", function.name)?;
            for (index, param) in function.params.iter().enumerate() {
                if index > 0 {
                    write!(f, ", ")?;
                }
                write!(
                    f,
                    "{}{}: {}",
                    if param.mode == ParamMode::View {
                        "&"
                    } else {
                        ""
                    },
                    param.name,
                    param.ty
                )?;
            }
            writeln!(f, ") -> {} {{", function.return_type)?;
            for block in &function.blocks {
                writeln!(f, "  {}:", block.name)?;
                for inst in &block.instructions {
                    writeln!(f, "    {inst}")?;
                }
                if block.terminator != IrTerminator::Next {
                    writeln!(f, "    {}", block.terminator)?;
                }
            }
            writeln!(f, "}}")?;
        }
        Ok(())
    }
}

impl fmt::Display for IrType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IrType::Int => write!(f, "int"),
            IrType::Float => write!(f, "float"),
            IrType::Bool => write!(f, "bool"),
            IrType::Str => write!(f, "str"),
            IrType::Null => write!(f, "null"),
            IrType::Array(inner) => write!(f, "[{inner}]"),
            IrType::Result(inner) => write!(f, "{inner}!"),
            IrType::Nullable(inner) => write!(f, "{inner} | null"),
            IrType::Named(name) => write!(f, "{}", enum_type_name(name).unwrap_or(name)),
            IrType::Function => write!(f, "function"),
            IrType::Closure { .. } => write!(f, "closure"),
            IrType::Cell(inner) => write!(f, "cell<{inner}>"),
            IrType::Unknown => write!(f, "unknown"),
            IrType::Void => write!(f, "void"),
        }
    }
}

impl fmt::Display for IrInst {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IrInst::Temp { id, ty, value } => write!(f, "%t{}: {ty} = {value}", id.0),
            IrInst::BindOk { id, ty, result } => {
                write!(f, "%t{}: {ty} = ok_value {result}", id.0)
            }
            IrInst::Let { name, ty, value } => write!(f, "let {name}: {ty} = {value}"),
            IrInst::Store { target, value } => write!(f, "store {target} = {value}"),
            IrInst::Print(value) => write!(f, "print {value}"),
            IrInst::Expr(value) => write!(f, "expr {value}"),
            IrInst::Fail(value) => write!(f, "fail {value}"),
            IrInst::Panic(value) => write!(f, "panic {value}"),
            IrInst::BeginTry {
                catch_block,
                finally_block,
                after_block,
            } => {
                write!(f, "try after block{}", after_block.0)?;
                if let Some(block) = catch_block {
                    write!(f, " catch block{}", block.0)?;
                }
                if let Some(block) = finally_block {
                    write!(f, " finally block{}", block.0)?;
                }
                Ok(())
            }
            IrInst::EndTry => write!(f, "end_try"),
            IrInst::BindError { name, result } => write!(f, "bind_error {name} from {result}"),
            IrInst::DefineClosure {
                name,
                function_id,
                captures,
            } => {
                write!(f, "closure {name} = fn#{}", function_id.0)?;
                if !captures.is_empty() {
                    write!(f, " captures [{}]", captures.join(", "))?;
                }
                Ok(())
            }
            IrInst::CellNew { name, ty, init } => {
                write!(f, "cell_new {name}: {ty} = {init}")
            }
            IrInst::CellStore { cell, value } => write!(f, "cell_store {cell} = {value}"),
            IrInst::CellRelease(name) => write!(f, "cell_release {name}"),
            IrInst::Unsupported { reason } => write!(f, "unsupported {reason}"),
        }
    }
}

impl fmt::Display for IrTerminator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IrTerminator::Next => Ok(()),
            IrTerminator::Jump(target) => write!(f, "jump block{}", target.0),
            IrTerminator::Branch {
                condition,
                then_block,
                else_block,
            } => write!(
                f,
                "branch {condition} ? block{} : block{}",
                then_block.0, else_block.0
            ),
            IrTerminator::ForEach {
                name,
                iterable,
                body_block,
                after_block,
            } => write!(
                f,
                "foreach {name} in {iterable} ? block{} : block{}",
                body_block.0, after_block.0
            ),
            IrTerminator::ResultBranch {
                result,
                ok_block,
                err_block,
            } => write!(
                f,
                "result_branch {result} ok block{} err block{}",
                ok_block.0, err_block.0
            ),
            IrTerminator::JumpErr { result, target } => {
                write!(f, "jump_err {result} block{}", target.0)
            }
            IrTerminator::PropagateErr(value) => write!(f, "propagate_err {value}"),
            IrTerminator::Safepoint {
                continue_block,
                timeout_block,
            } => write!(
                f,
                "safepoint continue block{} timeout block{}",
                continue_block.0, timeout_block.0
            ),
            IrTerminator::SyncGuard {
                continue_block,
                cleanup_block,
            } => write!(
                f,
                "sync_guard continue block{} cleanup block{}",
                continue_block.0, cleanup_block.0
            ),
            IrTerminator::Return(Some(value)) => write!(f, "return {value}"),
            IrTerminator::Return(None) => write!(f, "return"),
            IrTerminator::Unreachable => write!(f, "unreachable"),
        }
    }
}

impl fmt::Display for IrLValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IrLValue::Local(name) => write!(f, "{name}"),
            IrLValue::Index { target, index } => write!(f, "{target}[{index}]"),
            IrLValue::Field { target, name } => write!(f, "{target}.{name}"),
        }
    }
}

impl fmt::Display for IrExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            IrExprKind::Literal(value) | IrExprKind::Local(value) => write!(f, "{value}"),
            IrExprKind::Temp(id) => write!(f, "%t{}", id.0),
            IrExprKind::StructLiteral { name, fields } => {
                write!(f, "{name} {{")?;
                for (index, (field, value)) in fields.iter().enumerate() {
                    if index > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{field}: {value}")?;
                }
                write!(f, "}}")
            }
            IrExprKind::Unary { op, expr } => write!(f, "{}{}", unary_text(*op), expr),
            IrExprKind::Binary { left, op, right } => {
                write!(f, "{left} {} {right}", binary_text(*op))
            }
            IrExprKind::Call { callee, args, .. } => {
                write!(f, "{callee}(")?;
                for (index, arg) in args.iter().enumerate() {
                    if index > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{arg}")?;
                }
                write!(f, ")")
            }
            IrExprKind::Array(values) => {
                write!(f, "[")?;
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{value}")?;
                }
                write!(f, "]")
            }
            IrExprKind::Index { target, index } => write!(f, "{target}[{index}]"),
            IrExprKind::Field { target, name } => write!(f, "{target}.{name}"),
            IrExprKind::TryUnwrap(value) => write!(f, "{value}?"),
            IrExprKind::MakeClosure { function_id, .. } => {
                write!(f, "make_closure fn#{}", function_id.0)
            }
            IrExprKind::CellLoad(inner) => write!(f, "cell_load {inner}"),
            IrExprKind::BorrowedParam(name) => write!(f, "borrowed {name}"),
            IrExprKind::BorrowedTemp(id) => write!(f, "borrowed %t{}", id.0),
            IrExprKind::Borrow(inner) => write!(f, "borrow({inner})"),
            IrExprKind::CapturedCell(name) => write!(f, "captured_cell {name}"),
        }
    }
}

struct FunctionLowerer<'a> {
    budget: Rc<RefCell<LowerBudget>>,
    span: Span,
    signatures: &'a HashMap<String, FunctionSig>,
    layouts: &'a IrLayoutTable,
    native_fields: Rc<crate::checker::NativeFieldFacts>,
    return_type: IrType,
    inferred_closure_returns: Option<Vec<(BlockId, IrType)>>,
    pending_signatures: Option<Rc<RefCell<Vec<FunctionId>>>>,
    locals: HashMap<String, IrType>,
    numeric_locals: union::NumericLocals,
    borrowed_params: HashSet<String>,
    /// Source spellings resolve to unique C/IR names while a lexical binding is
    /// visible. The type table keeps emitted bindings for place/cleanup typing.
    local_names: HashMap<String, String>,
    /// Undo only aliases introduced by a lexical scope, rather than copying the
    /// whole function's local table at every block.
    local_scopes: Vec<Vec<(String, Option<String>)>>,
    blocks: Vec<IrBlock>,
    current: IrBlock,
    next_block_id: usize,
    next_temp_id: usize,
    try_handlers: Vec<IrTryHandler>,
    cleanup_attempts: Vec<IrCleanupAttempt>,
    loops: Vec<IrLoopContext>,
    /// Declaration order, including temporary owners. The C emitter applies
    /// its final owning/borrowed classification to cleanup markers.
    scope_owners: Vec<String>,
    /// Sparse, flattened roots for shallow indexed temps. None denotes a
    /// projection from a binding or loan with no temporary to release here.
    index_roots: HashMap<TempId, Option<IrExpr>>,
    pending_borrow_temporaries: Vec<PendingBorrowTemporary>,
    pattern_bindings: HashMap<String, IrExpr>,
    /// Program-global FunctionId allocator, shared between the top-level lowerer
    /// and every child lowerer that lifts a closure body (Stage 6a).
    next_function_id: Rc<Cell<usize>>,
    /// Closure bodies lifted out of expressions, appended to the program's
    /// functions once every top-level function has been lowered.
    lifted_functions: Rc<RefCell<Vec<IrFunction>>>,
    /// Stage 6b: binding sites declared in this function body that a closure
    /// created while that exact binding is visible captures. Keeping the source
    /// binding site (rather than only its spelling) prevents a closure-local or
    /// later same-named binding from boxing an unrelated local.
    boxed: HashSet<BoxedBindingSite>,
    /// Stage 6b: for a closure-body lowerer, the cells captured from the
    /// enclosing scope (`name` -> `Cell(payload)`). Reads become
    /// `CellLoad(CapturedCell(name))`; writes become
    /// `CellStore{CapturedCell(name), ..}`. Empty for top-level functions.
    captures: HashMap<String, IrType>,
    /// Non-null/null read facts keyed by the stable IR binding name, never by a
    /// source spelling that can be shadowed. Storage types remain Nullable.
    nullable_facts: HashMap<String, bool>,
    /// Stage 6f: inside a lifted local-named-function body, the function's own
    /// name plus the lifted function id and its return type. A call to this name
    /// in the body lowers to a direct call to the lifted function threading the
    /// running `__env` (rather than capturing the function into its own env,
    /// which would form a reference cycle). `None` everywhere else.
    self_recurse: Option<(String, FunctionId, IrType)>,
    self_param_modes: Vec<ParamMode>,
    mixed_async: Option<Rc<RefCell<Vec<MixedAsyncHandler>>>>,
}

/// The source definition that owns a local binding. Statement offsets are
/// stable within one parsed program, and `name` disambiguates the multiple
/// bindings introduced by a destructuring assignment at the same statement.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BoxedBindingSite {
    name: String,
    start_offset: usize,
    end_offset: usize,
}

impl BoxedBindingSite {
    fn new(name: &str, span: Span) -> Self {
        Self {
            name: name.to_string(),
            start_offset: span.start.offset,
            end_offset: span.end.offset,
        }
    }
}

/// The parser has separate parameter node types for declarations and closure
/// literals. Lowering only needs their shared binding identity, so use a small
/// borrowed adapter instead of allocating a parallel parameter-site vector.
trait BodyParameter {
    fn binding_name(&self) -> &str;
    fn binding_span(&self) -> Span;
    fn mode(&self) -> ParamMode;
}

impl BodyParameter for crate::ast::Param {
    fn mode(&self) -> ParamMode {
        self.mode
    }
    fn binding_name(&self) -> &str {
        &self.name
    }

    fn binding_span(&self) -> Span {
        self.span
    }
}

impl BodyParameter for crate::ast::FunctionParam {
    fn mode(&self) -> ParamMode {
        self.mode
    }
    fn binding_name(&self) -> &str {
        &self.name
    }

    fn binding_span(&self) -> Span {
        self.span
    }
}

#[derive(Debug, Clone)]
struct IrTryHandler {
    error_block: BlockId,
    error_name: String,
    loop_floor: usize,
    return_block: Option<BlockId>,
    return_name: Option<String>,
    /// The reason belongs to this pending return, never the whole frame.
    /// Every incoming return edge overwrites it, including loop reentry.
    return_reason: Option<String>,
    finally_scope: Option<Rc<IrFinallyScope>>,
}

#[derive(Debug)]
struct IrFinallyScope {
    body: Vec<Stmt>,
    aliases: HashMap<String, String>,
    patterns: HashMap<String, IrExpr>,
    owner_floor: usize,
}

#[derive(Debug, Clone)]
struct IrLoopContext {
    break_block: BlockId,
    continue_block: BlockId,
    foreach_block: Option<BlockId>,
    handler_floor: usize,
    cleanup_floor: usize,
    owner_floor: usize,
}

/// A shared return-finally is a termination cleanup attempt only when its
/// pending return's reason is true. Handlers introduced inside the attempt
/// remain ordinary local control, even while an outer timeout is unwinding.
#[derive(Debug, Clone)]
struct IrCleanupAttempt {
    handler_floor: usize,
    reason: String,
    finish_block: BlockId,
}

struct PendingBorrowTemporary {
    owner: IrExpr,
    /// Only an error reaching the handler outside this argument evaluation
    /// aborts it. A nested handler that catches its own error must not drop it.
    error_block: Option<BlockId>,
}

struct LoweredCaptureBindings {
    values: Vec<(String, IrType, IrCaptureSource)>,
    aliases: HashMap<String, String>,
}

impl<'a> FunctionLowerer<'a> {
    fn new(
        signatures: &'a HashMap<String, FunctionSig>,
        layouts: &'a IrLayoutTable,
        return_type: IrType,
        next_function_id: Rc<Cell<usize>>,
        lifted_functions: Rc<RefCell<Vec<IrFunction>>>,
        budget: Rc<RefCell<LowerBudget>>,
        span: Span,
    ) -> KuResult<Self> {
        budget.borrow_mut().block(0, span)?;
        Ok(Self {
            budget,
            span,
            signatures,
            layouts,
            native_fields: Default::default(),
            return_type,
            inferred_closure_returns: None,
            pending_signatures: None,
            locals: HashMap::new(),
            numeric_locals: Default::default(),
            borrowed_params: HashSet::new(),
            local_names: HashMap::new(),
            local_scopes: Vec::new(),
            blocks: Vec::new(),
            current: IrBlock {
                id: BlockId(0),
                name: "entry".to_string(),
                instructions: Vec::new(),
                terminator: IrTerminator::Next,
            },
            next_block_id: 1,
            next_temp_id: 0,
            try_handlers: Vec::new(),
            cleanup_attempts: Vec::new(),
            loops: Vec::new(),
            scope_owners: Vec::new(),
            index_roots: HashMap::new(),
            pending_borrow_temporaries: Vec::new(),
            pattern_bindings: HashMap::new(),
            next_function_id,
            lifted_functions,
            boxed: HashSet::new(),
            captures: HashMap::new(),
            nullable_facts: HashMap::new(),
            self_recurse: None,
            self_param_modes: Vec::new(),
            mixed_async: None,
        })
    }

    fn lower_block_body<P: BodyParameter>(
        &mut self,
        name: &str,
        body: &[Stmt],
        parameters: &[P],
    ) -> KuResult<()> {
        // Stage 6b: any local this body declares that a nested closure literal
        // captures must be boxed into a shared `KuCell` at its declaration. A
        // captured parameter is owned by this function too, so box it once at
        // entry; enclosing captures only shadow assignment-created locals.
        let lexical_bindings = self
            .locals
            .keys()
            .chain(self.captures.keys())
            .chain(self.local_names.keys())
            .cloned()
            .collect::<HashSet<_>>();
        self.boxed = collect_boxed_candidates(body, &lexical_bindings, parameters)?;
        self.borrowed_params = parameters
            .iter()
            .filter(|p| p.mode() == ParamMode::View)
            .map(|p| p.binding_name().to_owned())
            .collect();
        for parameter in parameters {
            if parameter.mode() == ParamMode::View
                && self.boxed.contains(&BoxedBindingSite::new(
                    parameter.binding_name(),
                    parameter.binding_span(),
                ))
            {
                return Err(KuError::runtime(
                    "cannot capture borrowed parameter",
                    parameter.binding_span(),
                ));
            }
        }
        self.current.name = name.to_string();
        for parameter in parameters {
            let parameter_name = parameter.binding_name();
            let parameter_span = parameter.binding_span();
            if !self
                .boxed
                .contains(&BoxedBindingSite::new(parameter_name, parameter_span))
            {
                continue;
            }
            let ty = self.locals.get(parameter_name).cloned().ok_or_else(|| {
                KuError::runtime(
                    format!("missing IR type for captured parameter '{parameter_name}'"),
                    parameter_span,
                )
            })?;
            self.push_cell_new(
                parameter_name.to_string(),
                ty.clone(),
                IrExpr {
                    kind: IrExprKind::Local(parameter_name.to_string()),
                    ty,
                },
                parameter_span,
            )?;
        }
        for stmt in body {
            self.lower_stmt(stmt)?;
            if self.current.terminator != IrTerminator::Next {
                break;
            }
        }
        self.finish_current()?;
        Ok(())
    }

    fn local_ir_name<'b>(&'b self, name: &'b str) -> &'b str {
        self.local_names
            .get(name)
            .map(String::as_str)
            .unwrap_or(name)
    }

    fn define_local(&mut self, name: &str, ty: IrType) -> String {
        let visible_name = self.local_ir_name(name);
        let needs_unique_name = !self.local_scopes.is_empty()
            || self.locals.contains_key(visible_name)
            || self.captures.contains_key(visible_name);
        let ir_name = if needs_unique_name {
            loop {
                let candidate = format!("__ku_local_{}_{}", self.next_temp_id, name);
                self.next_temp_id += 1;
                if !self.locals.contains_key(&candidate) && !self.captures.contains_key(&candidate)
                {
                    break candidate;
                }
            }
        } else {
            name.to_string()
        };
        if let Some(scope) = self.local_scopes.last_mut() {
            scope.push((name.to_string(), self.local_names.get(name).cloned()));
        }
        if ir_name != name {
            self.local_names.insert(name.to_string(), ir_name.clone());
        }
        self.locals.insert(ir_name.clone(), ty);
        ir_name
    }

    fn with_local_scope<T>(&mut self, lower: impl FnOnce(&mut Self) -> KuResult<T>) -> KuResult<T> {
        self.local_scopes.push(Vec::new());
        let result = lower(self);
        for (name, previous) in self
            .local_scopes
            .pop()
            .expect("IR lexical scope was pushed")
            .into_iter()
            .rev()
        {
            if let Some(previous) = previous {
                self.local_names.insert(name, previous);
            } else {
                self.local_names.remove(&name);
            }
        }
        result
    }

    /// Overlay one match arm's bindings while preserving any bindings from an
    /// enclosing match expression. The undo log is proportional only to the
    /// inner pattern, avoiding a clone of the whole outer overlay for every arm.
    fn push_pattern_bindings(
        &mut self,
        bindings: HashMap<String, IrExpr>,
    ) -> Vec<(String, Option<IrExpr>)> {
        let mut undo = Vec::with_capacity(bindings.len());
        for (name, value) in bindings {
            let previous = self.pattern_bindings.insert(name.clone(), value);
            undo.push((name, previous));
        }
        undo
    }

    fn pop_pattern_bindings(&mut self, undo: Vec<(String, Option<IrExpr>)>) {
        for (name, previous) in undo.into_iter().rev() {
            if let Some(previous) = previous {
                self.pattern_bindings.insert(name, previous);
            } else {
                self.pattern_bindings.remove(&name);
            }
        }
    }

    fn lower_statements(&mut self, body: &[Stmt]) -> KuResult<()> {
        for stmt in body {
            self.lower_stmt(stmt)?;
            if self.current.terminator != IrTerminator::Next {
                break;
            }
        }
        Ok(())
    }

    fn lower_scoped_statements(&mut self, body: &[Stmt]) -> KuResult<()> {
        self.with_local_scope(|lower| lower.lower_statements(body))
    }

    fn lower_compound(&mut self, op: BinaryOp, left: IrExpr, right: IrExpr) -> KuResult<IrExpr> {
        if let Some((opcode, ty)) = union::numeric(op, &left.ty, &right.ty) {
            let stored = left.ty.clone();
            let value = self.emit_temp(intrinsic_expr(
                "__ku_union_math",
                vec![opcode, left, right],
                ty,
            ))?;
            return Ok(nullable::coerce(value, Some(&stored)));
        }
        self.emit_temp(IrExpr {
            ty: binary_type(op, &left.ty, &right.ty),
            kind: IrExprKind::Binary {
                left: Box::new(left),
                op,
                right: Box::new(right),
            },
        })
    }

    fn lower_stmt(&mut self, stmt: &Stmt) -> KuResult<()> {
        self.budget.borrow_mut().spend(1, self.span)?;
        match stmt {
            Stmt::VarDecl {
                name,
                ty,
                value,
                span: stmt_span,
                ..
            } => {
                let span = value.span;
                let declared = ty
                    .as_ref()
                    .map(|ty| self.numeric_locals.binding(lower_type(ty, self.layouts)));
                let value = self.lower_expr_with_expected(value, declared.as_ref())?;
                let value = if declared == Some(IrType::Float) {
                    self.numeric_locals.initializer(name, *stmt_span, value)
                } else {
                    value
                };
                let ty = declared
                    .filter(|t| *t != IrType::Float || !union::copy_sum(&value.ty))
                    .unwrap_or_else(|| value.ty.clone());
                let track = ty == IrType::Float;
                if self.binding_is_boxed(name, *stmt_span) {
                    self.push_cell_new(name.clone(), ty, value, span)?;
                } else {
                    let name = self.define_local(name, ty.clone());
                    emit_ir_instruction!(self, IrInst::Let { name, ty, value });
                }
                if track {
                    let ir_name = self.local_ir_name(name).to_owned();
                    self.numeric_locals.remember(name, *stmt_span, &ir_name);
                }
            }
            Stmt::Assign {
                name,
                value,
                span: stmt_span,
            } => {
                let span = value.span;
                // A closure assigned to an already-declared function-typed local
                // takes that local's type as its expected function type.
                let ir_name = self.local_ir_name(name);
                let expected = match self.locals.get(ir_name) {
                    Some(IrType::Cell(inner)) => Some((**inner).clone()),
                    Some(ty) => Some(ty.clone()),
                    None => self.captures.get(ir_name).map(|ty| match ty {
                        IrType::Cell(inner) => (**inner).clone(),
                        other => other.clone(),
                    }),
                };
                let value = if let Some(value) = self.lower_local_array_append(name, value)? {
                    value
                } else {
                    self.lower_expr_with_expected(value, expected.as_ref())?
                };
                let define_boxed = self.binding_is_boxed(name, *stmt_span);
                self.store_or_define_name(name, value, span, define_boxed)?;
            }
            Stmt::AssignTarget { target, value, .. } => {
                let expected = if matches!(value.kind, ExprKind::Array(_)) {
                    self.static_assignment_array_type(target)
                } else {
                    None
                };
                let value = self.lower_expr_with_expected(value, expected.as_ref())?;
                // Match the interpreter: evaluate the RHS completely before any
                // index expression in the destination. Materializing here also
                // prevents a later target-side effect from changing a local/field
                // that the RHS merely referenced.
                let value = self.emit_temp(value)?;
                if self.lower_nested_object_write(target, &value)? {
                    return Ok(());
                }
                let target = self.lower_lvalue(target)?;
                let value = nullable::coerce(value, Some(&self.lvalue_read_expr(&target).ty));
                emit_ir_instruction!(self, IrInst::Store { target, value });
            }
            Stmt::CompoundAssign {
                target, op, value, ..
            } => {
                // Compound assignment follows the same RHS-first rule as the
                // interpreter. Keep it in a temp while the destination place and
                // its indexes are resolved exactly once.
                let right = self.lower_expr(value)?;
                let right = self.emit_temp(right)?;
                if self.lower_object_compound(target, *op, &right)? {
                    return Ok(());
                }
                if let AssignTarget::Variable(name) = target {
                    if *op == BinaryOp::Add
                        && right.ty == IrType::Str
                        && self.locals.get(self.local_ir_name(name)) == Some(&IrType::Str)
                        && self.assignment_cell(name).is_none()
                    {
                        let value = self.emit_local_collection_reuse(
                            "__ku_string_concat_reuse",
                            name,
                            IrType::Str,
                            right,
                        )?;
                        emit_ir_instruction!(
                            self,
                            IrInst::Store {
                                target: IrLValue::Local(self.local_ir_name(name).to_string()),
                                value,
                            }
                        );
                        return Ok(());
                    }
                    if let Some(cell) = self.assignment_cell(name) {
                        let inner = match &cell.ty {
                            IrType::Cell(inner) => (**inner).clone(),
                            _ => IrType::Unknown,
                        };
                        let left = IrExpr {
                            kind: IrExprKind::CellLoad(Box::new(cell.clone())),
                            ty: inner,
                        };
                        let value = self.lower_compound(*op, left, right)?;
                        emit_ir_instruction!(self, IrInst::CellStore { cell, value });
                        return Ok(());
                    }
                }
                let target = self.lower_lvalue_cached(target)?;
                let mut left = self.lvalue_read_expr(&target);
                if matches!(&left.kind,IrExprKind::Call {kind:IrCallKind::Intrinsic(name),..}
                    if matches!(name.as_str(),"__ku_calendar_field_int"|"__ku_calendar_field_str"|"__ku_http_client_config_field_int"|"__ku_http_client_config_field_str"))
                {
                    // The string getter creates an independent owner. Register
                    // it before arithmetic/store, including signal exits.
                    left = self.emit_temp(left)?;
                }
                let value = self.lower_compound(*op, left, right)?;
                emit_ir_instruction!(self, IrInst::Store { target, value });
            }
            Stmt::DestructureAssign {
                names,
                values,
                span,
            } => {
                if self.lower_input_assignment(names, values, *span)? {
                    return Ok(());
                }
                if names.len() != values.len() {
                    return Err(KuError::runtime(
                        format!(
                            "destructuring assignment expects {} values but got {}",
                            names.len(),
                            values.len()
                        ),
                        *span,
                    ));
                }
                let values = values
                    .iter()
                    .map(|value| {
                        let value = self.lower_expr(value)?;
                        self.emit_temp(value)
                    })
                    .collect::<KuResult<Vec<_>>>()?;
                for (name, value) in names.iter().zip(values) {
                    let Some(name) = name else {
                        continue;
                    };
                    let define_boxed = self.binding_is_boxed(name, *span);
                    self.store_or_define_name(name, value, *span, define_boxed)?;
                }
            }
            Stmt::ObjectDestructureAssign {
                bindings,
                rest,
                value,
                span,
            } => self.lower_object_pattern(bindings, rest.as_ref(), value, *span)?,
            Stmt::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => self.lower_if(condition, then_branch, else_branch)?,
            Stmt::While {
                condition, body, ..
            } => self.lower_while(condition, body)?,
            Stmt::For {
                name,
                iterable,
                body,
                span,
            } => {
                let iterable = self.lower_expr(iterable)?;
                self.lower_for(name, iterable, body, *span)?;
            }
            Stmt::Break { span } => self.lower_loop_control(false, *span)?,
            Stmt::Continue { span } => self.lower_loop_control(true, *span)?,
            Stmt::Function(function) => self.lower_local_function(function)?,
            Stmt::Try {
                body,
                catch_name,
                catch_body,
                finally_body,
                ..
            } => self.lower_try(body, catch_name, catch_body, finally_body)?,
            Stmt::Fail { value, .. } => {
                let value = self.lower_error_expr(value)?;
                if self.try_handlers.is_empty() {
                    // Even without a catch/finally handler, this may escape an
                    // executing conditional cleanup attempt. Keep the ordinary
                    // direct-fail ABI on the false edge, not PropagateErr.
                    let value = if self.cleanup_attempts.is_empty() {
                        value
                    } else {
                        self.emit_temp_with_safepoint(value, false)?
                    };
                    self.guard_cleanup_escape(None, Some(&value))?;
                    emit_ir_instruction!(self, IrInst::Fail(value));
                    self.current.terminator = IrTerminator::Unreachable;
                } else {
                    let result_ty = match &self.return_type {
                        IrType::Result(_) => self.return_type.clone(),
                        _ => IrType::Result(Box::new(IrType::Null)),
                    };
                    let result = IrExpr {
                        kind: IrExprKind::Call {
                            callee: Box::new(IrExpr {
                                kind: IrExprKind::Local("fail".to_string()),
                                ty: IrType::Function,
                            }),
                            args: vec![value],
                            kind: IrCallKind::Intrinsic("fail".to_string()),
                        },
                        ty: result_ty,
                    };
                    // The catch slot takes this Result's error before JumpErr
                    // reads it again. Keep one owner, not a constructor rvalue
                    // that would move the same payload twice.
                    let result = self.emit_temp(result)?;
                    self.current.terminator = self.err_terminator(result)?;
                }
            }
            Stmt::Panic { value, .. } => {
                let value = self.lower_expr(value)?;
                emit_ir_instruction!(self, IrInst::Panic(value));
                self.current.terminator = IrTerminator::Unreachable;
            }
            Stmt::Return { value, .. } => {
                let expected = self.return_type.clone();
                let value = value
                    .as_ref()
                    .map(|value| self.lower_expr_with_expected(value, Some(&expected)))
                    .transpose()?;
                if let Some(returns) = &mut self.inferred_closure_returns {
                    returns.push((
                        self.current.id,
                        value
                            .as_ref()
                            .map_or(IrType::Null, |value| value.ty.clone()),
                    ));
                }
                let value = value.or_else(|| {
                    matches!(expected, IrType::Nullable(_)).then(|| zero_expr(expected))
                });
                self.current.terminator = self.return_terminator(value)?;
            }
            Stmt::Print { value, .. } => {
                let value = self.lower_unconstrained(value)?;
                let mut value = self.procedure_operand(value, None)?;
                if value.ty == IrType::Named(HTTP_RESPONSE_TYPE.into()) {
                    value = self.emit_temp(intrinsic_expr(
                        "__ku_http_response_public_value",
                        vec![value],
                        IrType::Named("__ku_value".into()),
                    ))?;
                }
                emit_ir_instruction!(self, IrInst::Print(value));
            }
            Stmt::Expr { expr, .. } => {
                let value = self.lower_unconstrained(expr)?;
                let value = self.project_object_operand(expr, value)?;
                let needs_safepoint = ir_expr_needs_post_call_safepoint(&value);
                let needs_sync_guard = ir_expr_needs_sync_guard(&value);
                emit_ir_instruction!(self, IrInst::Expr(value));
                if needs_sync_guard {
                    self.emit_sync_guard(None)?;
                }
                // A void-returning call is not materialized by `emit_temp`, so
                // statement position appends its post-call cancellation edge.
                if needs_safepoint {
                    self.emit_safepoint()?;
                }
            }
        }
        Ok(())
    }

    fn lower_if(
        &mut self,
        condition: &Expr,
        then_branch: &[Stmt],
        else_branch: &[Stmt],
    ) -> KuResult<()> {
        let condition_expr = condition;
        let condition = self.lower_expr(condition_expr)?;
        let before_facts = self.nullable_facts.clone();
        let then_id = self.next_block("then")?;
        let else_id = self.next_block("else")?;
        let after_id = self.next_block("after")?;
        self.current.terminator = IrTerminator::Branch {
            condition,
            then_block: then_id,
            else_block: else_id,
        };
        self.finish_current()?;

        self.start_block(then_id, "then");
        self.apply_nullable_condition(condition_expr, true);
        self.lower_scoped_statements(then_branch)?;
        let then_falls = self.current.terminator == IrTerminator::Next;
        let then_facts = self.nullable_facts.clone();
        if self.current.terminator == IrTerminator::Next {
            self.current.terminator = IrTerminator::Jump(after_id);
        }
        self.finish_current()?;

        self.start_block(else_id, "else");
        self.nullable_facts = before_facts.clone();
        self.apply_nullable_condition(condition_expr, false);
        self.lower_scoped_statements(else_branch)?;
        let else_falls = self.current.terminator == IrTerminator::Next;
        let else_facts = self.nullable_facts.clone();
        if self.current.terminator == IrTerminator::Next {
            self.current.terminator = IrTerminator::Jump(after_id);
        }
        self.finish_current()?;

        self.start_block(after_id, "after");
        self.nullable_facts = match (then_falls, else_falls) {
            (true, true) => then_facts
                .into_iter()
                .filter(|(name, fact)| else_facts.get(name) == Some(fact))
                .collect(),
            (true, false) => then_facts,
            (false, true) => else_facts,
            (false, false) => before_facts,
        };
        Ok(())
    }

    fn lower_while(&mut self, condition: &Expr, body: &[Stmt]) -> KuResult<()> {
        let owner_floor = self.scope_owners.len();
        let cond_id = self.next_block("while_cond")?;
        let body_id = self.next_block("while_body")?;
        let backedge_id = self.next_block("while_backedge")?;
        let after_id = self.next_block("while_after")?;
        self.current.terminator = IrTerminator::Jump(cond_id);
        self.finish_current()?;

        self.start_block(cond_id, "while_cond");
        let condition_expr = condition;
        let condition = self.lower_expr(condition_expr)?;
        let before_facts = self.nullable_facts.clone();
        self.current.terminator = IrTerminator::Branch {
            condition,
            then_block: body_id,
            else_block: after_id,
        };
        self.finish_current()?;

        self.start_block(body_id, "while_body");
        self.apply_nullable_condition(condition_expr, true);
        self.loops.push(IrLoopContext {
            break_block: after_id,
            continue_block: backedge_id,
            foreach_block: None,
            handler_floor: self.try_handlers.len(),
            cleanup_floor: self.cleanup_attempts.len(),
            owner_floor,
        });
        let result = self.lower_scoped_statements(body);
        self.loops.pop();
        result?;
        if self.current.terminator == IrTerminator::Next {
            self.current.terminator = IrTerminator::Jump(backedge_id);
        }
        self.finish_current()?;

        self.start_block(backedge_id, "while_backedge");
        self.emit_loop_scope_cleanup(owner_floor)?;
        // Both normal fallthrough and continue retain the same cooperative
        // poll. An abrupt edge must never turn a call-free loop into a spin.
        self.emit_safepoint()?;
        self.current.terminator = IrTerminator::Jump(cond_id);
        self.finish_current()?;

        self.start_block(after_id, "while_after");
        self.nullable_facts = before_facts
            .into_iter()
            .filter(|(name, fact)| self.nullable_facts.get(name) == Some(fact))
            .collect();
        self.emit_loop_scope_cleanup(owner_floor)?;
        Ok(())
    }

    fn lower_for(
        &mut self,
        name: &str,
        iterable: IrExpr,
        body: &[Stmt],
        span: Span,
    ) -> KuResult<()> {
        let element = match &iterable.ty {
            IrType::Array(element) => (**element).clone(),
            IrType::Int => IrType::Int,
            IrType::Unknown => IrType::Unknown,
            other => {
                return Err(KuError::runtime(
                    format!("IR/native for expects array or int but got {other}"),
                    span,
                ));
            }
        };
        let captured_at = self.binding_is_boxed(name, span).then_some(span);
        self.with_local_scope(|lower| {
            lower.lower_for_body(name, element, iterable, body, captured_at)
        })
    }

    fn lower_for_body(
        &mut self,
        name: &str,
        element: IrType,
        iterable: IrExpr,
        body: &[Stmt],
        captured_at: Option<Span>,
    ) -> KuResult<()> {
        // `iterable` has already been lowered into the current block. Put the
        // actual iterator terminator in a fresh header block: the loop backedge
        // must not re-run calls/array construction used to compute the iterable.
        let iter_id = self.next_block("for_iter")?;
        let body_id = self.next_block("for_body")?;
        let backedge_id = self.next_block("for_backedge")?;
        let after_id = self.next_block("for_after")?;
        self.current.terminator = IrTerminator::Jump(iter_id);
        self.finish_current()?;

        self.start_block(iter_id, "for_iter");
        let ir_name = if captured_at.is_some() {
            self.define_local("__ku_for_element", element.clone())
        } else {
            self.define_local(name, element.clone())
        };
        self.current.terminator = IrTerminator::ForEach {
            name: ir_name.clone(),
            iterable,
            body_block: body_id,
            after_block: after_id,
        };
        self.finish_current()?;

        self.start_block(body_id, "for_body");
        // The iterable and hidden ForEach snapshot predate this floor. Their
        // owner survives continue; the emitter retires it at after_id.
        let owner_floor = self.scope_owners.len();
        if let Some(span) = captured_at {
            // Each iteration defines a fresh binding. Move the yielded payload
            // into that iteration's cell, leaving the iterator's slot empty.
            // Only closures that captured this cell keep it after loop cleanup.
            self.push_cell_new(
                name.to_string(),
                element.clone(),
                IrExpr {
                    kind: IrExprKind::Local(ir_name),
                    ty: element,
                },
                span,
            )?;
        }
        self.loops.push(IrLoopContext {
            break_block: after_id,
            continue_block: backedge_id,
            foreach_block: Some(iter_id),
            handler_floor: self.try_handlers.len(),
            cleanup_floor: self.cleanup_attempts.len(),
            owner_floor,
        });
        let result = self.lower_statements(body);
        self.loops.pop();
        result?;
        if self.current.terminator == IrTerminator::Next {
            self.current.terminator = IrTerminator::Jump(backedge_id);
        }
        self.finish_current()?;

        self.start_block(backedge_id, "for_backedge");
        self.emit_loop_scope_cleanup(owner_floor)?;
        self.emit_safepoint()?;
        self.current.terminator = IrTerminator::Jump(iter_id);
        self.finish_current()?;

        self.start_block(after_id, "for_after");
        self.emit_loop_scope_cleanup(owner_floor)?;
        Ok(())
    }

    fn lower_loop_control(&mut self, is_continue: bool, span: Span) -> KuResult<()> {
        let context =
            self.loops.last().cloned().ok_or_else(|| {
                KuError::runtime("break/continue requires an enclosing loop", span)
            })?;

        // Expand only the finally scopes actually crossed by this transfer.
        // Each copy resolves names at the try's lexical entry, not at the exit
        // site (which can contain shadowing body/catch locals). Removing that
        // handler before lowering also prevents an overriding return, fail,
        // break or continue from re-entering the same finally.
        let handlers = self.try_handlers.clone();
        let mut guarded_attempts = HashSet::new();
        let result = (|| {
            for index in (context.handler_floor..handlers.len()).rev() {
                self.try_handlers = handlers[..index].to_vec();
                let Some(scope) = &handlers[index].finally_scope else {
                    continue;
                };
                self.guard_loop_cleanup_escape(
                    context.cleanup_floor,
                    Some(index),
                    &mut guarded_attempts,
                )?;
                self.emit_loop_scope_cleanup(scope.owner_floor)?;
                let aliases = std::mem::replace(&mut self.local_names, scope.aliases.clone());
                let patterns =
                    std::mem::replace(&mut self.pattern_bindings, scope.patterns.clone());
                let finally_owner_floor = self.scope_owners.len();
                let result = self.lower_scoped_statements(&scope.body);
                self.local_names = aliases;
                self.pattern_bindings = patterns;
                result?;
                if self.current.terminator != IrTerminator::Next {
                    return Ok(());
                }
                self.emit_loop_scope_cleanup(finally_owner_floor)?;
            }
            self.guard_loop_cleanup_escape(context.cleanup_floor, None, &mut guarded_attempts)?;
            self.emit_loop_scope_cleanup(context.owner_floor)?;
            self.current.terminator = IrTerminator::Jump(if is_continue {
                context.continue_block
            } else {
                context.break_block
            });
            Ok(())
        })();
        self.try_handlers = handlers;
        result
    }

    fn guard_loop_cleanup_escape(
        &mut self,
        cleanup_floor: usize,
        destination_handler: Option<usize>,
        guarded: &mut HashSet<usize>,
    ) -> KuResult<()> {
        // A nested try's own finally still runs before crossing the attempt's
        // lexical floor. Only the outward transfer is suppressed, never the
        // nested cleanup preceding it. Loops born inside this attempt remain
        // ordinary local control and are excluded by cleanup_floor.
        for index in (cleanup_floor..self.cleanup_attempts.len()).rev() {
            let attempt = self.cleanup_attempts[index].clone();
            if destination_handler.is_some_and(|index| index >= attempt.handler_floor) {
                break;
            }
            if !guarded.insert(index) {
                continue;
            }
            let ordinary = self.next_block("loop_cleanup_escape")?;
            self.current.terminator = IrTerminator::Branch {
                condition: IrExpr {
                    kind: IrExprKind::Local(attempt.reason),
                    ty: IrType::Bool,
                },
                then_block: attempt.finish_block,
                else_block: ordinary,
            };
            self.finish_current()?;
            self.start_block(ordinary, "loop_cleanup_escape");
        }
        Ok(())
    }

    fn record_scope_owner(&mut self, instruction: &IrInst) {
        if let IrInst::Temp { id, ty, value } = instruction {
            if matches!(value.kind, IrExprKind::Index { .. }) && ir_type_is_owned(ty) {
                // Record provenance at the definition, preserving evaluation
                // order and bounds checks even when a later argument fails.
                let root = borrow_temporary_owner(value, 0, &self.index_roots).cloned();
                self.index_roots.insert(*id, root);
            }
        }
        let name = match instruction {
            IrInst::Temp { id, ty, .. } | IrInst::BindOk { id, ty, .. } if ir_type_is_owned(ty) => {
                format!("%t{}", id.0)
            }
            IrInst::Let { name, ty, .. } if ir_type_is_owned(ty) => name.clone(),
            IrInst::BindError { name, .. } | IrInst::CellNew { name, .. } => name.clone(),
            _ => return,
        };
        self.scope_owners.push(name);
    }

    fn emit_loop_scope_cleanup(&mut self, floor: usize) -> KuResult<()> {
        if floor == self.scope_owners.len() {
            return Ok(());
        }
        // These are compiler metadata strings, not runtime reads or moves.
        // The emitter filters its existing OwnedLocal table, including borrowed
        // aliases and moved-from slots, and clears each released owner in place.
        let args = self.scope_owners[floor..]
            .iter()
            .map(|name| IrExpr {
                kind: IrExprKind::Literal(format!("\"{name}\"")),
                ty: IrType::Str,
            })
            .collect();
        emit_ir_instruction!(
            self,
            IrInst::Expr(IrExpr {
                ty: IrType::Void,
                kind: IrExprKind::Call {
                    callee: Box::new(IrExpr {
                        kind: IrExprKind::Local("__ku_loop_scope_cleanup".into()),
                        ty: IrType::Function,
                    }),
                    args,
                    kind: IrCallKind::Intrinsic("__ku_loop_scope_cleanup".into()),
                },
            })
        );
        Ok(())
    }

    fn retire_foreach_before_try_transfer(&mut self, loop_floor: usize) -> KuResult<bool> {
        let mut crossed = self.loops[loop_floor..].iter().filter_map(|context| {
            context
                .foreach_block
                .map(|block| (block, context.owner_floor))
        });
        let Some((first, owner_floor)) = crossed.next() else {
            return Ok(false);
        };
        let blocks = std::iter::once(first)
            .chain(crossed.map(|(block, _)| block))
            .map(|block| IrExpr {
                kind: IrExprKind::Literal(block.0.to_string()),
                ty: IrType::Int,
            })
            .collect();
        // This transfer bypasses the ordinary for_after block. Release body
        // owners and retire the snapshots before the destination can re-enter
        // these loop sites. Loops enclosing the handler remain active.
        self.emit_loop_scope_cleanup(owner_floor)?;
        emit_ir_instruction!(
            self,
            IrInst::Expr(intrinsic_expr("__ku_retire_foreach", blocks, IrType::Void))
        );
        Ok(true)
    }

    fn lower_try(
        &mut self,
        body: &[Stmt],
        catch_name: &Option<String>,
        catch_body: &[Stmt],
        finally_body: &[Stmt],
    ) -> KuResult<()> {
        let catch_id = (!catch_body.is_empty() || catch_name.is_some())
            .then(|| self.next_block("catch"))
            .transpose()?;
        let finally_id = (!finally_body.is_empty())
            .then(|| self.next_block("finally"))
            .transpose()?;
        let finally_err_id = (!finally_body.is_empty())
            .then(|| self.next_block("finally_err"))
            .transpose()?;
        let finally_return_id = (!finally_body.is_empty())
            .then(|| self.next_block("finally_return"))
            .transpose()?;
        let after_id = self.next_block("try_after")?;
        let error_block = catch_id.or(finally_err_id).unwrap_or(after_id);
        let error_name = format!("__ku_error_{}", after_id.0);
        let return_name =
            (self.return_type != IrType::Void).then(|| format!("__ku_return_{}", after_id.0));
        let return_reason = finally_return_id.map(|_| format!("__ku_return_reason_{}", after_id.0));
        // The handler's shared bare Error owner must dominate every error edge.
        // A lazy declaration at the first lowered fail/? can live in a dead
        // finally copy while another reachable copy only stores into the slot.
        // Initialize here so CFG pruning cannot remove the sole declaration,
        // and every Result payload still shares one zeroed KuError owner.
        let error_ty = error_ir_type();
        self.locals.insert(error_name.clone(), error_ty.clone());
        emit_ir_instruction!(
            self,
            IrInst::Let {
                name: error_name.clone(),
                ty: error_ty.clone(),
                value: zero_expr(error_ty),
            }
        );
        if let Some(name) = &return_name {
            self.locals.insert(name.clone(), self.return_type.clone());
            emit_ir_instruction!(
                self,
                IrInst::Let {
                    name: name.clone(),
                    ty: self.return_type.clone(),
                    value: zero_expr(self.return_type.clone()),
                }
            );
        }
        if let Some(name) = &return_reason {
            self.locals.insert(name.clone(), IrType::Bool);
            emit_ir_instruction!(
                self,
                IrInst::Let {
                    name: name.clone(),
                    ty: IrType::Bool,
                    value: zero_expr(IrType::Bool),
                }
            );
        }
        let finally_scope = (!finally_body.is_empty()).then(|| {
            Rc::new(IrFinallyScope {
                body: finally_body.to_vec(),
                aliases: self.local_names.clone(),
                patterns: self.pattern_bindings.clone(),
                // Error and pending-return owners belong to the enclosing try,
                // not its body/catch, and must survive until finally resolves.
                owner_floor: self.scope_owners.len(),
            })
        });
        emit_ir_instruction!(
            self,
            IrInst::BeginTry {
                catch_block: catch_id,
                finally_block: finally_id,
                after_block: after_id,
            }
        );
        self.try_handlers.push(IrTryHandler {
            error_block,
            error_name: error_name.clone(),
            loop_floor: self.loops.len(),
            return_block: finally_return_id,
            return_name: return_name.clone(),
            return_reason: return_reason.clone(),
            finally_scope: finally_scope.clone(),
        });
        let body_result = self.lower_scoped_statements(body);
        self.try_handlers.pop();
        body_result?;
        if self.current.terminator == IrTerminator::Next {
            emit_ir_instruction!(self, IrInst::EndTry);
            self.current.terminator = IrTerminator::Jump(finally_id.unwrap_or(after_id));
        }
        self.finish_current()?;

        if let Some(catch_id) = catch_id {
            self.start_block(catch_id, "catch");
            self.with_local_scope(|lower| {
                if let Some(name) = catch_name {
                    let name = lower.define_local(name, error_ir_type());
                    emit_ir_instruction!(
                        lower,
                        IrInst::BindError {
                            name,
                            result: IrExpr {
                                kind: IrExprKind::Local(error_name.clone()),
                                ty: lower
                                    .locals
                                    .get(&error_name)
                                    .cloned()
                                    .unwrap_or_else(|| IrType::Result(Box::new(IrType::Null))),
                            },
                        }
                    );
                }
                if let Some(finally_err_id) = finally_err_id {
                    lower.try_handlers.push(IrTryHandler {
                        error_block: finally_err_id,
                        error_name: error_name.clone(),
                        loop_floor: lower.loops.len(),
                        return_block: finally_return_id,
                        return_name: return_name.clone(),
                        return_reason: return_reason.clone(),
                        finally_scope: finally_scope.clone(),
                    });
                }
                let result = lower.lower_statements(catch_body);
                if finally_err_id.is_some() {
                    lower.try_handlers.pop();
                }
                result
            })?;
            if self.current.terminator == IrTerminator::Next {
                self.current.terminator = IrTerminator::Jump(finally_id.unwrap_or(after_id));
            }
            self.finish_current()?;
        }

        if let Some(finally_id) = finally_id {
            self.start_block(finally_id, "finally");
            self.lower_scoped_statements(finally_body)?;
            if self.current.terminator == IrTerminator::Next {
                self.current.terminator = IrTerminator::Jump(after_id);
            }
            self.finish_current()?;
        }

        if let Some(finally_err_id) = finally_err_id {
            self.start_block(finally_err_id, "finally_err");
            self.lower_scoped_statements(finally_body)?;
            if self.current.terminator == IrTerminator::Next {
                let result = IrExpr {
                    kind: IrExprKind::Local(error_name.clone()),
                    ty: self
                        .locals
                        .get(&error_name)
                        .cloned()
                        .unwrap_or_else(|| IrType::Result(Box::new(IrType::Null))),
                };
                self.current.terminator = self.err_terminator(result)?;
            }
            self.finish_current()?;
        }

        if let (Some(finally_return_id), Some(reason)) = (finally_return_id, return_reason) {
            let finish_block = self.next_block("finally_return_finish")?;
            self.start_block(finally_return_id, "finally_return");
            self.cleanup_attempts.push(IrCleanupAttempt {
                handler_floor: self.try_handlers.len(),
                reason: reason.clone(),
                finish_block,
            });
            let result = self.lower_scoped_statements(finally_body);
            self.cleanup_attempts.pop();
            result?;
            if self.current.terminator == IrTerminator::Next {
                self.current.terminator = IrTerminator::Jump(finish_block);
            }
            self.finish_current()?;

            // An escaping cleanup outcome joins the same finish as normal
            // completion. Pop this attempt first so forwarding cannot reenter
            // its own finally, and preserve the original pending reason.
            self.start_block(finish_block, "finally_return_finish");
            let value = return_name.as_ref().map(|name| IrExpr {
                kind: IrExprKind::Local(name.clone()),
                ty: self.return_type.clone(),
            });
            self.current.terminator = self.return_with_reason(
                value,
                IrExpr {
                    kind: IrExprKind::Local(reason),
                    ty: IrType::Bool,
                },
            )?;
            self.finish_current()?;
        }

        self.start_block(after_id, "try_after");
        Ok(())
    }

    fn lower_lvalue(&mut self, target: &AssignTarget) -> KuResult<IrLValue> {
        match target {
            AssignTarget::Variable(name) => {
                Ok(IrLValue::Local(self.local_ir_name(name).to_string()))
            }
            AssignTarget::Index { target, index } => Ok(IrLValue::Index {
                // A field-held array is a writable place, not a value read.
                // lower_expr would clone its field and silently store into that
                // temporary instead of updating the containing struct.
                target: self.lower_lvalue_target_expr(target)?,
                index: self.lower_expr(index)?,
            }),
            AssignTarget::Field { target, name } => Ok(IrLValue::Field {
                target: self.lower_lvalue_target_expr(target)?,
                name: name.clone(),
            }),
        }
    }

    fn lower_lvalue_cached(&mut self, target: &AssignTarget) -> KuResult<IrLValue> {
        match target {
            AssignTarget::Variable(name) => {
                Ok(IrLValue::Local(self.local_ir_name(name).to_string()))
            }
            AssignTarget::Index { target, index } => {
                // Preserve the container as a place. Materializing an owned array
                // local here would move it into a temp and clear the actual
                // assignment root. Only index expressions need caching.
                let target = self.lower_lvalue_target_expr_cached(target)?;
                let index = self.lower_expr(index)?;
                let index = self.emit_temp(index)?;
                Ok(IrLValue::Index { target, index })
            }
            AssignTarget::Field { target, name } => Ok(IrLValue::Field {
                target: self.lower_lvalue_target_expr_cached(target)?,
                name: name.clone(),
            }),
        }
    }

    fn lvalue_read_expr(&self, target: &IrLValue) -> IrExpr {
        match target {
            IrLValue::Local(name) => IrExpr {
                kind: IrExprKind::Local(name.clone()),
                ty: self.locals.get(name).cloned().unwrap_or(IrType::Unknown),
            },
            IrLValue::Index { target, index } => IrExpr {
                ty: match &target.ty {
                    IrType::Array(element) => *element.clone(),
                    _ => IrType::Unknown,
                },
                kind: IrExprKind::Index {
                    target: Box::new(target.clone()),
                    index: Box::new(index.clone()),
                },
            },
            IrLValue::Field { target, name } => self
                .object_record_field_read(target, name)
                .unwrap_or_else(|| IrExpr {
                    ty: self.field_type(&target.ty, name),
                    kind: IrExprKind::Field {
                        target: Box::new(target.clone()),
                        name: name.clone(),
                    },
                }),
        }
    }

    /// Desugar a backtick template string into `lit + str(expr) + lit + ...`,
    /// mirroring the interpreter's `eval_template` exactly: literal text keeps every
    /// escape except `\{` -> `{` and `\}` -> `}`, and each `{expr}` becomes
    /// `str(<parsed expr>)` (native `str` == the interpreter's `value.to_string()`).
    /// Interpolations whose type `str()` can't render (e.g. a struct) fail loudly at
    /// build time rather than silently, upholding native==interpreter.
    fn lower_template_string(&mut self, raw: &str, span: Span) -> KuResult<IrExpr> {
        // Keep only one shallow synthetic part at a time. A left-associated
        // source AST would have interpolation-count depth before lower_expr
        // could spend its work budget, including recursive destruction on Err.
        // This is still the existing pairwise concat ABI, not a linear builder
        // or a byte/RSS allocation bound.
        let mut accumulator: Option<IrExpr> = None;
        let mut chars = raw.chars().peekable();
        while let Some(&first) = chars.peek() {
            // Admit staging before collecting or parsing this part, rather
            // than collecting all interpolations before the first refusal.
            self.budget.borrow_mut().spend(1, span)?;
            let part = if first == '{' {
                chars.next();
                let mut source = String::new();
                let mut found_end = false;
                while let Some(inner) = chars.next() {
                    if inner == '\\' {
                        if let Some(next) = chars.next() {
                            source.push('\\');
                            source.push(next);
                        }
                        continue;
                    }
                    if inner == '}' {
                        found_end = true;
                        break;
                    }
                    source.push(inner);
                }
                if !found_end {
                    return Err(KuError::runtime(
                        "unterminated template interpolation",
                        span,
                    ));
                }
                if source.trim().is_empty() {
                    return Err(KuError::runtime("empty template interpolation", span));
                }
                let tokens = crate::lexer::Lexer::new(&source).tokenize()?;
                let expr = crate::parser::Parser::new(tokens).parse_expression_only()?;
                crate::ast::reject_compiled_async_expression(
                    &expr,
                    "async/await is not supported by IR/native lowering yet",
                )?;
                // Retain ordinary str(...) resolution/conversion and all of
                // its argument ownership, borrow-root and safepoint handling.
                Expr::new(
                    ExprKind::Call {
                        callee: Box::new(Expr::new(ExprKind::Variable("str".to_string()), span)),
                        args: vec![expr],
                    },
                    span,
                )
            } else {
                let mut text = String::new();
                while let Some(&next) = chars.peek() {
                    if next == '{' {
                        break;
                    }
                    chars.next();
                    if next == '\\' {
                        match chars.next() {
                            Some(escaped @ ('{' | '}')) => text.push(escaped),
                            Some(escaped) => {
                                text.push('\\');
                                text.push(escaped);
                            }
                            None => text.push('\\'),
                        }
                    } else {
                        text.push(next);
                    }
                }
                Expr::new(ExprKind::Literal(Literal::String(text)), span)
            };
            accumulator = Some(if let Some(mut left) = accumulator {
                // Pay for the synthetic Add before its snapshot/IR creation,
                // preserving the ordinary binary expression's LHS-before-RHS
                // sequence. A later ? or timeout still uses existing cleanup.
                self.budget.borrow_mut().spend(1, span)?;
                if !is_pure_append_argument(&part, "") {
                    if left.ty == IrType::Str {
                        left = self.snapshot_receiver_before_effects(left, true)?;
                    } else if !ir_type_is_owned(&left.ty) {
                        left = self.emit_temp(left)?;
                    }
                }
                let right = self.lower_expr(&part)?;
                let ty = binary_type(BinaryOp::Add, &left.ty, &right.ty);
                self.emit_temp(IrExpr {
                    kind: IrExprKind::Binary {
                        left: Box::new(left),
                        op: BinaryOp::Add,
                        right: Box::new(right),
                    },
                    ty,
                })?
            } else {
                self.lower_expr(&part)?
            });
        }
        match accumulator {
            Some(value) => Ok(value),
            None => self.lower_expr(&Expr::new(
                ExprKind::Literal(Literal::String(String::new())),
                span,
            )),
        }
    }

    /// Lower the target of a value-position field read. A nested `Field` is built
    /// as an in-place projection (no `emit_temp`, so no whole-struct move); any
    /// other base (a variable — which may need a cell load — a call result, etc.)
    /// is lowered normally.
    fn lower_field_target(&mut self, expr: &Expr) -> KuResult<IrExpr> {
        if let ExprKind::Field { target, name } = &expr.kind {
            // Only build an in-place projection when the target is statically a
            // user struct — reading a field of a struct is a member access, whereas
            // a field of an object / string-map is a runtime lookup that must go
            // through the normal lowering. Peek the type without lowering to avoid
            // lowering the target twice.
            if matches!(self.static_place_type(target), Some(IrType::Named(ref n)) if self.layouts.structs.iter().any(|s| &s.name == n))
            {
                let base = self.lower_field_target(target)?;
                let ty = self.field_type(&base.ty, name);
                return Ok(IrExpr {
                    kind: IrExprKind::Field {
                        target: Box::new(base),
                        name: name.clone(),
                    },
                    ty,
                });
            }
        }
        self.lower_expr(expr)
    }

    /// Supply a literal's array type without evaluating the destination place.
    fn static_assignment_array_type(&self, target: &AssignTarget) -> Option<IrType> {
        let ty = match target {
            AssignTarget::Variable(name) => self.locals.get(self.local_ir_name(name))?.clone(),
            AssignTarget::Field { target, name } => {
                self.field_type(&self.static_place_type(target)?, name)
            }
            AssignTarget::Index { target, .. } => match self.static_place_type(target)? {
                IrType::Array(element) => *element,
                _ => return None,
            },
        };
        match &ty {
            IrType::Array(element) if **element != IrType::Unknown => Some(ty),
            _ => None,
        }
    }

    /// The readable type of a literal or plain place, without emitting anything.
    /// Cells expose their payload type here; taking a snapshot is a separate step.
    fn static_place_type(&self, expr: &Expr) -> Option<IrType> {
        match &expr.kind {
            ExprKind::Literal(literal) => Some(literal_type(literal)),
            ExprKind::Variable(name) => self
                .pattern_bindings
                .get(name)
                .map(|value| value.ty.clone())
                .or_else(|| {
                    let name = self.local_ir_name(name);
                    self.locals
                        .get(name)
                        .or_else(|| self.captures.get(name))
                        .cloned()
                })
                .map(|ty| match ty {
                    IrType::Cell(inner) => *inner,
                    other => other,
                })
                .map(
                    |ty| match (&ty, self.nullable_facts.get(self.local_ir_name(name))) {
                        (IrType::Nullable(inner), Some(true)) => *inner.clone(),
                        (IrType::Nullable(_), Some(false)) => IrType::Null,
                        _ => ty,
                    },
                ),
            ExprKind::Field { target, name } => {
                let target_ty = self.static_place_type(target)?;
                Some(self.field_type(&target_ty, name))
            }
            ExprKind::Index { target, .. } => match self.static_place_type(target)? {
                IrType::Array(element) => Some(*element),
                _ => None,
            },
            _ => None,
        }
    }

    fn lower_lvalue_target_expr(&mut self, expr: &Expr) -> KuResult<IrExpr> {
        match &expr.kind {
            ExprKind::Variable(_) => self.lower_expr(expr),
            ExprKind::Field { target, name } => {
                let target = self.lower_lvalue_target_expr(target)?;
                if name == "headers" && target.ty == IrType::Named(HTTP_RESPONSE_TYPE.into()) {
                    self.emit_temp(intrinsic_expr(
                        "__ku_http_response_headers_prepare",
                        vec![target.clone()],
                        IrType::Null,
                    ))?;
                }
                if let Some(read) = self.object_record_field_read(&target, name) {
                    return self.emit_temp(read);
                }
                let ty = self.field_type(&target.ty, name);
                Ok(IrExpr {
                    kind: IrExprKind::Field {
                        target: Box::new(target),
                        name: name.clone(),
                    },
                    ty,
                })
            }
            ExprKind::Index { target, index } => {
                // Keep an indexed projection as a place instead of lowering it to
                // a value copy. The C backend can then address the real array slot
                // for targets such as `values[i].field` and nested indexes.
                let target = self.lower_lvalue_target_expr(target)?;
                let index = self.lower_expr(index)?;
                let ty = match &target.ty {
                    IrType::Array(element) => *element.clone(),
                    _ => IrType::Unknown,
                };
                Ok(IrExpr {
                    kind: IrExprKind::Index {
                        target: Box::new(target),
                        index: Box::new(index),
                    },
                    ty,
                })
            }
            _ => self.lower_expr(expr),
        }
    }

    /// Cached variant used by compound assignment. It preserves every container
    /// projection as an addressable place while materializing each user-supplied
    /// index exactly once. In particular, it never moves an owned array root into
    /// a temporary merely to cache its header.
    fn lower_lvalue_target_expr_cached(&mut self, expr: &Expr) -> KuResult<IrExpr> {
        match &expr.kind {
            ExprKind::Variable(_) => self.lower_expr(expr),
            ExprKind::Field { target, name } => {
                let target = self.lower_lvalue_target_expr_cached(target)?;
                if name == "headers" && target.ty == IrType::Named(HTTP_RESPONSE_TYPE.into()) {
                    self.emit_temp(intrinsic_expr(
                        "__ku_http_response_headers_prepare",
                        vec![target.clone()],
                        IrType::Null,
                    ))?;
                }
                if let Some(read) = self.object_record_field_read(&target, name) {
                    return self.emit_temp(read);
                }
                let ty = self.field_type(&target.ty, name);
                Ok(IrExpr {
                    kind: IrExprKind::Field {
                        target: Box::new(target),
                        name: name.clone(),
                    },
                    ty,
                })
            }
            ExprKind::Index { target, index } => {
                let target = self.lower_lvalue_target_expr_cached(target)?;
                let index = self.lower_expr(index)?;
                let index = self.emit_temp(index)?;
                let ty = match &target.ty {
                    IrType::Array(element) => *element.clone(),
                    _ => IrType::Unknown,
                };
                Ok(IrExpr {
                    kind: IrExprKind::Index {
                        target: Box::new(target),
                        index: Box::new(index),
                    },
                    ty,
                })
            }
            _ => self.lower_expr(expr),
        }
    }

    /// Lower a `fail` payload. An object literal `{domain, code, message}` becomes
    /// a native `__ku_error_make` intrinsic (a fixed three-KuString `KuError`),
    /// not a generic object — so Error stays representable without dynamic objects.
    /// String messages remain strings here so every backend can represent them;
    /// direct/try lowering tells its backend that this is `fail`, not `err`.
    /// An existing Error keeps its original domain and code.
    fn lower_error_expr(&mut self, value: &Expr) -> KuResult<IrExpr> {
        if let Some(InlineErrorFields {
            fields,
            layout_order: [domain, code, message],
        }) = inline_error_fields(value)
        {
            // Freeze fields in source order before rearranging the Error ABI.
            let mut values = Vec::with_capacity(fields.len());
            for (_, value) in fields {
                let value = self.lower_expr(value)?;
                values.push(self.emit_temp(value)?);
            }
            return Ok(IrExpr {
                kind: IrExprKind::Call {
                    callee: Box::new(IrExpr {
                        kind: IrExprKind::Local("__ku_error_make".to_string()),
                        ty: IrType::Function,
                    }),
                    args: vec![
                        values[domain].clone(),
                        values[code].clone(),
                        values[message].clone(),
                    ],
                    kind: IrCallKind::Intrinsic("__ku_error_make".to_string()),
                },
                ty: error_ir_type(),
            });
        }
        self.lower_expr(value)
    }

    /// Stage 8a: lower a native HTTP server method call. `get/post/put/del`
    /// register an exact-path route (method + path + handler closure); `listen`
    /// runs the single-threaded accept loop. The handler is lowered with an
    /// expected `(req) -> _` function type so an unannotated `req` parameter is
    /// filled with the synthetic request struct type (matching how the checker
    /// types `req`); a `fn()` handler simply ignores the expected parameter.
    fn lower_http_server_method(
        &mut self,
        server: IrExpr,
        method: &str,
        args: &[Expr],
        span: Span,
    ) -> KuResult<IrExpr> {
        if method == "bind" {
            return Err(KuError::runtime(
                "http service bind/listener run/close are interpreter-only; the native C backend supports app.listen(address)",
                span,
            ));
        }
        if method == "listen" {
            if args.len() != 1 {
                return Err(KuError::runtime(
                    format!(
                        "http service listen expects 1 argument but got {}",
                        args.len()
                    ),
                    span,
                ));
            }
            let address = self.lower_expr(&args[0])?;
            return self.emit_temp(IrExpr {
                kind: IrExprKind::Call {
                    callee: Box::new(IrExpr {
                        kind: IrExprKind::Local("__ku_http_listen".to_string()),
                        ty: IrType::Function,
                    }),
                    args: vec![server, address],
                    kind: IrCallKind::Intrinsic("__ku_http_listen".to_string()),
                },
                ty: IrType::Result(Box::new(IrType::Null)),
            });
        }
        if args.len() != 2 {
            return Err(KuError::runtime(
                format!(
                    "http service {method} expects 2 arguments but got {}",
                    args.len()
                ),
                span,
            ));
        }
        let path = self.lower_expr(&args[0])?;
        let expected = IrType::Closure {
            params: vec![IrType::Named(HTTP_REQUEST_TYPE.to_string())],
            param_modes: vec![ParamMode::Owned],
            ret: Box::new(IrType::Unknown),
        };
        let handler = self.lower_expr_with_expected(&args[1], Some(&expected))?;
        let (arity, response_abi) = match &handler.ty {
            IrType::Closure {
                params,
                param_modes,
                ret,
            } => {
                if params.len() > 1
                    || param_modes.len() != params.len()
                    || params
                        .first()
                        .is_some_and(|ty| *ty != IrType::Named(HTTP_REQUEST_TYPE.into()))
                {
                    return Err(KuError::runtime(
                        "native HTTP handler parameter ABI requires zero parameters or one owned/View HttpRequest",
                        args[1].span,
                    ));
                }
                // Keep the callable's actual return type. Only HTTP dispatch
                // adapts structural objects; standalone calls still return an
                // ordinary owned object with the same inference and ABI.
                let abi = match ret.as_ref() {
                    IrType::Named(name) if name == "__ku_object" => 3,
                    IrType::Result(inner) if matches!(inner.as_ref(),IrType::Named(name) if name=="__ku_object") => {
                        4
                    }
                    IrType::Named(name) if name == "__ku_value" => 5,
                    IrType::Result(inner) if matches!(inner.as_ref(),IrType::Named(name) if name=="__ku_value") => {
                        6
                    }
                    IrType::Named(name) if name == HTTP_RESPONSE_TYPE => 0,
                    IrType::Result(inner) if matches!(inner.as_ref(),IrType::Named(name) if name==HTTP_RESPONSE_TYPE) => {
                        1
                    }
                    _ => {
                        return Err(KuError::runtime(
                            "native HTTP handler return type must have a supported HttpResponse, object or checked dynamic-value ABI, optionally wrapped in Result",
                            args[1].span,
                        ));
                    }
                };
                (
                    if param_modes.first() == Some(&ParamMode::View) {
                        2
                    } else {
                        params.len()
                    },
                    abi,
                )
            }
            _ => {
                return Err(KuError::runtime(
                    format!("http service {method} handler must be a function"),
                    args[1].span,
                ))
            }
        };
        let http_method = match method {
            "get" => "GET",
            "post" => "POST",
            "put" => "PUT",
            "del" => "DELETE",
            _ => "GET",
        };
        let intrinsic = format!("__ku_http_route:{http_method}:{arity}:{response_abi}");
        self.emit_temp(IrExpr {
            kind: IrExprKind::Call {
                callee: Box::new(IrExpr {
                    kind: IrExprKind::Local(intrinsic.clone()),
                    ty: IrType::Function,
                }),
                args: vec![server, path, handler],
                kind: IrCallKind::Intrinsic(intrinsic),
            },
            ty: IrType::Null,
        })
    }

    fn is_http_module_root(&self, expression: &Expr) -> bool {
        matches!(&expression.kind, ExprKind::Variable(name) if name == "http")
            && self.static_place_type(expression).is_none()
            && !self.signatures.contains_key("http")
    }

    fn field_type(&self, target: &IrType, field_name: &str) -> IrType {
        let IrType::Named(struct_name) = target else {
            return IrType::Unknown;
        };
        if let Some(table) = http_constant_object_table(struct_name) {
            return if crate::stdlib::http::constant_code(table, field_name).is_some() {
                IrType::Int
            } else {
                IrType::Unknown
            };
        }
        if struct_name == "__ku_error_type" && matches!(field_name, "domain" | "code" | "message") {
            return IrType::Str;
        }
        if struct_name == TIME_TYPE || struct_name == DURATION_TYPE {
            return match field_name {
                "kind" => IrType::Str,
                "millis" => IrType::Int,
                _ => IrType::Unknown,
            };
        }
        if struct_name == "__ku_http_client_config" {
            return match field_name {
                "kind" => IrType::Str,
                "timeout_ms" | "max_body_bytes" | "max_idle_connections" => IrType::Int,
                _ => IrType::Unknown,
            };
        }
        if struct_name == "__ku_calendar_date" {
            return match field_name {
                "kind" => IrType::Str,
                "year" | "month" | "day" => IrType::Int,
                _ => IrType::Unknown,
            };
        }
        if struct_name == "__ku_calendar_parts" {
            return match field_name {
                "kind" | "zone" => IrType::Str,
                "year" | "month" | "day" | "hour" | "minute" | "second" | "millis" | "weekday" => {
                    IrType::Int
                }
                _ => IrType::Unknown,
            };
        }
        if struct_name == HTTP_REQUEST_TYPE && matches!(field_name, "method" | "path" | "body") {
            return IrType::Str;
        }
        if struct_name == HTTP_RESPONSE_TYPE {
            return match field_name {
                "status" => IrType::Int,
                "body" => IrType::Str,
                "headers" => IrType::Named("__ku_http_headers".into()),
                _ => IrType::Unknown,
            };
        }
        // Stage 8b: `req.params` / `req.query` / `req.headers` are dynamic string
        // maps backed by the native `KuObject` ABI. Typing them as `__ku_object`
        // lets `req.query.get_or(...)` dispatch and marks the program as using the
        // object runtime (see `program_uses_object`).
        if struct_name == HTTP_REQUEST_TYPE && matches!(field_name, "params" | "query" | "headers")
        {
            return IrType::Named("__ku_object".to_string());
        }
        self.layouts
            .structs
            .iter()
            .find(|layout| layout.name == *struct_name)
            .and_then(|layout| layout.fields.iter().find(|field| field.name == field_name))
            .map(|field| field.ty.clone())
            .unwrap_or(IrType::Unknown)
    }

    fn is_payloadless_enum(&self, ty: &IrType) -> bool {
        let IrType::Named(name) = ty else {
            return false;
        };
        let Some(name) = enum_type_name(name) else {
            return false;
        };
        self.layouts.enums.iter().any(|layout| {
            layout.name == name
                && layout
                    .variants
                    .iter()
                    .all(|variant| variant.fields.is_empty())
        })
    }

    fn comparison_needs_context(expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Array(items) => {
                items.is_empty() || items.iter().any(Self::comparison_needs_context)
            }
            ExprKind::Call { callee, args } if args.len() == 1 => {
                matches!(&callee.kind, ExprKind::Variable(name) if name == "err"
                    || (name == "ok" && Self::comparison_needs_context(&args[0])))
            }
            _ => false,
        }
    }

    // Learn a missing element or success type without executing the RHS or
    // changing operand evaluation order. An untyped peer supplies no evidence.
    fn comparison_context(&self, expr: &Expr) -> Option<IrType> {
        match &expr.kind {
            ExprKind::Array(items) => items
                .iter()
                .find_map(|item| self.comparison_context(item))
                .map(|ty| IrType::Array(Box::new(ty))),
            ExprKind::Call { callee, args }
                if args.len() == 1
                    && matches!(&callee.kind, ExprKind::Variable(name) if name == "ok"
                        && !self.signatures.contains_key(name)
                        && self.static_place_type(callee).is_none()) =>
            {
                Some(IrType::Result(Box::new(self.comparison_context(&args[0])?)))
            }
            _ => self
                .borrow_projection_type(expr)
                .filter(|ty| *ty != IrType::Unknown),
        }
    }

    // Both sides may lack a concrete payload (e.g. [] == [[]] or two
    // failures). Unify only the constructors. Null occupies an unused slot
    // until a nested constructor refines it. No active value may enter a
    // placeholder, and the normal lowering still evaluates every argument.
    fn vacant_comparison_shape(&self, expr: &Expr, slot: &mut IrType) -> bool {
        match &expr.kind {
            ExprKind::Array(items) => {
                if *slot == IrType::Null {
                    *slot = IrType::Array(Box::new(IrType::Null));
                }
                let IrType::Array(inner) = slot else {
                    return false;
                };
                items
                    .iter()
                    .all(|item| self.vacant_comparison_shape(item, inner))
            }
            ExprKind::Call { callee, args } if args.len() == 1 => {
                let ExprKind::Variable(name) = &callee.kind else {
                    return false;
                };
                if !matches!(name.as_str(), "ok" | "err")
                    || self.signatures.contains_key(name)
                    || self.static_place_type(callee).is_some()
                {
                    return false;
                }
                if *slot == IrType::Null {
                    *slot = IrType::Result(Box::new(IrType::Null));
                }
                let IrType::Result(inner) = slot else {
                    return false;
                };
                name == "err" || self.vacant_comparison_shape(&args[0], inner)
            }
            _ => false,
        }
    }

    fn captured_comparison_operand(&self, expr: &IrExpr) -> bool {
        let place = match &expr.kind {
            IrExprKind::Call {
                kind: IrCallKind::Intrinsic(name),
                args,
                ..
            } if name == "__ku_nullable_get" && args.len() == 1 => &args[0],
            _ => expr,
        };
        if !matches!(place.kind, IrExprKind::CellLoad(_)) || !ir_type_is_owned(&expr.ty) {
            return false;
        }
        match &expr.ty {
            IrType::Array(_) | IrType::Result(_) | IrType::Nullable(_) => true,
            IrType::Named(name) => {
                name == "__ku_object"
                    || enum_type_name(name).is_some()
                    || self
                        .layouts
                        .structs
                        .iter()
                        .any(|layout| &layout.name == name)
            }
            _ => false,
        }
    }

    fn object_record_field_read(&self, target: &IrExpr, name: &str) -> Option<IrExpr> {
        if !matches!(&target.ty,IrType::Named(marker) if matches!(marker.as_str(),"__ku_calendar_date"|"__ku_calendar_parts"|"__ku_http_client_config"))
        {
            return None;
        }
        let ty = self.field_type(&target.ty, name);
        Some(intrinsic_expr(
            if target.ty == IrType::Named("__ku_http_client_config".into()) {
                if ty == IrType::Str {
                    "__ku_http_client_config_field_str"
                } else {
                    "__ku_http_client_config_field_int"
                }
            } else if ty == IrType::Str {
                "__ku_calendar_field_str"
            } else {
                "__ku_calendar_field_int"
            },
            vec![
                target.clone(),
                IrExpr {
                    kind: IrExprKind::Literal(format!("{name:?}")),
                    ty: IrType::Str,
                },
            ],
            ty,
        ))
    }

    /// Reuse storage only in an exact local/cell self-push assignment. The
    /// general array.push operation remains pure. The shared AST predicate
    /// rules out callbacks, fallible calls and references to this receiver, so
    /// lowering the argument first cannot change the receiver snapshot. A cell
    /// payload is cleared by the reuse helper before the following CellStore,
    /// which then stores the returned sole owner into that same cell.
    fn lower_local_array_append(&mut self, name: &str, expr: &Expr) -> KuResult<Option<IrExpr>> {
        let cell = self.assignment_cell(name);
        let ty = match cell.as_ref().map(|cell| &cell.ty) {
            Some(IrType::Cell(inner)) => (**inner).clone(),
            Some(_) => IrType::Unknown,
            None => self
                .locals
                .get(self.local_ir_name(name))
                .cloned()
                .unwrap_or(IrType::Unknown),
        };
        if !matches!(ty, IrType::Array(_)) {
            return Ok(None);
        }
        let ExprKind::Call { callee, args } = &expr.kind else {
            return Ok(None);
        };
        let ExprKind::Field {
            target,
            name: method,
        } = &callee.kind
        else {
            return Ok(None);
        };
        if method != "push"
            || !matches!(&target.kind, ExprKind::Variable(receiver) if receiver == name)
            || args.len() != 1
            || !is_pure_append_argument(&args[0], name)
        {
            return Ok(None);
        }
        let mut value = self.lower_expr(&args[0])?;
        // As with ordinary push, the appended value is cloned, not consumed.
        // Fresh owned rvalues need a cleanup temp, while places stay borrowed.
        if ir_type_is_owned(&value.ty) && !ir_expr_is_place(&value) {
            value = self.emit_temp(value)?;
        }
        let receiver = cell.map_or_else(
            || IrExpr {
                kind: IrExprKind::Local(self.local_ir_name(name).to_string()),
                ty: ty.clone(),
            },
            |cell| IrExpr {
                kind: IrExprKind::CellLoad(Box::new(cell)),
                ty: ty.clone(),
            },
        );
        self.emit_collection_reuse("__ku_array_push_reuse", receiver, ty, value)
            .map(Some)
    }

    fn emit_local_collection_reuse(
        &mut self,
        intrinsic: &str,
        name: &str,
        ty: IrType,
        value: IrExpr,
    ) -> KuResult<IrExpr> {
        self.emit_collection_reuse(
            intrinsic,
            IrExpr {
                kind: IrExprKind::Local(self.local_ir_name(name).to_string()),
                ty: ty.clone(),
            },
            ty,
            value,
        )
    }

    fn emit_collection_reuse(
        &mut self,
        intrinsic: &str,
        receiver: IrExpr,
        ty: IrType,
        value: IrExpr,
    ) -> KuResult<IrExpr> {
        self.emit_temp(IrExpr {
            kind: IrExprKind::Call {
                callee: Box::new(IrExpr {
                    kind: IrExprKind::Local(intrinsic.to_string()),
                    ty: IrType::Function,
                }),
                args: vec![receiver, value],
                kind: IrCallKind::Intrinsic(intrinsic.to_string()),
            },
            ty,
        })
    }

    fn snapshot_receiver_before_effects(
        &mut self,
        receiver: IrExpr,
        has_effects: bool,
    ) -> KuResult<IrExpr> {
        if !has_effects || !ir_type_is_owned(&receiver.ty) || ir_expr_is_borrowed(&receiver) {
            return Ok(receiver);
        }
        // Merely materializing a CellLoad/header would still alias storage that
        // an argument callback can overwrite or free. This temp is a full owner
        // and participates in ordinary cleanup, including a later argument's ?.
        self.emit_temp(IrExpr {
            ty: receiver.ty.clone(),
            kind: IrExprKind::Call {
                callee: Box::new(IrExpr {
                    kind: IrExprKind::Local("__ku_clone".to_string()),
                    ty: IrType::Function,
                }),
                args: vec![receiver],
                kind: IrCallKind::Intrinsic("__ku_clone".to_string()),
            },
        })
    }

    /// Resolve only the projections whose native layouts are known, without
    /// evaluating their owner. This also covers a temporary returned by a call.
    fn borrow_projection_type(&self, expr: &Expr) -> Option<IrType> {
        match &expr.kind {
            ExprKind::Call { callee, .. } => match &callee.kind {
                ExprKind::Variable(name) => match self.static_place_type(callee) {
                    Some(IrType::Closure { ret, .. }) => Some(*ret),
                    Some(_) => None,
                    None => self.signatures.get(name).map(|s| s.returns.clone()),
                },
                _ => None,
            },
            ExprKind::StructLiteral { name, .. } => Some(IrType::Named(name.clone())),
            ExprKind::Field { target, name } => {
                Some(self.field_type(&self.borrow_projection_type(target)?, name))
            }
            ExprKind::Index { target, .. } => match self.borrow_projection_type(target)? {
                IrType::Array(element) => Some(*element),
                _ => None,
            },
            _ => self.static_place_type(expr),
        }
    }

    fn lower_borrow_argument(
        &mut self,
        expr: &Expr,
        expected: Option<&IrType>,
        deferred_safepoint: &mut bool,
        allow_request_string_projection: bool,
    ) -> KuResult<IrExpr> {
        self.budget.borrow_mut().spend(1, expr.span)?;
        match &expr.kind {
            ExprKind::Field { target, name }
                if matches!(self.borrow_projection_type(target), Some(IrType::Named(ref n))
                    if self.layouts.structs.iter().any(|s| &s.name == n)
                        || (allow_request_string_projection
                            && n == HTTP_REQUEST_TYPE
                            && matches!(name.as_str(), "method" | "path" | "body"))) =>
            {
                // These synthetic request strings are real C fields, just as
                // user-struct projections are. A View argument may read their
                // existing storage; dynamic request maps retain their lookup
                // and snapshot paths.
                let mut target = self.lower_borrow_argument(
                    target,
                    None,
                    deferred_safepoint,
                    allow_request_string_projection,
                )?;
                if !ir_expr_is_place(&target) && !ir_expr_is_borrowed(&target) {
                    target = self.emit_temp(target)?;
                }
                let ty = self.field_type(&target.ty, name);
                Ok(IrExpr {
                    kind: IrExprKind::Field {
                        target: Box::new(target),
                        name: name.clone(),
                    },
                    ty,
                })
            }
            ExprKind::Index { target, index }
                if matches!(self.borrow_projection_type(target), Some(IrType::Array(_)))
                    && is_pure_append_argument(index, "") =>
            {
                let mut target = self.lower_borrow_argument(
                    target,
                    None,
                    deferred_safepoint,
                    allow_request_string_projection,
                )?;
                if !ir_expr_is_place(&target) && !ir_expr_is_borrowed(&target) {
                    target = self.emit_temp(target)?;
                }
                let IrType::Array(element) = &target.ty else {
                    unreachable!()
                };
                let ty = *element.clone();
                let index = self.lower_expr(index)?;
                let index = self.emit_temp(index)?;
                Ok(IrExpr {
                    kind: IrExprKind::Index {
                        target: Box::new(target),
                        index: Box::new(index),
                    },
                    ty,
                })
            }
            _ => self.lower_expr_with_expected_impl(expr, expected, Some(deferred_safepoint)),
        }
    }

    /// Copy arguments and borrowed function bindings must be read before later
    /// callbacks run. Owned arguments retain their existing consuming path;
    /// eagerly moving a function binding would violate its borrowed-call ABI.
    fn lower_call_arguments(
        &mut self,
        args: &[Expr],
        expected: Option<&[IrType]>,
        modes: Option<&[ParamMode]>,
        callee_has_effects: bool,
        allow_request_string_projection: bool,
        freeze_array_views: bool,
    ) -> KuResult<Vec<IrExpr>> {
        // Refuse wide argument staging before allocating the parallel vectors.
        self.budget.borrow_mut().spend(args.len(), self.span)?;
        let first_argument_temp = self.next_temp_id;
        let effects = args
            .iter()
            .map(|arg| !is_pure_append_argument(arg, ""))
            .collect::<Vec<_>>();
        let mut remaining_effects = effects.iter().filter(|effects| **effects).count();
        let mut values = Vec::with_capacity(args.len());
        for (index, (arg, has_effects)) in args.iter().zip(effects).enumerate() {
            remaining_effects -= usize::from(has_effects);
            let view = modes.and_then(|m| m.get(index)) == Some(&ParamMode::View);
            let mut deferred_safepoint = false;
            let parameter = expected.and_then(|params| params.get(index));
            let mut value = if view {
                self.lower_borrow_argument(
                    arg,
                    parameter,
                    &mut deferred_safepoint,
                    allow_request_string_projection,
                )?
            } else {
                self.lower_expr_with_expected(arg, expected.and_then(|params| params.get(index)))?
            };
            if view {
                // concat reads each input value at its source evaluation point.
                // A later callback may replace a captured array cell; preserve
                // this one completed View instead of rereading that cell later.
                // Ordinary View calls and pure concat arguments keep their loans.
                if freeze_array_views
                    && remaining_effects != 0
                    && matches!(value.ty, IrType::Array(_))
                    && ir_expr_is_place(&value)
                {
                    value = self.snapshot_receiver_before_effects(value, true)?;
                }
                if !ir_type_is_owned(&value.ty) && (remaining_effects != 0 || callee_has_effects) {
                    value = self.emit_temp(value)?;
                }
                // Non-place expressions need a real owner until the call returns.
                // Owned temps are cleaned on normal, Result and finally exits.
                if !ir_expr_is_place(&value)
                    && !ir_expr_is_borrowed(&value)
                    && ir_type_is_owned(&value.ty)
                {
                    value = self.emit_temp(value)?;
                }
                if let Some(owner) =
                    borrow_temporary_owner(&value, first_argument_temp, &self.index_roots)
                {
                    if !self
                        .pending_borrow_temporaries
                        .iter()
                        .any(|pending| pending.owner.kind == owner.kind)
                    {
                        self.pending_borrow_temporaries
                            .push(PendingBorrowTemporary {
                                owner: owner.clone(),
                                error_block: self
                                    .try_handlers
                                    .last()
                                    .map(|handler| handler.error_block),
                            });
                    }
                }
                if deferred_safepoint {
                    // The root-returning call has completed, but its result was
                    // not registered while that call was being lowered. Poll
                    // only after registration so timeout-finally also drops it.
                    self.emit_safepoint()?;
                }
                // A borrowed sum is a stack view of the original argument.
                // Stage the owner above, never move its string into a temporary.
                let ty = if let Some(expected) = parameter.filter(|ty| {
                    union::needs_tag(&value.ty, Some(ty))
                        || (union::copy_sum(&value.ty)
                            && matches!(ty, IrType::Named(n) if n == "__ku_value"))
                        || union::tag(ty, &value.ty).is_some()
                        || union::repack(&value.ty, ty)
                }) {
                    expected.clone()
                } else {
                    value.ty.clone()
                };
                values.push(IrExpr {
                    ty,
                    kind: IrExprKind::Borrow(Box::new(value)),
                });
                continue;
            }
            if remaining_effects != 0 || callee_has_effects {
                if matches!(value.ty, IrType::Closure { .. }) {
                    value = self.snapshot_receiver_before_effects(value, true)?;
                } else if !ir_type_is_owned(&value.ty) {
                    value = self.emit_temp(value)?;
                }
            }
            values.push(value);
        }
        Ok(values)
    }

    fn finish_borrowing_call(
        &mut self,
        call: IrExpr,
        first_argument_temp: usize,
        deferred_safepoint: Option<&mut bool>,
    ) -> KuResult<IrExpr> {
        // Keep this call's fresh argument roots pending through the actual call
        // and its immediate signal guard. A cleanup-abort edge must release
        // those roots even though the normal post-call drops are not reached.
        let mut cleanup = Vec::new();
        if let IrExprKind::Call { args, .. } = &call.kind {
            for arg in args {
                let IrExprKind::Borrow(value) = &arg.kind else {
                    continue;
                };
                if let Some(owner) =
                    borrow_temporary_owner(value, first_argument_temp, &self.index_roots)
                {
                    if !cleanup
                        .iter()
                        .any(|existing: &IrExpr| existing.kind == owner.kind)
                    {
                        cleanup.push(owner.clone());
                    }
                }
            }
        }
        if cleanup.is_empty() {
            let result = self.emit_temp_for_borrow_result(call, deferred_safepoint)?;
            self.pending_borrow_temporaries.retain(|pending| {
                matches!(pending.owner.kind, IrExprKind::Temp(id) if id.0 < first_argument_temp)
            });
            return Ok(result);
        }
        let needs_safepoint = call.ty == IrType::Void || ir_expr_needs_post_call_safepoint(&call);
        let needs_sync_guard = ir_expr_needs_sync_guard(&call);
        let result = if call.ty == IrType::Void {
            emit_ir_instruction!(self, IrInst::Expr(call));
            if needs_sync_guard {
                self.emit_sync_guard(None)?;
            }
            IrExpr {
                kind: IrExprKind::Literal("0".into()),
                ty: IrType::Void,
            }
        } else {
            self.emit_temp_with_safepoint(call, false)?
        };
        // Only the successful call continuation removes these records. Earlier
        // outer-call argument owners remain pending until that outer call.
        self.pending_borrow_temporaries.retain(|pending| {
            matches!(pending.owner.kind, IrExprKind::Temp(id) if id.0 < first_argument_temp)
        });
        for owner in cleanup {
            self.emit_borrow_temporary_drop(owner)?;
        }
        if needs_safepoint {
            if let Some(deferred) = deferred_safepoint {
                *deferred = true;
            } else {
                self.emit_safepoint()?;
            }
        }
        Ok(result)
    }

    fn lower_interop(
        &mut self,
        kind: crate::interop::ReturnKind,
        args: &[Expr],
        span: Span,
        deferred_safepoint: Option<&mut bool>,
    ) -> KuResult<IrExpr> {
        use crate::interop::ReturnKind;
        let (library, operation) = crate::interop::binding_arguments(args, span)?;
        let mut lowered = [library, operation]
            .into_iter()
            .map(|text| IrExpr {
                kind: IrExprKind::Literal(format!("{text:?}")),
                ty: IrType::Str,
            })
            .collect::<Vec<_>>();
        let values = &args[2..];
        let modes = vec![ParamMode::View; values.len()];
        let first_argument_temp = self.next_temp_id;
        lowered.extend(self.lower_call_arguments(
            values,
            None,
            Some(&modes),
            false,
            true,
            false,
        )?);
        let result = IrType::Result(Box::new(match kind {
            ReturnKind::Null => IrType::Null,
            ReturnKind::Int => IrType::Int,
            ReturnKind::Str => IrType::Str,
            ReturnKind::Bool => IrType::Bool,
        }));
        self.finish_borrowing_call(
            intrinsic_expr(kind.intrinsic(), lowered, result),
            first_argument_temp,
            deferred_safepoint,
        )
    }

    fn emit_borrow_temporary_drop(&mut self, owner: IrExpr) -> KuResult<()> {
        emit_ir_instruction!(
            self,
            IrInst::Expr(IrExpr {
                ty: IrType::Void,
                kind: IrExprKind::Call {
                    callee: Box::new(IrExpr {
                        kind: IrExprKind::Local("__ku_drop_borrow_temp".into()),
                        ty: IrType::Function,
                    }),
                    args: vec![owner],
                    kind: IrCallKind::Intrinsic("__ku_drop_borrow_temp".into()),
                },
            })
        );
        Ok(())
    }

    // The generic object ABI erases the homogeneous StringMap constraint.
    // Preserve it only for projections of a proven request type.
    fn request_string_map(&self, expr: &Expr) -> bool {
        matches!(&expr.kind, ExprKind::Field { target, name }
            if matches!(name.as_str(), "query" | "headers" | "params")
            && matches!(self.static_place_type(target), Some(IrType::Named(n)) if n == HTTP_REQUEST_TYPE))
    }

    /// Dispatch an already-evaluated receiver by its actual IR type. The caller
    /// retains this value for callable-field fallback, so probing never emits
    /// the receiver again and does not need a second static type inference.
    fn lower_builtin_method(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        receiver: &IrExpr,
        deferred_safepoint: Option<&mut bool>,
    ) -> KuResult<Option<IrExpr>> {
        let ExprKind::Field { target, name } = &callee.kind else {
            return Ok(None);
        };
        let module = match &receiver.ty {
            IrType::Array(_) => "array",
            IrType::Str => "string",
            IrType::Named(n)
                if n == "__ku_object"
                    || n == "__ku_http_client_config"
                    || n == "__ku_http_headers"
                    || http_constant_object_table(n).is_some() =>
            {
                "object"
            }
            IrType::Named(n) if n == "__ku_value" => "kuvalue",
            IrType::Named(n) if n == metadata::REDIS_CLIENT => "redis",
            IrType::Named(n) if n == metadata::BYTES => "bytes",
            IrType::Named(n) if n == metadata::NET_CLIENT => "net",
            IrType::Named(n)
                if n == "__ku_pg_client"
                    && matches!(name.as_str(), "query" | "query_one_typed" | "close") =>
            {
                "pg_client"
            }
            IrType::Named(n)
                if n == "__ku_pg_result"
                    && matches!(
                        name.as_str(),
                        "rows" | "cols" | "value" | "value_int" | "value_bool" | "is_null"
                    ) =>
            {
                "pg_result"
            }
            IrType::Named(n)
                if (n == metadata::MYSQL_CLIENT
                    && matches!(name.as_str(), "query" | "execute" | "close"))
                    || (n == metadata::MYSQL_RESULT
                        && matches!(name.as_str(), "rows" | "cols" | "value" | "is_null")) =>
            {
                "mysql"
            }
            _ => return Ok(None),
        };
        let signature = if module == "redis" {
            metadata::redis_client_method_signature(name)
        } else if module == "bytes" {
            metadata::bytes_method_signature(name)
        } else if module == "net" {
            metadata::net_client_method_signature(name)
        } else if module == "mysql" {
            let IrType::Named(native) = &receiver.ty else {
                return Ok(None);
            };
            metadata::mysql_method_signature(native, name)
        } else {
            metadata::dotted_signature(module, name)
        };
        let Some(signature) = signature else {
            return Ok(None);
        };
        let receiver = receiver.clone();
        let argument_effects = args
            .iter()
            .map(|arg| !is_pure_append_argument(arg, ""))
            .collect::<Vec<_>>();
        let mut remaining_effects = argument_effects.iter().filter(|effects| **effects).count();
        // Database receiver methods borrow move-only native handles. Cloning a
        // client/result merely to freeze its pointer before an effectful argument
        // would duplicate ownership and reaches the backend's forbidden-clone
        // trap. The checker requires these receivers to be bound places.
        let receiver = if module == "kuvalue" && name == "take" {
            // This explicit consuming method freezes its receiver by MOVE before
            // evaluating the key. An effectful key must not clone the subtree,
            // nor replace the source owner before the transfer has occurred.
            self.emit_temp(receiver)?
        } else if matches!(
            module,
            "redis" | "net" | "mysql" | "pg_client" | "pg_result"
        ) {
            receiver
        } else {
            // A computed receiver already has its own temporary owner. Only a
            // source place can be replaced by an argument callback; preserving
            // it keeps the existing snapshot rule without cloning call results.
            self.snapshot_receiver_before_effects(
                receiver,
                remaining_effects != 0 && is_pure_path(target),
            )?
        };
        let mut lowered_args = Vec::with_capacity(args.len());
        for (index, (arg, has_effects)) in args.iter().zip(argument_effects).enumerate() {
            remaining_effects -= usize::from(has_effects);
            let expected = match signature.args.get(index + 1) {
                Some(ArgRule::Is(pattern)) => pattern_to_ir_type(pattern, &[]),
                _ => None,
            };
            let mut value = self.lower_expr_with_expected(arg, expected.as_ref())?;
            if module == "pg_client"
                && name == "query_one_typed"
                && index == 1
                && !ir_expr_is_place(&value)
            {
                value = self.emit_temp(value)?;
            }
            if remaining_effects != 0 {
                // Later callbacks may also replace an earlier argument's
                // binding. Freeze each evaluated value left-to-right, not just
                // the receiver. Pure argument lists need no extra copies.
                value = if ir_type_is_owned(&value.ty) {
                    self.snapshot_receiver_before_effects(value, true)?
                } else {
                    self.emit_temp(value)?
                };
            }
            lowered_args.push(value);
        }
        // push clones its argument, so a fresh owned value needs a cleanup temp
        // while a borrowed variable/field must remain live in its own binding.
        if module == "array" && name == "push" {
            if let Some(value) = lowered_args.first() {
                if ir_type_is_owned(&value.ty) && !ir_expr_is_place(value) {
                    lowered_args[0] = self.emit_temp(value.clone())?;
                }
            }
        }
        let mut all_args = Vec::with_capacity(lowered_args.len() + 1);
        all_args.push(receiver);
        all_args.extend(lowered_args);
        let ty = if module == "object"
            && name == "get_or"
            && matches!(all_args.get(2).map(|arg| &arg.ty), Some(IrType::Str))
            && self.request_string_map(target)
        {
            IrType::Str
        } else if module == "object" {
            IrType::Named("__ku_value".to_string())
        } else {
            signature_return_type(&signature, &all_args)
        };
        self.emit_temp_for_borrow_result(
            IrExpr {
                kind: IrExprKind::Call {
                    callee: Box::new(IrExpr {
                        kind: IrExprKind::Local(format!("{module}.{name}")),
                        ty: IrType::Function,
                    }),
                    args: all_args,
                    kind: IrCallKind::Intrinsic(format!("{module}.{name}")),
                },
                ty,
            },
            deferred_safepoint,
        )
        .map(Some)
    }

    // A procedure has C ABI void but its Ku value is null. Execute the
    // effect before constructing any enclosing expression. Statement calls
    // and void tail returns already have their own guard and poll paths.
    fn procedure_operand(
        &mut self,
        value: IrExpr,
        deferred: Option<&mut bool>,
    ) -> KuResult<IrExpr> {
        if value.ty != IrType::Void {
            return Ok(value);
        }
        match &value.kind {
            IrExprKind::Call {
                kind: IrCallKind::Direct(_) | IrCallKind::Indirect,
                ..
            } => {
                emit_ir_instruction!(self, IrInst::Expr(value));
                self.emit_sync_guard(None)?;
                if let Some(poll) = deferred {
                    *poll = true;
                } else {
                    self.emit_safepoint()?;
                }
            }
            // finish_borrowing_call already executed the effect, guarded it
            // and released its owned temporaries before returning this marker.
            IrExprKind::Literal(marker) if marker == "0" => {}
            _ => return Ok(value),
        }
        Ok(IrExpr {
            ty: IrType::Null,
            kind: IrExprKind::Literal("null".into()),
        })
    }

    fn lower_expr(&mut self, expr: &Expr) -> KuResult<IrExpr> {
        let value = self.lower_unconstrained(expr)?;
        let value = self.procedure_operand(value, None)?;
        self.project_object_operand(expr, value)
    }

    fn lower_unconstrained(&mut self, expr: &Expr) -> KuResult<IrExpr> {
        let value = self.lower_expr_impl(expr, None)?;
        let value = self.nullable_read(expr, value);
        self.invalidate_nullable_call(expr);
        Ok(value)
    }

    fn lower_index_expr(
        &mut self,
        target: &Expr,
        index: &Expr,
        optional: bool,
    ) -> KuResult<IrExpr> {
        // The request ABI stores a StringMap as a KuObject. Dispatch
        // before erasing its element type, without moving the field out
        // of the request. As for any receiver, evaluate the key once.
        if !optional && self.request_string_map(target) {
            if let ExprKind::Field { target: req, name } = &target.kind {
                let map = IrExpr {
                    kind: IrExprKind::Field {
                        target: Box::new(self.lower_field_target(req)?),
                        name: name.clone(),
                    },
                    ty: IrType::Named("__ku_object".into()),
                };
                let map = self
                    .snapshot_receiver_before_effects(map, !is_pure_append_argument(index, ""))?;
                let key = self.lower_expr(index)?;
                return self.emit_temp(intrinsic_expr(
                    "__ku_http_map_get",
                    vec![map, key],
                    IrType::Str,
                ));
            }
        }
        let target = self.lower_expr(target)?;
        let target =
            self.snapshot_receiver_before_effects(target, !is_pure_append_argument(index, ""))?;
        let index = self.lower_expr(index)?;
        if !optional && target.ty == IrType::Str && index.ty == IrType::Int {
            return self.emit_temp(intrinsic_expr(
                "__ku_string_at",
                vec![target, index],
                IrType::Str,
            ));
        }
        // Plain reads require the key. Do not leave a silently ignored
        // missing-key Result in a value position. The checked projection
        // returns an owned value; only `obj[key]?` uses the Result path below.
        if !optional && matches!(&target.ty, IrType::Named(name) if name == "__ku_object") {
            return self.emit_temp(intrinsic_expr(
                "__ku_object_required_field",
                vec![target, index],
                IrType::Named("__ku_value".into()),
            ));
        }
        if !optional && target.ty == IrType::Named("__ku_http_headers".into()) {
            return self.emit_temp(intrinsic_expr(
                "__ku_http_headers_get",
                vec![target, index],
                IrType::Named("__ku_value".into()),
            ));
        }
        if let IrType::Named(name) = &target.ty {
            if name == "__ku_object"
                || name == "__ku_http_client_config"
                || name == "__ku_http_headers"
                || name == "__ku_value"
                || http_constant_object_table(name).is_some()
            {
                // `obj[key]?` on a KuObject or a KuValue (e.g. json.parse
                // result) yields Result<KuValue>. The KuValue variant checks
                // the tag is an object at runtime.
                let intrinsic = if name == "__ku_value" {
                    // A KuValue index dispatches by key type: an int key
                    // reads an array element (__ku_value_index), a str key
                    // reads an object member (__ku_value_get).
                    if matches!(&index.ty, IrType::Int) {
                        "__ku_value_index"
                    } else {
                        "__ku_value_get"
                    }
                } else {
                    "__ku_object_get"
                };
                return self.emit_temp(IrExpr {
                    kind: IrExprKind::Call {
                        callee: Box::new(IrExpr {
                            kind: IrExprKind::Local(intrinsic.to_string()),
                            ty: IrType::Function,
                        }),
                        args: vec![target, index],
                        kind: IrCallKind::Intrinsic(intrinsic.to_string()),
                    },
                    ty: IrType::Result(Box::new(IrType::Named("__ku_value".to_string()))),
                });
            }
        }
        let ty = match &target.ty {
            IrType::Array(inner) => *inner.clone(),
            _ => IrType::Unknown,
        };
        self.emit_temp(IrExpr {
            kind: IrExprKind::Index {
                target: Box::new(target),
                index: Box::new(index),
            },
            ty,
        })
    }

    fn lower_expr_impl(
        &mut self,
        expr: &Expr,
        mut deferred_safepoint: Option<&mut bool>,
    ) -> KuResult<IrExpr> {
        self.budget.borrow_mut().spend(1, expr.span)?;
        match &expr.kind {
            // A backtick template must be desugared, not emitted as a literal: the
            // interpreter interpolates `{expr}` at run time, so native must too.
            ExprKind::Literal(Literal::TemplateString(raw)) => {
                self.lower_template_string(raw, expr.span)
            }
            ExprKind::Literal(Literal::InputTemplate(_)) => Err(KuError::runtime(
                "input fields require a direct builtin input call",
                expr.span,
            )),
            ExprKind::Literal(literal) => Ok(IrExpr {
                kind: IrExprKind::Literal(literal_text(literal)),
                ty: literal_type(literal),
            }),
            ExprKind::Variable(name) => {
                if self.is_http_module_root(expr) {
                    return Err(KuError::runtime(
                        "native C cannot store the complete http module as a value; use http.status, http.code or a direct http function call",
                        expr.span,
                    ));
                }
                if let Some(value) = self.pattern_bindings.get(name) {
                    return Ok(value.clone());
                }
                let name = self.local_ir_name(name);
                if self.borrowed_params.contains(name) {
                    return Ok(IrExpr {
                        kind: IrExprKind::BorrowedParam(name.to_string()),
                        ty: self.locals.get(name).cloned().unwrap_or(IrType::Unknown),
                    });
                }
                // Stage 6b: a boxed local read in the scope that owns the cell.
                if let Some(IrType::Cell(inner)) = self.locals.get(name) {
                    let inner = (**inner).clone();
                    return Ok(self.cell_load(IrExprKind::Local(name.to_string()), inner));
                }
                // A local declaration shadows an identically spelled capture.
                if !self.locals.contains_key(name) {
                    if let Some(IrType::Cell(inner)) = self.captures.get(name) {
                        let inner = (**inner).clone();
                        return Ok(
                            self.cell_load(IrExprKind::CapturedCell(name.to_string()), inner)
                        );
                    }
                }
                // A top-level function name used as a value (not as a direct call
                // callee — those are intercepted in Call lowering) lowers to a
                // closure over that function via its `__thunk` (Stage 6a).
                if !self.locals.contains_key(name) {
                    if let Some(signature) = self.signatures.get(name) {
                        if let Some(ids) = &self.pending_signatures {
                            ids.borrow_mut().push(signature.id);
                        }
                        self.numeric_locals.reference(signature.id);
                        let params = signature.params.clone();
                        let param_modes = signature.param_modes.clone();
                        let ret = Box::new(signature.returns.clone());
                        return Ok(IrExpr {
                            kind: IrExprKind::MakeClosure {
                                function_id: signature.id,
                                captures: Vec::new(),
                            },
                            ty: IrType::Closure {
                                params,
                                param_modes,
                                ret,
                            },
                        });
                    }
                }
                Ok(IrExpr {
                    kind: IrExprKind::Local(name.to_string()),
                    ty: self.locals.get(name).cloned().unwrap_or(IrType::Unknown),
                })
            }
            ExprKind::Unary { op, expr } => {
                let expr = self.lower_expr(expr)?;
                // A statically float expression can retain an integer tag after
                // widening. Checked multiplication preserves that tag, detects
                // negation of i64::MIN and flips both signs of floating zero.
                if matches!(op, UnaryOp::Negate) && union::copy_sum(&expr.ty) {
                    if let Some((mul, ty)) =
                        union::numeric(BinaryOp::Multiply, &expr.ty, &IrType::Int)
                    {
                        return self.emit_temp(intrinsic_expr(
                            "__ku_union_math",
                            vec![mul, expr, int_literal(-1)],
                            ty,
                        ));
                    }
                }
                let ty = match op {
                    UnaryOp::Negate => expr.ty.clone(),
                    UnaryOp::Not => IrType::Bool,
                };
                self.emit_temp(IrExpr {
                    kind: IrExprKind::Unary {
                        op: *op,
                        expr: Box::new(expr),
                    },
                    ty,
                })
            }
            ExprKind::Binary { left, op, right } if matches!(op, BinaryOp::And | BinaryOp::Or) => {
                self.lower_logical_expr(left, *op, right)
            }
            ExprKind::Binary { left, op, right } => {
                let equality = matches!(op, BinaryOp::Equal | BinaryOp::NotEqual);
                let mut left = if equality && Self::comparison_needs_context(left) {
                    // A concrete sibling fixes the literal's own layout before
                    // the peer can supply a wider, nullable element type.
                    let expected = self
                        .comparison_context(left)
                        .or_else(|| self.comparison_context(right))
                        .or_else(|| {
                            let mut slot = IrType::Null;
                            (self.vacant_comparison_shape(left, &mut slot)
                                && self.vacant_comparison_shape(right, &mut slot))
                            .then_some(slot)
                        });
                    self.lower_expr_with_expected(left, expected.as_ref())?
                } else if equality
                    && matches!(right.kind, ExprKind::Literal(Literal::Null))
                    && matches!(left.kind, ExprKind::Variable(_))
                {
                    self.lower_expr_impl(left, None)?
                } else {
                    self.lower_expr(left)?
                };
                let compare_enum_tags = equality && self.is_payloadless_enum(&left.ty);
                let mut left_tag = None;
                if !is_pure_append_argument(right, "") {
                    if left.ty == IrType::Str {
                        left = self.snapshot_receiver_before_effects(left, true)?;
                    } else if compare_enum_tags && !ir_expr_is_borrowed(&left) {
                        // An owned enum read takes its value here. Save only
                        // the tag before a RHS call can rebind a captured slot.
                        left_tag = Some(self.emit_temp(enum_tag_expr(left.clone()))?);
                    } else if equality && self.captured_comparison_operand(&left) {
                        // The RHS may replace this captured binding. Compare
                        // the value read before the callback, not the new cell.
                        left = self.snapshot_receiver_before_effects(left, true)?;
                    } else if !ir_type_is_owned(&left.ty) {
                        left = self.emit_temp(left)?;
                    }
                }
                let right = if equality && Self::comparison_needs_context(right) {
                    let expected = self.comparison_context(right);
                    self.lower_expr_with_expected(
                        right,
                        Some(expected.as_ref().unwrap_or(&left.ty)),
                    )?
                } else if equality
                    && matches!(left.ty, IrType::Null)
                    && matches!(right.kind, ExprKind::Variable(_))
                {
                    self.lower_expr_impl(right, None)?
                } else {
                    self.lower_expr(right)?
                };
                if equality {
                    let operand = match (&left.ty, &right.ty) {
                        (IrType::Nullable(_), IrType::Null) => Some(left.clone()),
                        (IrType::Null, IrType::Nullable(_)) => Some(right.clone()),
                        _ => None,
                    };
                    if let Some(operand) = operand {
                        let test =
                            intrinsic_expr("__ku_nullable_is_null", vec![operand], IrType::Bool);
                        return self.emit_temp(if *op == BinaryOp::Equal {
                            test
                        } else {
                            IrExpr {
                                kind: IrExprKind::Unary {
                                    op: UnaryOp::Not,
                                    expr: Box::new(test),
                                },
                                ty: IrType::Bool,
                            }
                        });
                    }
                }
                let (left, right) = if compare_enum_tags && left.ty == right.ty {
                    (
                        left_tag.unwrap_or_else(|| enum_tag_expr(left)),
                        enum_tag_expr(right),
                    )
                } else {
                    (left, right)
                };
                // The checker accepts mixed numeric/string addition only in
                // template expressions. Preserve both evaluation points above
                // and use the ordinary owning str temporary for the number.
                let (left, right) = match (op, &left.ty, &right.ty) {
                    (BinaryOp::Add, IrType::Str, IrType::Int | IrType::Float) => (
                        left,
                        self.emit_temp(intrinsic_expr("str", vec![right], IrType::Str))?,
                    ),
                    (BinaryOp::Add, IrType::Int | IrType::Float, IrType::Str) => (
                        self.emit_temp(intrinsic_expr("str", vec![left], IrType::Str))?,
                        right,
                    ),
                    _ => (left, right),
                };
                if let Some((op, ty)) = union::numeric(*op, &left.ty, &right.ty) {
                    return self.emit_temp(intrinsic_expr(
                        "__ku_union_math",
                        vec![op, left, right],
                        ty,
                    ));
                }
                let ty = binary_type(*op, &left.ty, &right.ty);
                self.emit_temp(IrExpr {
                    kind: IrExprKind::Binary {
                        left: Box::new(left),
                        op: *op,
                        right: Box::new(right),
                    },
                    ty,
                })
            }
            ExprKind::Call { callee, args } => {
                if let ExprKind::Variable(name) = &callee.kind {
                    if let Some(kind) = crate::interop::ReturnKind::for_bound(name) {
                        return self.lower_interop(kind, args, expr.span, deferred_safepoint);
                    }
                }
                if self.is_builtin_input(callee) {
                    return self.lower_input_call(args, expr.span, deferred_safepoint);
                }
                // Stage 6f: a self-recursive call inside a lifted local-named
                // function body. Resolve the callee to the lifted function itself
                // and thread the running `__env` as the leading argument, instead
                // of capturing the function into its own env (which would form a
                // reference cycle). Mirrors the interpreter's `self_name` binding.
                if let ExprKind::Variable(name) = &callee.kind {
                    if let Some((self_id, ret_ty)) = self.self_recurse_target(name) {
                        let first_argument_temp = self.next_temp_id;
                        let mut lowered_args = Vec::with_capacity(args.len() + 1);
                        lowered_args.push(IrExpr {
                            kind: IrExprKind::Local("__env".to_string()),
                            ty: IrType::Unknown,
                        });
                        let modes = self.self_param_modes.clone();
                        lowered_args.extend(self.lower_call_arguments(
                            args,
                            None,
                            Some(&modes),
                            false,
                            true,
                            false,
                        )?);
                        return self.finish_borrowing_call(
                            IrExpr {
                                kind: IrExprKind::Call {
                                    callee: Box::new(IrExpr {
                                        kind: IrExprKind::Local(format!(
                                            "__ku_closure_{}",
                                            self_id.0
                                        )),
                                        ty: IrType::Function,
                                    }),
                                    args: lowered_args,
                                    kind: IrCallKind::Direct(self_id),
                                },
                                ty: ret_ty,
                            },
                            first_argument_temp,
                            deferred_safepoint,
                        );
                    }
                }
                // Module functions and enum constructors have no runtime
                // receiver. Every other dotted call evaluates its receiver once
                // before arguments, then either dispatches a builtin or reuses
                // that value as the owner of a callable field.
                let mut prepared_callee = None;
                if let ExprKind::Field { target, name } = &callee.kind {
                    let module_call = matches!(&target.kind, ExprKind::Variable(_))
                        && self.static_place_type(target).is_none()
                        && dotted_name(callee).is_some_and(|dotted| {
                            dotted.split_once('.').is_some_and(|(module, function)| {
                                metadata::dotted_signature(module, function).is_some()
                            })
                        });
                    if !module_call && self.enum_variant(callee).is_none() {
                        let receiver = self.lower_field_target(target)?;
                        let receiver = if !ir_expr_is_place(&receiver)
                            && !ir_expr_is_borrowed(&receiver)
                            && ir_type_is_owned(&receiver.ty)
                        {
                            self.emit_temp(receiver)?
                        } else {
                            receiver
                        };
                        if name == "clone" && args.is_empty() {
                            // Dynamic table reads are already independent owners:
                            // avoid recursively cloning an object snapshot twice.
                            if self.is_owned_projection(target, &receiver) {
                                return Ok(receiver);
                            }
                            let ty = receiver.ty.clone();
                            return self.emit_temp(IrExpr {
                                kind: IrExprKind::Call {
                                    callee: Box::new(IrExpr {
                                        kind: IrExprKind::Local("__ku_clone".to_string()),
                                        ty: IrType::Function,
                                    }),
                                    args: vec![receiver],
                                    kind: IrCallKind::Intrinsic("__ku_clone".to_string()),
                                },
                                ty,
                            });
                        }
                        if name == "map" && args.len() == 1 {
                            if let IrType::Array(element) = receiver.ty.clone() {
                                // Bound inputs still need the existing snapshot
                                // if a mapper replaces them. A call/array result
                                // already owns independent temporary storage.
                                let receiver = self.snapshot_receiver_before_effects(
                                    receiver,
                                    is_pure_path(target),
                                )?;
                                let expected = IrType::Closure {
                                    params: vec![*element],
                                    param_modes: vec![ParamMode::Owned],
                                    ret: Box::new(IrType::Unknown),
                                };
                                let mapper =
                                    self.lower_expr_with_expected(&args[0], Some(&expected))?;
                                let ret = match &mapper.ty {
                                    IrType::Closure { ret, .. } => (**ret).clone(),
                                    _ => IrType::Unknown,
                                };
                                return self.emit_temp(IrExpr {
                                    kind: IrExprKind::Call {
                                        callee: Box::new(IrExpr {
                                            kind: IrExprKind::Local("array.map".to_string()),
                                            ty: IrType::Function,
                                        }),
                                        args: vec![receiver, mapper],
                                        kind: IrCallKind::Intrinsic("array.map".to_string()),
                                    },
                                    ty: IrType::Array(Box::new(ret)),
                                });
                            }
                        }
                        if matches!(
                            name.as_str(),
                            "get" | "post" | "put" | "del" | "listen" | "bind"
                        ) && is_pure_path(target)
                            && matches!(&receiver.ty, IrType::Named(n) if n == HTTP_SERVER_TYPE)
                        {
                            return self.lower_http_server_method(receiver, name, args, expr.span);
                        }
                        if let Some(value) = self.lower_builtin_method(
                            callee,
                            args,
                            &receiver,
                            deferred_safepoint.as_deref_mut(),
                        )? {
                            return Ok(value);
                        }
                        let ty = self.field_type(&receiver.ty, name);
                        let field = IrExpr {
                            kind: IrExprKind::Field {
                                target: Box::new(receiver),
                                name: name.clone(),
                            },
                            ty: ty.clone(),
                        };
                        // Reading a callable field retains its closure env,
                        // following the existing field-read rule; it neither
                        // consumes the field nor deep-copies its struct owner.
                        prepared_callee = Some(if ir_expr_is_borrowed(&field) {
                            field
                        } else if ir_type_is_owned(&ty) {
                            self.emit_temp(intrinsic_expr("__ku_clone", vec![field], ty))?
                        } else {
                            self.emit_temp(field)?
                        });
                    }
                }
                // A lexical function binding takes precedence over a builtin
                // or top-level function with the same name. Its parameters also
                // provide context for closure/Result constructor arguments.
                let mut bound_callee = prepared_callee
                    .as_ref()
                    .map(|value| value.ty.clone())
                    .or_else(|| match &callee.kind {
                        ExprKind::Variable(_) => self.static_place_type(callee),
                        ExprKind::Field { .. } | ExprKind::Index { .. } => self
                            .static_place_type(callee)
                            .filter(|ty| matches!(ty, IrType::Closure { .. })),
                        _ => None,
                    });
                let (probe_kind, _) = if bound_callee.is_some() {
                    (IrCallKind::Indirect, IrType::Unknown)
                } else {
                    call_kind_and_type(callee, &[], self.signatures)
                };
                if matches!(probe_kind, IrCallKind::Indirect) {
                    let value = match prepared_callee.take() {
                        Some(value) => value,
                        None => self.lower_expr(callee)?,
                    };
                    // Arguments may replace a lexical closure binding. Retain
                    // the selected closure before evaluating those arguments;
                    // its env retain is shallow, never a receiver deep copy.
                    let value = self.snapshot_receiver_before_effects(
                        value,
                        args.iter().any(|arg| !is_pure_append_argument(arg, "")),
                    )?;
                    bound_callee = Some(value.ty.clone());
                    prepared_callee = Some(value);
                }
                let expected_param_types = match &bound_callee {
                    Some(IrType::Closure { params, .. }) => Some(params.clone()),
                    Some(_) => None,
                    None => match &callee.kind {
                        ExprKind::Variable(name) => {
                            self.signatures.get(name).map(|sig| sig.params.clone())
                        }
                        _ => None,
                    },
                };
                let first_argument_temp = self.next_temp_id;
                // Only audited intrinsic loans and user-declared View calls
                // may bypass a request-field snapshot. Legacy stdlib View
                // metadata alone does not establish call-scoped loans.
                let allow_request_string_projection = match &probe_kind {
                    IrCallKind::Intrinsic(name) => metadata::supports_borrowed_call(name),
                    IrCallKind::Direct(_) | IrCallKind::Indirect => true,
                };
                let mut lowered_args = self.lower_call_arguments(
                    args,
                    expected_param_types.as_deref(),
                    match &bound_callee {
                        Some(IrType::Closure { param_modes, .. }) => Some(param_modes.clone()),
                        Some(_) => None,
                        None => match &callee.kind {
                            ExprKind::Variable(name) => self
                                .signatures
                                .get(name)
                                .map(|s| s.param_modes.clone())
                                .or_else(|| metadata::builtin_signature(name).map(|s| s.arg_modes)),
                            ExprKind::Field { .. } => dotted_name(callee).and_then(|n| {
                                n.split_once('.')
                                    .and_then(|(m, f)| metadata::dotted_signature(m, f))
                                    .map(|s| s.arg_modes)
                            }),
                            _ => None,
                        },
                    }
                    .as_deref(),
                    false,
                    allow_request_string_projection,
                    matches!(&probe_kind, IrCallKind::Intrinsic(name) if name == "array.concat"),
                )?;
                if let Some((layout, variant)) = self.enum_variant(callee) {
                    let fields = variant
                        .fields
                        .iter()
                        .zip(lowered_args)
                        .map(|(field, value)| {
                            (field.name.clone(), nullable::coerce(value, Some(&field.ty)))
                        })
                        .collect::<Vec<_>>();
                    let field_names = fields
                        .iter()
                        .map(|(name, _)| name.as_str())
                        .collect::<Vec<_>>()
                        .join(",");
                    return self.emit_temp(IrExpr {
                        kind: IrExprKind::Call {
                            callee: Box::new(IrExpr {
                                kind: IrExprKind::Local(format!(
                                    "{enum_name}.{variant_name}",
                                    enum_name = layout.name,
                                    variant_name = variant.name
                                )),
                                ty: IrType::Function,
                            }),
                            args: fields.into_iter().map(|(_, value)| value).collect(),
                            kind: IrCallKind::Intrinsic(format!(
                                "__ku_enum:{}:{}:{}:{field_names}",
                                layout.name, variant.name, variant.tag
                            )),
                        },
                        ty: enum_ir_type(&layout.name),
                    });
                }
                let (kind, mut ty) = if bound_callee.is_some() {
                    (IrCallKind::Indirect, IrType::Unknown)
                } else {
                    call_kind_and_type(callee, &lowered_args, self.signatures)
                };
                if let (Some(ids), IrCallKind::Direct(id)) = (&self.pending_signatures, &kind) {
                    ids.borrow_mut().push(*id);
                }
                if matches!(&kind, IrCallKind::Intrinsic(name) if name == "object.get_or") {
                    // Match receiver syntax. Only HTTP string maps with a
                    // string default have a statically homogeneous result.
                    ty = if matches!(lowered_args.get(2).map(|arg| &arg.ty), Some(IrType::Str))
                        && args.first().is_some_and(|arg| self.request_string_map(arg))
                    {
                        IrType::Str
                    } else {
                        IrType::Named("__ku_value".into())
                    };
                }
                if matches!(&kind,IrCallKind::Intrinsic(name) if name=="println")
                    && lowered_args
                        .first()
                        .is_some_and(|a| a.ty == IrType::Named(HTTP_RESPONSE_TYPE.into()))
                {
                    let value = lowered_args.remove(0);
                    let boxed = self.emit_temp(intrinsic_expr(
                        "__ku_http_response_public_value",
                        vec![value],
                        IrType::Named("__ku_value".into()),
                    ))?;
                    lowered_args.insert(0, boxed);
                }
                if matches!(&kind, IrCallKind::Intrinsic(name) if name == "http.json") {
                    // The interpreter reports invalid status/serialization as a
                    // runtime error, not a user Result. Preserve that fatal edge
                    // through the existing synchronous return mailbox. All
                    // arguments were staged above, before status validation.
                    let (status, value) = match lowered_args.as_slice() {
                        [value] => (
                            IrExpr {
                                kind: IrExprKind::Literal("200".to_string()),
                                ty: IrType::Int,
                            },
                            value.clone(),
                        ),
                        [status, value] if status.ty == IrType::Int => {
                            let checked = self.emit_temp(intrinsic_expr(
                                "__ku_http_json_status",
                                vec![status.clone()],
                                IrType::Int,
                            ))?;
                            (checked, value.clone())
                        }
                        _ => {
                            return Err(KuError::runtime(
                                "native http.json expects value or (int status, value)",
                                expr.span,
                            ));
                        }
                    };
                    // Reuse the JSON writer once. It reads the already evaluated
                    // input; only the encoded string is moved into the response.
                    let encoded = self.emit_temp(intrinsic_expr(
                        "json.stringify",
                        vec![value],
                        IrType::Result(Box::new(IrType::Str)),
                    ))?;
                    return self.finish_borrowing_call(
                        intrinsic_expr("__ku_http_json_response", vec![status, encoded], ty),
                        first_argument_temp,
                        deferred_safepoint,
                    );
                }
                // For intrinsics the backend dispatches by name and ignores the
                // callee, so avoid lowering a dotted callee (e.g. `time.millis`)
                // into an unknown-typed Field temp — use a Function placeholder.
                // Direct calls likewise keep the bare function name as a
                // placeholder: lowering the callee would turn a top-level
                // function name into a MakeClosure and break the direct call.
                let callee = match &kind {
                    IrCallKind::Intrinsic(intrinsic) => IrExpr {
                        kind: IrExprKind::Local(intrinsic.clone()),
                        ty: IrType::Function,
                    },
                    IrCallKind::Direct(_) => {
                        let name = match &callee.kind {
                            ExprKind::Variable(name) => name.clone(),
                            _ => {
                                return Err(KuError::runtime(
                                    "native direct call requires a function name",
                                    expr.span,
                                ))
                            }
                        };
                        IrExpr {
                            kind: IrExprKind::Local(name),
                            ty: IrType::Function,
                        }
                    }
                    IrCallKind::Indirect => {
                        let lowered = prepared_callee.ok_or_else(|| {
                            KuError::runtime("missing evaluated indirect callee", expr.span)
                        })?;
                        // Calling a closure value: the call yields the closure's
                        // return type (otherwise it stays Unknown).
                        if let IrType::Closure { ret, .. } = &lowered.ty {
                            ty = (**ret).clone();
                        }
                        lowered
                    }
                };
                self.finish_borrowing_call(
                    IrExpr {
                        kind: IrExprKind::Call {
                            callee: Box::new(callee),
                            args: lowered_args,
                            kind,
                        },
                        ty,
                    },
                    first_argument_temp,
                    deferred_safepoint,
                )
            }
            ExprKind::Array(values) => {
                let values = values
                    .iter()
                    .map(|value| self.lower_expr(value))
                    .collect::<KuResult<Vec<_>>>()?;
                let element = values
                    .first()
                    .map(|value| value.ty.clone())
                    .unwrap_or(IrType::Unknown);
                self.emit_temp(IrExpr {
                    kind: IrExprKind::Array(values),
                    ty: IrType::Array(Box::new(element)),
                })
            }
            ExprKind::Index { target, index } => self.lower_index_expr(target, index, false),
            ExprKind::Field { target, name } => {
                // Constants are compiler-known only for the actual module root,
                // never for a lexical value merely spelled `http`. Reading a
                // direct scalar need not materialize the whole owned table.
                if let ExprKind::Field {
                    target: module,
                    name: table,
                } = &target.kind
                {
                    if self.is_http_module_root(module)
                        && matches!(table.as_str(), "status" | "code")
                    {
                        let code =
                            crate::stdlib::http::constant_code(table, name).ok_or_else(|| {
                                KuError::runtime(
                                    format!("http.{table} has no field '{name}'"),
                                    expr.span,
                                )
                            })?;
                        return Ok(IrExpr {
                            kind: IrExprKind::Literal(code.to_string()),
                            ty: IrType::Int,
                        });
                    }
                }
                if self.is_http_module_root(target) {
                    let (intrinsic, ty) = match name.as_str() {
                        "status" => ("__ku_http_status_object", HTTP_STATUS_OBJECT_TYPE),
                        "code" => ("__ku_http_code_object", HTTP_CODE_OBJECT_TYPE),
                        _ => return Err(KuError::runtime(
                            "native C http functions must be called directly; builtin function values are not supported",
                            expr.span,
                        )),
                    };
                    return self.emit_temp(intrinsic_expr(
                        intrinsic,
                        vec![],
                        IrType::Named(ty.to_string()),
                    ));
                }
                if let ExprKind::Variable(enum_name) = &target.kind {
                    if let Some(layout) = self
                        .layouts
                        .enums
                        .iter()
                        .find(|layout| layout.name == *enum_name)
                    {
                        if let Some(variant) = layout
                            .variants
                            .iter()
                            .find(|variant| variant.name == *name && variant.fields.is_empty())
                        {
                            return self.emit_temp(IrExpr {
                                kind: IrExprKind::Call {
                                    callee: Box::new(IrExpr {
                                        kind: IrExprKind::Local(format!(
                                            "{}.{}",
                                            layout.name, variant.name
                                        )),
                                        ty: IrType::Function,
                                    }),
                                    args: Vec::new(),
                                    kind: IrCallKind::Intrinsic(format!(
                                        "__ku_enum:{}:{}:{}:",
                                        layout.name, variant.name, variant.tag
                                    )),
                                },
                                ty: enum_ir_type(&layout.name),
                            });
                        }
                    }
                }
                // Stage 8b: `req.params.<key>` / `req.query.<key>` / `req.headers.<key>`
                // read a string out of the request's dynamic map (KuObject). It lowers
                // to a `__ku_http_map_get` intrinsic that returns an owned KuString
                // (empty when the key is absent), matching the interpreter's
                // StringMap `.field` -> str access on `req.params`/`query`/`headers`.
                if let ExprKind::Field {
                    target: inner,
                    name: map_name,
                } = &target.kind
                {
                    if matches!(map_name.as_str(), "params" | "query" | "headers")
                        && is_pure_path(inner)
                    {
                        let inner_lowered = self.lower_expr(inner)?;
                        if matches!(&inner_lowered.ty, IrType::Named(n) if n == HTTP_REQUEST_TYPE) {
                            let map_obj = IrExpr {
                                kind: IrExprKind::Field {
                                    target: Box::new(inner_lowered),
                                    name: map_name.clone(),
                                },
                                ty: IrType::Named("__ku_object".to_string()),
                            };
                            let key = IrExpr {
                                kind: IrExprKind::Literal(format!("{name:?}")),
                                ty: IrType::Str,
                            };
                            return self.emit_temp(IrExpr {
                                kind: IrExprKind::Call {
                                    callee: Box::new(IrExpr {
                                        kind: IrExprKind::Local("__ku_http_map_get".to_string()),
                                        ty: IrType::Function,
                                    }),
                                    args: vec![map_obj, key],
                                    kind: IrCallKind::Intrinsic("__ku_http_map_get".to_string()),
                                },
                                ty: IrType::Str,
                            });
                        }
                    }
                }
                if let Some(read) = self.lower_checked_object_path(expr)? {
                    return Ok(read);
                }
                // Lower the target in place: a nested struct-field read
                // (`c.user.name`) must NOT materialize the intermediate struct
                // into a temp, because that moves the whole struct — and its
                // sibling fields — out. `lower_field_target` builds the projection
                // chain without an intervening move.
                let target = self.lower_field_target(target)?;
                if let IrType::Named(ty) = &target.ty {
                    if let Some(table) = http_constant_object_table(ty) {
                        if crate::stdlib::http::constant_code(table, name).is_none() {
                            return Err(KuError::runtime(
                                format!("http.{table} has no field '{name}'"),
                                expr.span,
                            ));
                        }
                        return self.emit_temp(intrinsic_expr(
                            "__ku_http_constant_get",
                            vec![
                                target,
                                IrExpr {
                                    kind: IrExprKind::Literal(format!("{name:?}")),
                                    ty: IrType::Str,
                                },
                            ],
                            IrType::Int,
                        ));
                    }
                }
                if name == "headers" && target.ty == IrType::Named(HTTP_RESPONSE_TYPE.into()) {
                    // A read never writes a shared/borrowed response cache.
                    return self.emit_temp(intrinsic_expr(
                        "__ku_http_response_headers_read",
                        vec![target],
                        IrType::Named("__ku_http_headers".into()),
                    ));
                }
                if matches!(&target.ty, IrType::Named(ty) if ty == "__ku_object") {
                    if let Some(ty) = self.native_fields.ordinary_object_type(expr) {
                        let ty = lower_type(ty, self.layouts);
                        let key = IrExpr {
                            kind: IrExprKind::Literal(format!("{name:?}")),
                            ty: IrType::Str,
                        };
                        let value = self.emit_temp(intrinsic_expr(
                            "__ku_object_required_field",
                            vec![target, key],
                            IrType::Named("__ku_value".into()),
                        ))?;
                        return self.convert_native_object_value(value, ty);
                    }
                }
                let ty = self.field_type(&target.ty, name);
                if let Some(read) = self.object_record_field_read(&target, name) {
                    return self.emit_temp(read);
                }
                let field = IrExpr {
                    kind: IrExprKind::Field {
                        target: Box::new(target),
                        name: name.clone(),
                    },
                    ty: ty.clone(),
                };
                if ir_expr_is_borrowed(&field) {
                    Ok(field)
                } else if ir_type_is_owned(&ty) {
                    // A value-position field read is a BORROW: it must leave the
                    // struct intact for later reads and for the struct's own drop.
                    // Cloning yields an independent value that satisfies both. A
                    // genuine consuming move could clear the field instead (more
                    // efficient), but the IR cannot tell a read from a move here
                    // without the checker's per-occurrence move info (the deferred
                    // BorrowPlace/MovePlace/ClonePlace) — and moving a read is the
                    // one unsafe direction (it empties a field the source still
                    // owns), so the conservative clone is always correct.
                    self.emit_temp(IrExpr {
                        kind: IrExprKind::Call {
                            callee: Box::new(IrExpr {
                                kind: IrExprKind::Local("__ku_clone".to_string()),
                                ty: IrType::Function,
                            }),
                            args: vec![field],
                            kind: IrCallKind::Intrinsic("__ku_clone".to_string()),
                        },
                        ty,
                    })
                } else {
                    self.emit_temp(field)
                }
            }
            ExprKind::OptionalField { target, name } => {
                self.lower_optional_field(expr, target, name)
            }
            ExprKind::Await(_) => Err(KuError::runtime(
                "async/await is not supported by IR/native lowering yet",
                expr.span,
            )),
            ExprKind::TryUnwrap { expr } => {
                let expr = if let ExprKind::Index { target, index } = &expr.kind {
                    self.lower_index_expr(target, index, true)?
                } else {
                    self.lower_expr(expr)?
                };
                let ty = match &expr.ty {
                    IrType::Result(inner) => *inner.clone(),
                    _ => IrType::Unknown,
                };
                self.emit_try_unwrap(expr, ty)
            }
            ExprKind::StructLiteral { name, fields } => {
                // A struct field whose declared type is a function type supplies
                // the expected function type for a closure written in that field.
                let field_types = self
                    .layouts
                    .structs
                    .iter()
                    .find(|layout| layout.name == *name)
                    .map(|layout| {
                        layout
                            .fields
                            .iter()
                            .map(|field| (field.name.clone(), field.ty.clone()))
                            .collect::<HashMap<_, _>>()
                    })
                    .unwrap_or_default();
                let fields = fields
                    .iter()
                    .map(|(field, value)| {
                        let expected = field_types.get(field);
                        Ok((
                            field.clone(),
                            self.lower_expr_with_expected(value, expected)?,
                        ))
                    })
                    .collect::<KuResult<Vec<_>>>()?;
                Ok(IrExpr {
                    kind: IrExprKind::StructLiteral {
                        name: name.clone(),
                        fields,
                    },
                    ty: IrType::Named(name.clone()),
                })
            }
            ExprKind::ObjectLiteral { fields } => {
                // Lower to a `__ku_object` intrinsic carrying [key, value, ...].
                // The backend builds a runtime open-addressing hash (KuObject*),
                // wrapping each value into a tagged KuValue by its IR type.
                let mut args = Vec::with_capacity(fields.len() * 2);
                for (name, value) in fields {
                    args.push(IrExpr {
                        kind: IrExprKind::Literal(format!("{name:?}")),
                        ty: IrType::Str,
                    });
                    args.push(self.lower_expr(value)?);
                }
                self.emit_temp(IrExpr {
                    kind: IrExprKind::Call {
                        callee: Box::new(IrExpr {
                            kind: IrExprKind::Local("__ku_object".to_string()),
                            ty: IrType::Function,
                        }),
                        args,
                        kind: IrCallKind::Intrinsic("__ku_object".to_string()),
                    },
                    ty: IrType::Named("__ku_object".to_string()),
                })
            }
            ExprKind::Match { value, arms } => self.lower_match(value, arms, expr.span),
            ExprKind::Function {
                params,
                return_type,
                body,
            } => self.lower_closure_literal(params, return_type.as_ref(), body, expr.span, None),
        }
    }

    /// Lower source `&&` / `||` into control flow instead of first materializing
    /// both operands as ordinary expression temporaries. Calls, indexes and `?`
    /// on the right can emit instructions (and even their own blocks), so leaving
    /// the logical operator as a final C expression would evaluate those effects
    /// before C ever reached its built-in short-circuit operator.
    fn lower_logical_expr(&mut self, left: &Expr, op: BinaryOp, right: &Expr) -> KuResult<IrExpr> {
        debug_assert!(matches!(op, BinaryOp::And | BinaryOp::Or));

        let left_expr = left;
        let left = self.lower_expr(left_expr)?;
        let before_facts = self.nullable_facts.clone();
        let result_name = format!("__ku_logical_{}", self.next_temp_id);
        self.next_temp_id += 1;
        let right_id = self.next_block("logical_right")?;
        let after_id = self.next_block("logical_after")?;
        let short_value = op == BinaryOp::Or;

        // This declaration dominates both successors. The skipped edge keeps the
        // operator's decisive value (`false` for &&, `true` for ||); only the RHS
        // edge overwrites it with the value it actually evaluates.
        emit_ir_instruction!(
            self,
            IrInst::Let {
                name: result_name.clone(),
                ty: IrType::Bool,
                value: bool_literal(short_value),
            }
        );
        let (then_block, else_block) = if op == BinaryOp::And {
            (right_id, after_id)
        } else {
            (after_id, right_id)
        };
        self.current.terminator = IrTerminator::Branch {
            condition: left,
            then_block,
            else_block,
        };
        self.finish_current()?;

        self.start_block(right_id, "logical_right");
        self.apply_nullable_condition(left_expr, op == BinaryOp::And);
        let right = self.lower_expr(right)?;
        emit_ir_instruction!(
            self,
            IrInst::Store {
                target: IrLValue::Local(result_name.clone()),
                value: right,
            }
        );
        if self.current.terminator == IrTerminator::Next {
            self.current.terminator = IrTerminator::Jump(after_id);
        }
        self.finish_current()?;

        self.start_block(after_id, "logical_after");
        self.nullable_facts = before_facts
            .into_iter()
            .filter(|(name, fact)| self.nullable_facts.get(name) == Some(fact))
            .collect();
        Ok(IrExpr {
            kind: IrExprKind::Local(result_name),
            ty: IrType::Bool,
        })
    }

    /// Like [`lower_expr`], but threads an expected type from context into
    /// aggregate and closure literals, including the payload of Result
    /// constructors. This preserves the element type of an empty array, the
    /// success type of `err(message)`, and unannotated closure parameter types.
    /// Mirrors the checker's `check_expr_expecting` so values the checker
    /// accepts keep the same concrete type in native IR (rule 8).
    fn lower_expr_with_expected(
        &mut self,
        expr: &Expr,
        expected: Option<&IrType>,
    ) -> KuResult<IrExpr> {
        self.lower_expr_with_expected_impl(expr, expected, None)
    }

    fn lower_expr_with_expected_impl(
        &mut self,
        expr: &Expr,
        expected: Option<&IrType>,
        mut deferred_safepoint: Option<&mut bool>,
    ) -> KuResult<IrExpr> {
        self.budget.borrow_mut().spend(1, expr.span)?;
        if let (ExprKind::Call { callee, args }, Some(IrType::Result(expected_inner))) =
            (&expr.kind, expected)
        {
            if let ExprKind::Variable(name) = &callee.kind {
                if matches!(name.as_str(), "ok" | "err")
                    && args.len() == 1
                    && **expected_inner != IrType::Unknown
                    && !self.signatures.contains_key(name)
                    && self.static_place_type(callee).is_none()
                {
                    let value = if name == "ok" {
                        self.lower_expr_with_expected(&args[0], Some(expected_inner))?
                    } else {
                        self.lower_expr(&args[0])?
                    };
                    return self.emit_temp_for_borrow_result(
                        IrExpr {
                            kind: IrExprKind::Call {
                                callee: Box::new(IrExpr {
                                    kind: IrExprKind::Local(name.clone()),
                                    ty: IrType::Function,
                                }),
                                args: vec![value],
                                kind: IrCallKind::Intrinsic(name.clone()),
                            },
                            ty: IrType::Result(expected_inner.clone()),
                        },
                        deferred_safepoint,
                    );
                }
            }
        }
        let array_context = match expected {
            Some(IrType::Nullable(inner)) => Some(inner.as_ref()),
            other => other,
        };
        if let (ExprKind::Array(values), Some(IrType::Array(expected_element))) =
            (&expr.kind, array_context)
        {
            let values = values
                .iter()
                .map(|value| self.lower_expr_with_expected(value, Some(expected_element)))
                .collect::<KuResult<Vec<_>>>()?;
            let array = self.emit_temp(IrExpr {
                kind: IrExprKind::Array(values),
                ty: IrType::Array(expected_element.clone()),
            })?;
            return Ok(nullable::coerce(array, expected));
        }
        if let ExprKind::Function {
            params,
            return_type,
            body,
        } = &expr.kind
        {
            let expected_params = match expected {
                Some(IrType::Closure { params, .. }) => Some(params.as_slice()),
                _ => None,
            };
            return self.lower_closure_literal(
                params,
                return_type.as_ref(),
                body,
                expr.span,
                expected_params,
            );
        }
        let value = self.lower_expr_impl(expr, deferred_safepoint.as_deref_mut())?;
        let value = if matches!(expected, Some(IrType::Void | IrType::Unknown)) {
            value
        } else {
            self.procedure_operand(value, deferred_safepoint.as_deref_mut())?
        };
        let value = self.nullable_read(expr, value);
        self.invalidate_nullable_call(expr);
        let value = self.project_object_argument(expr, value, expected)?;
        if expected == Some(&IrType::Named(HTTP_RESPONSE_TYPE.into()))
            && matches!(&value.ty,IrType::Named(name) if name=="__ku_object" || name=="__ku_value")
        {
            let dynamic = value.ty == IrType::Named("__ku_value".into());
            let intrinsic = match (dynamic, deferred_safepoint.is_some()) {
                (false, false) => "__ku_http_response_from_object_owned",
                (false, true) => "__ku_http_response_from_object_view",
                (true, false) => "__ku_http_response_from_value_owned",
                (true, true) => "__ku_http_response_from_value_view",
            };
            return self.emit_temp_for_borrow_result(
                intrinsic_expr(
                    intrinsic,
                    vec![value],
                    IrType::Named(HTTP_RESPONSE_TYPE.into()),
                ),
                deferred_safepoint,
            );
        }
        if deferred_safepoint.is_some()
            && (union::needs_tag(&value.ty, expected)
                || expected.is_some_and(|ty| {
                    union::tag(ty, &value.ty).is_some() || union::repack(&value.ty, ty)
                }))
        {
            return Ok(value);
        }
        Ok(nullable::coerce(value, expected))
    }

    /// Resolve the cell pointer a newly-created nested closure must retain.
    /// Locals take lexical precedence over an identically named outer capture;
    /// otherwise a closure body forwards the cell already stored in its `__env`.
    fn capture_binding(
        &self,
        name: &str,
        span: Span,
    ) -> KuResult<Option<(IrType, IrCaptureSource)>> {
        let source_name = name;
        // Match bindings live in their own expression overlay rather than the
        // ordinary local/type table, and they lexically shadow every homonym.
        // Check that overlay first: otherwise an outer boxed local with the same
        // spelling would be captured and the native program would return the
        // wrong value instead of rejecting this not-yet-supported capture form.
        if self.pattern_bindings.contains_key(source_name) {
            return Err(KuError::runtime(
                format!(
                    "IR/native lowering does not support closure capture of match binding '{source_name}' yet"
                ),
                span,
            ));
        }
        let name = self.local_ir_name(source_name);
        if let Some(local) = self.locals.get(name) {
            return match local {
                IrType::Cell(_) => Ok(Some((local.clone(), IrCaptureSource::Local))),
                _ => Err(KuError::runtime(
                    format!(
                        "IR/native lowering cannot capture lexical local '{source_name}' without a shared cell"
                    ),
                    span,
                )),
            };
        }
        if let Some(capture) = self.captures.get(name) {
            return match capture {
                IrType::Cell(_) => Ok(Some((
                    capture.clone(),
                    IrCaptureSource::EnclosingEnvironment,
                ))),
                _ => Err(KuError::runtime(
                    format!(
                        "IR/native lowering cannot forward lexical capture '{source_name}' without a shared cell"
                    ),
                    span,
                )),
            };
        }
        if self
            .self_recurse
            .as_ref()
            .is_some_and(|(self_name, _, _)| self_name == source_name)
        {
            return Err(KuError::runtime(
                format!(
                    "IR/native lowering does not support nested closure capture of local function self '{source_name}' yet"
                ),
                span,
            ));
        }
        Ok(None)
    }

    fn lower_capture_bindings(
        &self,
        names: HashSet<String>,
        span: Span,
    ) -> KuResult<LoweredCaptureBindings> {
        let mut values = Vec::with_capacity(names.len());
        let mut aliases = HashMap::with_capacity(names.len());
        // Free-name discovery returns a HashSet. Resolve in sorted order too,
        // not only emit in sorted order, so the first fail-closed diagnostic is
        // stable across processes and platforms when several names are invalid.
        let mut names = names.into_iter().collect::<Vec<_>>();
        names.sort();
        for name in names {
            if let Some((ty, source)) = self.capture_binding(&name, span)? {
                let ir_name = self.local_ir_name(&name).to_string();
                if ir_name != name {
                    aliases.insert(name, ir_name.clone());
                }
                values.push((ir_name, ty, source));
            }
        }
        // Aliases can change the IR spelling, so retain the existing ABI order
        // sort after resolution as well.
        values.sort_by(|left, right| left.0.cmp(&right.0));
        Ok(LoweredCaptureBindings { values, aliases })
    }

    /// Lower a closure literal into a lifted, globally-unique IrFunction plus a
    /// `MakeClosure` value. An unannotated
    /// parameter is filled from `expected` — the parameter types of the expected
    /// function type supplied by context — matching the checker's rules; with no
    /// annotation and no expected type it is an error (the checker rejects this
    /// first, so reaching here means a missing context propagation).
    fn lower_closure_literal(
        &mut self,
        params: &[crate::ast::FunctionParam],
        declared_return: Option<&TypeName>,
        body: &[Stmt],
        span: Span,
        expected: Option<&[IrType]>,
    ) -> KuResult<IrExpr> {
        self.budget.borrow_mut().spend(params.len(), span)?;
        let mut ir_params = Vec::with_capacity(params.len());
        for (index, param) in params.iter().enumerate() {
            let ty = if param.ty.is_some() {
                lower_optional_type(&param.ty, self.layouts)
            } else if let Some(expected_ty) = expected.and_then(|expected| expected.get(index)) {
                // Filled from the expected function type from context (a typed
                // binding, a higher-order parameter, or an API signature).
                // Inferring it from how the body uses the parameter is not done.
                expected_ty.clone()
            } else {
                // The checker rejects the no-context case, so reaching here means
                // the annotation was neither present nor supplied by context;
                // fail loudly rather than guess.
                return Err(KuError::runtime(
                    "closure parameter needs a type annotation or an expected function type from context",
                    span,
                ));
            };
            ir_params.push(IrParam {
                name: param.name.clone(),
                ty,
                mode: param.mode,
            });
        }

        let mut declared_return = declared_return.map(|ty| lower_type(ty, self.layouts));
        if let Some(ret) = &mut declared_return {
            self.numeric_locals.closure(&mut ir_params, ret);
        }
        // Stage 6b: the cells this closure captures = its free variables that
        // are boxed cells in the enclosing scope (a boxed local, or — for nested
        // closures — a cell already captured here). Sorted for a stable env-field
        // and argument order shared by the body and every `MakeClosure`.
        let LoweredCaptureBindings {
            values: captures,
            aliases,
        } = self.lower_capture_bindings(
            crate::runtime::interpreter::closure_capture_names(params, body)?,
            span,
        )?;
        let function_captures = captures
            .iter()
            .map(|(name, ty, _)| (name.clone(), ty.clone()))
            .collect::<Vec<_>>();

        let lower_body = |return_type, observe_returns| {
            let mut child = FunctionLowerer::new(
                self.signatures,
                self.layouts,
                return_type,
                self.next_function_id.clone(),
                self.lifted_functions.clone(),
                self.budget.clone(),
                span,
            )?;
            child.inferred_closure_returns = observe_returns;
            child.mixed_async = self.mixed_async.clone();
            child.pending_signatures = self.pending_signatures.clone();
            child.native_fields = self.native_fields.clone();
            child.numeric_locals = self.numeric_locals.for_child(&function_captures);
            child.captures = function_captures.iter().cloned().collect();
            child.local_names = aliases.clone();
            for param in &ir_params {
                child.locals.insert(param.name.clone(), param.ty.clone());
            }
            child.lower_block_body("entry", body, params)?;
            Ok::<_, KuError>(child)
        };

        let saved_id = self.next_function_id.get();
        let saved_lifted = self.lifted_functions.borrow().len();
        let saved_handlers = self
            .mixed_async
            .as_ref()
            .map(|handlers| handlers.borrow().len());
        let mut child = lower_body(
            declared_return.clone().unwrap_or(IrType::Unknown),
            declared_return.is_none().then(Vec::new),
        )?;

        let return_type = if let Some(declared) = declared_return {
            declared
        } else {
            let reachable = reachable_block_ids(&child.blocks);
            if let Some(nullable_return) = inferred_nullable_closure_return(&child, &reachable) {
                // Choose the concrete type before lowering owned pending returns
                // through finally. Discard provisional nested bodies but retain
                // their charges against the original lowering budget.
                self.next_function_id.set(saved_id);
                self.lifted_functions.borrow_mut().truncate(saved_lifted);
                if let (Some(handlers), Some(len)) = (&self.mixed_async, saved_handlers) {
                    handlers.borrow_mut().truncate(len);
                }
                child = lower_body(nullable_return.clone(), None)?;
                nullable_return
            } else {
                let inferred = child
                    .blocks
                    .iter()
                    .filter(|block| reachable.contains(&block.id))
                    .find_map(|block| match &block.terminator {
                        IrTerminator::Return(Some(value)) if value.ty != IrType::Unknown => {
                            Some(value.ty.clone())
                        }
                        _ => None,
                    })
                    .unwrap_or(IrType::Null);
                resolve_closure_safepoint_return_type(&mut child.blocks, &inferred);
                inferred
            }
        };

        let cid = FunctionId(self.next_function_id.get());
        self.next_function_id.set(cid.0 + 1);
        let param_types = ir_params.iter().map(|param| param.ty.clone()).collect();
        let param_modes = ir_params.iter().map(|param| param.mode).collect();
        self.lifted_functions.borrow_mut().push(IrFunction {
            id: cid,
            name: format!("__ku_closure_{}", cid.0),
            params: ir_params,
            return_type: return_type.clone(),
            blocks: child.blocks,
            is_closure_body: true,
            captures: function_captures,
        });

        self.emit_temp(IrExpr {
            kind: IrExprKind::MakeClosure {
                function_id: cid,
                captures,
            },
            ty: IrType::Closure {
                params: param_types,
                param_modes,
                ret: Box::new(return_type),
            },
        })
    }

    /// Stage 6f: lower a local named function (`fn name(...) {...}` defined inside
    /// another function body) by reusing the closure-literal machinery. The body
    /// is lifted into a globally-unique `__ku_closure_{id}` function; the name is
    /// bound in the enclosing scope to a `MakeClosure` closure value so it can be
    /// called, passed as an argument, or stored (parity with the interpreter).
    ///
    /// Captures use `function_capture_names`, which excludes the function's own
    /// name, so the function never captures itself. Self-recursive calls in the
    /// body instead go straight to the lifted function with the running `__env`
    /// (see `self_recurse`), keeping the env free of a self-reference — no RC
    /// cycle, no leak.
    fn lower_local_function(&mut self, function: &crate::ast::FnDecl) -> KuResult<()> {
        self.budget
            .borrow_mut()
            .spend(function.params.len(), function.span)?;
        let name = function.name.clone();
        // Allocate the lifted function id first so the body can reference it for
        // self-recursive calls while it is still being lowered.
        let cid = FunctionId(self.next_function_id.get());
        self.next_function_id.set(cid.0 + 1);

        // Parameters must be annotated, exactly like a top-level function (rule 1).
        let mut ir_params = Vec::with_capacity(function.params.len());
        for param in &function.params {
            if param.ty.is_none() {
                return Err(KuError::runtime(
                    "local function parameter needs a type annotation for native lowering",
                    param.span,
                ));
            }
            ir_params.push(IrParam {
                name: param.name.clone(),
                ty: lower_optional_type(&param.ty, self.layouts),
                mode: param.mode,
            });
        }
        // A named function without a return declaration defaults to Null.
        let mut return_type = function
            .return_type
            .as_ref()
            .map(|ty| lower_type(ty, self.layouts))
            .unwrap_or(IrType::Null);

        self.numeric_locals
            .closure(&mut ir_params, &mut return_type);
        let param_types = ir_params.iter().map(|p| p.ty.clone()).collect::<Vec<_>>();
        // Captures = the function's free variables (its own name excluded) that
        // are boxed cells in the enclosing scope. Sorted for a stable env layout,
        // matching `lower_closure_literal`.
        let LoweredCaptureBindings {
            values: captures,
            aliases,
        } = self.lower_capture_bindings(
            crate::runtime::interpreter::function_capture_names(function)?,
            function.span,
        )?;
        let function_captures = captures
            .iter()
            .map(|(name, ty, _)| (name.clone(), ty.clone()))
            .collect::<Vec<_>>();

        let mut child = FunctionLowerer::new(
            self.signatures,
            self.layouts,
            return_type.clone(),
            self.next_function_id.clone(),
            self.lifted_functions.clone(),
            self.budget.clone(),
            function.span,
        )?;
        child.mixed_async = self.mixed_async.clone();
        child.pending_signatures = self.pending_signatures.clone();
        child.native_fields = self.native_fields.clone();
        child.numeric_locals = self.numeric_locals.for_child(&function_captures);
        child.captures = function_captures.iter().cloned().collect();
        child.local_names = aliases.clone();
        for param in &ir_params {
            child.locals.insert(param.name.clone(), param.ty.clone());
        }
        // Wire self-recursion: a call to `name` in the body reuses the running env.
        child.self_recurse = Some((name.clone(), cid, return_type.clone()));
        child.self_param_modes = ir_params.iter().map(|p| p.mode).collect();
        if let Some(handlers) = self.mixed_async.as_ref().filter(|_| function.is_async) {
            let mut declaration = function.clone();
            declaration.name = format!("__ku_closure_{}", cid.0);
            let typed_captures = function_captures
                .iter()
                .map(|(field, ty)| {
                    let source = aliases
                        .iter()
                        .find_map(|(source, alias)| (alias == field).then(|| source.clone()))
                        .unwrap_or_else(|| field.clone());
                    (source, field.clone(), ty.clone())
                })
                .collect();
            handlers.borrow_mut().push(MixedAsyncHandler {
                declaration,
                captures: typed_captures,
            });
            child.lower_block_body(
                "entry",
                &async_signature_placeholder(function.span),
                &function.params,
            )?;
        } else {
            child.lower_block_body("entry", &function.body, &function.params)?;
        }

        let param_modes = ir_params.iter().map(|p| p.mode).collect();
        self.lifted_functions.borrow_mut().push(IrFunction {
            id: cid,
            name: format!("__ku_closure_{}", cid.0),
            params: ir_params,
            return_type: return_type.clone(),
            blocks: child.blocks,
            is_closure_body: true,
            captures: function_captures,
        });

        // Bind the name in the enclosing scope as a first-class closure value.
        let closure_ty = IrType::Closure {
            params: param_types,
            param_modes,
            ret: Box::new(return_type),
        };
        let value = self.emit_temp(IrExpr {
            kind: IrExprKind::MakeClosure {
                function_id: cid,
                captures,
            },
            ty: closure_ty.clone(),
        })?;
        if self.binding_is_boxed(&name, function.span) {
            return self.push_cell_new(name, closure_ty, value, function.span);
        }
        let name = self.define_local(&name, closure_ty.clone());
        emit_ir_instruction!(
            self,
            IrInst::Let {
                name,
                ty: closure_ty,
                value,
            }
        );
        Ok(())
    }

    /// Stage 6f: when `name` is the enclosing local function's own name inside its
    /// lifted body, return the lifted function id and return type so the call site
    /// can emit a direct self-recursive call.
    fn self_recurse_target(&self, name: &str) -> Option<(FunctionId, IrType)> {
        self.self_recurse
            .as_ref()
            .filter(|(self_name, _, _)| self_name == name)
            .map(|(_, id, ret)| (*id, ret.clone()))
    }

    fn emit_temp(&mut self, value: IrExpr) -> KuResult<IrExpr> {
        self.emit_temp_with_safepoint(value, true)
    }

    fn emit_temp_for_borrow_result(
        &mut self,
        value: IrExpr,
        deferred_safepoint: Option<&mut bool>,
    ) -> KuResult<IrExpr> {
        let value = self.mark_nullable_clone(value);
        if let Some(deferred) = deferred_safepoint {
            *deferred |= ir_expr_needs_post_call_safepoint(&value);
            self.emit_temp_with_safepoint(value, false)
        } else {
            self.emit_temp(value)
        }
    }

    fn emit_temp_with_safepoint(
        &mut self,
        value: IrExpr,
        post_call_safepoint: bool,
    ) -> KuResult<IrExpr> {
        let value = self.mark_nullable_clone(value);
        // A void value (a call to a function with no return) has no result to
        // bind — binding it would emit invalid `void t0 = f(...)`. Hand the value
        // back to its statement, return or value-context consumer.
        if value.ty == IrType::Void {
            return Ok(value);
        }
        let id = TempId(self.next_temp_id);
        self.next_temp_id += 1;
        let ty = value.ty.clone();
        let borrowed = ir_expr_is_borrowed(&value) && ir_type_is_owned(&ty);
        let needs_safepoint = post_call_safepoint && ir_expr_needs_post_call_safepoint(&value);
        let needs_sync_guard = ir_expr_needs_sync_guard(&value);
        emit_ir_instruction!(
            self,
            IrInst::Temp {
                id,
                ty: ty.clone(),
                value,
            }
        );
        let result = IrExpr {
            kind: if borrowed {
                IrExprKind::BorrowedTemp(id)
            } else {
                IrExprKind::Temp(id)
            },
            ty,
        };
        if needs_sync_guard {
            // A borrowed-argument result has not been registered as a pending
            // root yet. Its actual new owner must be visible to the abort edge;
            // a borrowed alias must never release the caller's source instead.
            let fresh_owner = (!borrowed && ir_type_is_owned(&result.ty)).then(|| result.clone());
            self.emit_sync_guard(fresh_owner)?;
        }
        if needs_safepoint {
            self.emit_safepoint()?;
        }
        Ok(result)
    }

    /// Consume a callee/arithmetic signal before any source continuation. This
    /// is independent of deferred deadline polls during borrowed-argument setup.
    /// C handles ordinary fatal errors in its all-owned epilogue; this explicit
    /// edge only abandons fresh temporaries and resumes an existing cleanup.
    fn emit_sync_guard(&mut self, fresh_owner: Option<IrExpr>) -> KuResult<()> {
        let continue_block = self.next_block("sync_continue")?;
        let cleanup_block = self.next_block("sync_cleanup")?;
        // Charge the pending-root scan before cloning or constructing drops.
        self.budget
            .borrow_mut()
            .spend(self.pending_borrow_temporaries.len(), self.span)?;
        self.budget
            .borrow_mut()
            .spend(usize::from(fresh_owner.is_some()), self.span)?;
        self.current.terminator = IrTerminator::SyncGuard {
            continue_block,
            cleanup_block,
        };
        self.finish_current()?;

        self.start_block(cleanup_block, "sync_cleanup");
        // Pending roots are unique by owner kind. The newly returned owner can
        // precede registration, so deduplicate it against that same identity.
        // Typed drops clear headers; later structural frame drops are no-ops.
        if let Some(owner) = fresh_owner.filter(|owner| {
            ir_type_is_owned(&owner.ty)
                && !ir_expr_is_borrowed(owner)
                && !self
                    .pending_borrow_temporaries
                    .iter()
                    .any(|pending| pending.owner.kind == owner.kind)
        }) {
            self.emit_borrow_temporary_drop(owner)?;
        }
        let abandoned = self
            .pending_borrow_temporaries
            .iter()
            .rev()
            .map(|pending| pending.owner.clone())
            .collect::<Vec<_>>();
        for owner in abandoned {
            self.emit_borrow_temporary_drop(owner)?;
        }
        let cleanup_value =
            (self.return_type != IrType::Void).then(|| zero_expr(self.return_type.clone()));
        self.current.terminator = self.return_with_reason(
            cleanup_value,
            IrExpr {
                kind: IrExprKind::Literal("true".into()),
                ty: IrType::Bool,
            },
        )?;
        self.finish_current()?;
        self.start_block(continue_block, "sync_continue");
        Ok(())
    }

    /// Split the current block into a deadline branch, an internal timeout-return
    /// block, and a continuation block. Crucially, the timeout edge is produced by
    /// `return_terminator`: if lowering is currently inside a try with finally,
    /// the zero return payload is stored in the existing return slot and control
    /// visits `finally_return` (and then any enclosing finally) before leaving the
    /// frame. The TLS timeout flag remains set so callers repeat this structured
    /// unwind and the HTTP worker alone emits 504.
    fn emit_safepoint(&mut self) -> KuResult<()> {
        let continue_block = self.next_block("safepoint_continue")?;
        let timeout_block = self.next_block("safepoint_timeout")?;
        self.current.terminator = IrTerminator::Safepoint {
            continue_block,
            timeout_block,
        };
        self.finish_current()?;

        self.start_block(timeout_block, "safepoint_timeout");
        // A timeout abandons every active argument evaluation in this frame.
        // Release only its fresh borrowed roots before entering user finally;
        // the ordinary success edge still keeps those roots until its call.
        let abandoned = self
            .pending_borrow_temporaries
            .iter()
            .rev()
            .map(|pending| pending.owner.clone())
            .collect::<Vec<_>>();
        for owner in abandoned {
            self.emit_borrow_temporary_drop(owner)?;
        }
        let timeout_value =
            (self.return_type != IrType::Void).then(|| zero_expr(self.return_type.clone()));
        self.current.terminator = self.return_with_reason(
            timeout_value,
            IrExpr {
                kind: IrExprKind::Literal("true".into()),
                ty: IrType::Bool,
            },
        )?;
        self.finish_current()?;

        self.start_block(continue_block, "safepoint_continue");
        Ok(())
    }

    /// Stage 6b: build a `CellLoad` over `pointer` (a `Local`/`CapturedCell`
    /// cell expression) whose payload is `inner`.
    fn cell_load(&self, pointer: IrExprKind, inner: IrType) -> IrExpr {
        IrExpr {
            ty: inner.clone(),
            kind: IrExprKind::CellLoad(Box::new(IrExpr {
                kind: pointer,
                ty: IrType::Cell(Box::new(inner)),
            })),
        }
    }

    /// Stage 6b: the `CapturedCell` pointer expression for a captured name.
    fn captured_cell_expr(&self, name: &str) -> IrExpr {
        let name = self.local_ir_name(name);
        let ty = self
            .captures
            .get(name)
            .cloned()
            .unwrap_or(IrType::Cell(Box::new(IrType::Unknown)));
        IrExpr {
            kind: IrExprKind::CapturedCell(name.to_string()),
            ty,
        }
    }

    /// Stage 6b: the payload type if `name` is a boxed local cell in this scope.
    fn boxed_local_inner(&self, name: &str) -> Option<IrType> {
        match self.locals.get(self.local_ir_name(name)) {
            Some(IrType::Cell(inner)) => Some((**inner).clone()),
            _ => None,
        }
    }

    fn assignment_cell(&self, name: &str) -> Option<IrExpr> {
        let name = self.local_ir_name(name);
        if self.locals.contains_key(name) {
            self.boxed_local_inner(name).map(|inner| IrExpr {
                kind: IrExprKind::Local(name.to_string()),
                ty: IrType::Cell(Box::new(inner)),
            })
        } else if self.captures.contains_key(name) {
            Some(self.captured_cell_expr(name))
        } else {
            None
        }
    }

    fn binding_is_boxed(&self, name: &str, span: Span) -> bool {
        self.boxed.contains(&BoxedBindingSite::new(name, span))
    }

    /// Store an assignment result using the same binding/cell rules for plain
    /// and parallel destructuring assignment. Callers decide when to materialize
    /// the RHS; destructuring evaluates every RHS temp before invoking this
    /// helper, preserving its parallel-assignment semantics.
    fn store_or_define_name(
        &mut self,
        name: &str,
        value: IrExpr,
        span: Span,
        define_boxed: bool,
    ) -> KuResult<()> {
        self.nullable_facts
            .remove(self.local_ir_name(name).to_string().as_str());
        let expected = self
            .locals
            .get(self.local_ir_name(name))
            .or_else(|| self.captures.get(self.local_ir_name(name)))
            .map(|ty| match ty {
                IrType::Cell(inner) => inner.as_ref(),
                ty => ty,
            });
        let track = expected.is_none() && value.ty == IrType::Float;
        if expected == Some(&IrType::Float) && union::copy_sum(&value.ty) {
            self.numeric_locals.assignment(self.local_ir_name(name));
        }
        let value = nullable::coerce(value, expected);
        let value = if track {
            self.numeric_locals.initializer(name, span, value)
        } else {
            value
        };
        if let Some(cell) = self.assignment_cell(name) {
            emit_ir_instruction!(self, IrInst::CellStore { cell, value });
        } else if define_boxed && !self.locals.contains_key(self.local_ir_name(name)) {
            // First assignment to a to-be-boxed local: allocate its cell.
            let inner = value.ty.clone();
            self.push_cell_new(name.to_string(), inner, value, span)?;
        } else if self.locals.contains_key(self.local_ir_name(name)) {
            emit_ir_instruction!(
                self,
                IrInst::Store {
                    target: IrLValue::Local(self.local_ir_name(name).to_string()),
                    value,
                }
            );
        } else {
            let ty = value.ty.clone();
            let name = self.define_local(name, ty.clone());
            emit_ir_instruction!(self, IrInst::Let { name, ty, value });
        }
        if track {
            let ir_name = self.local_ir_name(name).to_owned();
            self.numeric_locals.remember(name, span, &ir_name);
        }
        Ok(())
    }

    /// Box a captured local into a fresh cell (rc=1), recording its
    /// `Cell(inner)` type. The native cell owns every payload whose ABI already
    /// has move/drop support, including aggregate/Result/function/KuValue values.
    fn push_cell_new(
        &mut self,
        name: String,
        inner: IrType,
        init: IrExpr,
        span: Span,
    ) -> KuResult<()> {
        let supported = is_copy_ir_type(&inner) || ir_type_is_owned(&inner);
        if !supported {
            return Err(KuError::runtime(
                format!("native closure capture of {inner} is not supported"),
                span,
            ));
        }
        let name = self.define_local(&name, IrType::Cell(Box::new(inner.clone())));
        emit_ir_instruction!(
            self,
            IrInst::CellNew {
                name,
                ty: inner,
                init,
            }
        );
        Ok(())
    }

    fn enum_variant(&self, expr: &Expr) -> Option<(&IrEnumLayout, &IrVariantLayout)> {
        let ExprKind::Field { target, name } = &expr.kind else {
            return None;
        };
        let ExprKind::Variable(enum_name) = &target.kind else {
            return None;
        };
        let layout = self
            .layouts
            .enums
            .iter()
            .find(|layout| layout.name == *enum_name)?;
        let variant = layout
            .variants
            .iter()
            .find(|variant| variant.name == *name)?;
        Some((layout, variant))
    }

    fn lower_match(&mut self, value: &Expr, arms: &[MatchArm], span: Span) -> KuResult<IrExpr> {
        let subject = self.lower_expr(value)?;
        let origin = self.current.id;
        let result_name = format!("__ku_match_{}", self.next_temp_id);
        self.next_temp_id += 1;
        let after_id = self.next_block("match_after")?;
        let mut result_ty = None;

        for arm in arms {
            let arm_id = self.next_block("match_arm")?;
            let next_id = self.next_block("match_next")?;
            let mut bindings = HashMap::new();
            let condition =
                self.lower_match_pattern(&arm.pattern, subject.clone(), &mut bindings)?;
            self.current.terminator = IrTerminator::Branch {
                condition,
                then_block: arm_id,
                else_block: next_id,
            };
            self.finish_current()?;

            self.start_block(arm_id, "match_arm");
            let mut binding_names = bindings.keys().cloned().collect::<Vec<_>>();
            binding_names.sort();
            let pattern_undo = self.push_pattern_bindings(bindings);
            if let Some(guard) = &arm.guard {
                let pending_floor = self.pending_borrow_temporaries.len();
                let mut probes = Vec::new();
                for name in &binding_names {
                    let bound = &self.pattern_bindings[name];
                    if !ir_type_is_owned(&bound.ty)
                        || !crate::checker::expr_uses_name(guard, name, false)
                    {
                        continue;
                    }
                    // Guards may consume a binding. Give them the same
                    // independent candidate as the interpreter while keeping
                    // the scrutinee available for subsequent arms.
                    let copy = intrinsic_expr("__ku_clone", vec![bound.clone()], bound.ty.clone());
                    let probe = self.emit_temp(copy)?;
                    self.pending_borrow_temporaries
                        .push(PendingBorrowTemporary {
                            owner: probe.clone(),
                            error_block: self
                                .try_handlers
                                .last()
                                .map(|handler| handler.error_block),
                        });
                    probes.push(probe.clone());
                    self.pattern_bindings.insert(name.clone(), probe);
                }
                let guard = self.lower_expr(guard)?;
                self.pending_borrow_temporaries.truncate(pending_floor);
                let value_id = self.next_block("match_value")?;
                let rejected_id = if probes.is_empty() {
                    next_id
                } else {
                    self.next_block("match_guard_rejected")?
                };
                self.current.terminator = IrTerminator::Branch {
                    condition: guard,
                    then_block: value_id,
                    else_block: rejected_id,
                };
                self.finish_current()?;
                if rejected_id != next_id {
                    self.start_block(rejected_id, "match_guard_rejected");
                    for probe in probes.into_iter().rev() {
                        self.emit_borrow_temporary_drop(probe)?;
                    }
                    self.current.terminator = IrTerminator::Jump(next_id);
                    self.finish_current()?;
                }
                self.start_block(value_id, "match_value");
            }
            // Materialize each binding that is a computed projection (an enum
            // payload access, which moves-and-clears the slot when its type is
            // owned) only after the guard accepts. Candidate temps from the
            // guard already represent the selected arm's bindings.
            for name in binding_names {
                let bound = self.pattern_bindings[&name].clone();
                if matches!(
                    bound.kind,
                    IrExprKind::Local(_) | IrExprKind::Temp(_) | IrExprKind::Literal(_)
                ) {
                    continue;
                }
                let temp = self.emit_temp(bound)?;
                self.pattern_bindings.insert(name, temp);
            }
            // The checker uses the first arm as the result type and accepts
            // both T and null in subsequent arms of a T | null match.
            let arm_value = nullable::coerce(self.lower_expr(&arm.value)?, result_ty.as_ref());
            if let Some(expected) = &result_ty {
                if expected != &arm_value.ty {
                    self.pop_pattern_bindings(pattern_undo);
                    return Err(KuError::runtime(
                        "match arm result types changed after checking",
                        arm.span,
                    ));
                }
            } else {
                result_ty = Some(arm_value.ty.clone());
            }
            // A void-result match (its arms are statements) has no value to store —
            // run the arm's expression for its side effects instead of storing it
            // into a (would-be `void`) result local.
            if arm_value.ty == IrType::Void {
                emit_ir_instruction!(self, IrInst::Expr(arm_value));
            } else {
                emit_ir_instruction!(
                    self,
                    IrInst::Store {
                        target: IrLValue::Local(result_name.clone()),
                        value: arm_value,
                    }
                );
            }
            if self.current.terminator == IrTerminator::Next {
                self.current.terminator = IrTerminator::Jump(after_id);
            }
            self.finish_current()?;
            self.pop_pattern_bindings(pattern_undo);
            self.start_block(next_id, "match_next");
        }

        emit_ir_instruction!(
            self,
            IrInst::Panic(IrExpr {
                kind: IrExprKind::Literal("\"match expression did not match any arm\"".to_string()),
                ty: IrType::Str,
            })
        );
        self.current.terminator = IrTerminator::Unreachable;
        self.finish_current()?;

        let ty =
            result_ty.ok_or_else(|| KuError::runtime("match requires at least one arm", span))?;
        // A void match produces no value, so it needs no result local.
        if ty == IrType::Void {
            self.start_block(after_id, "match_after");
            return Ok(IrExpr {
                kind: IrExprKind::Literal("0".to_string()),
                ty: IrType::Void,
            });
        }
        let origin_block = self
            .blocks
            .iter_mut()
            .find(|block| block.id == origin)
            .ok_or_else(|| KuError::runtime("missing match origin block", span))?;
        // Match inserts into an already finalized origin, not current.
        self.budget
            .borrow_mut()
            .instruction(origin_block.instructions.len(), span)?;
        origin_block.instructions.push(IrInst::Let {
            name: result_name.clone(),
            ty: ty.clone(),
            value: zero_expr(ty.clone()),
        });
        self.start_block(after_id, "match_after");
        Ok(IrExpr {
            kind: IrExprKind::Local(result_name),
            ty,
        })
    }

    fn lower_match_pattern(
        &self,
        pattern: &MatchPattern,
        value: IrExpr,
        bindings: &mut HashMap<String, IrExpr>,
    ) -> KuResult<IrExpr> {
        self.budget.borrow_mut().spend(1, self.span)?;
        match pattern {
            MatchPattern::Wildcard => Ok(bool_literal(true)),
            MatchPattern::Binding(name) => {
                bindings.insert(name.clone(), value);
                Ok(bool_literal(true))
            }
            MatchPattern::Literal(literal) => Ok(IrExpr {
                kind: IrExprKind::Binary {
                    left: Box::new(value),
                    op: BinaryOp::Equal,
                    right: Box::new(IrExpr {
                        kind: IrExprKind::Literal(literal_text(literal)),
                        ty: literal_type(literal),
                    }),
                },
                ty: IrType::Bool,
            }),
            MatchPattern::EnumVariant {
                enum_name,
                variant,
                fields,
            } => {
                let layout = self
                    .layouts
                    .enums
                    .iter()
                    .find(|layout| layout.name == *enum_name)
                    .ok_or_else(|| {
                        KuError::runtime(format!("undefined enum '{enum_name}'"), Span::default())
                    })?;
                let variant_layout = layout
                    .variants
                    .iter()
                    .find(|candidate| candidate.name == *variant)
                    .ok_or_else(|| {
                        KuError::runtime(
                            format!("enum '{enum_name}' has no variant '{variant}'"),
                            Span::default(),
                        )
                    })?;
                let mut condition = IrExpr {
                    kind: IrExprKind::Binary {
                        left: Box::new(enum_tag_expr(value.clone())),
                        op: BinaryOp::Equal,
                        right: Box::new(IrExpr {
                            kind: IrExprKind::Literal(variant_layout.tag.to_string()),
                            ty: IrType::Int,
                        }),
                    },
                    ty: IrType::Bool,
                };
                for (pattern, field) in fields.iter().zip(&variant_layout.fields) {
                    let payload = intrinsic_expr(
                        format!("__ku_enum_payload:{variant}:{}", field.name),
                        vec![value.clone()],
                        field.ty.clone(),
                    );
                    let field_condition = self.lower_match_pattern(pattern, payload, bindings)?;
                    condition = and_expr(condition, field_condition);
                }
                Ok(condition)
            }
        }
    }

    fn emit_try_unwrap(&mut self, result: IrExpr, ty: IrType) -> KuResult<IrExpr> {
        let result = match result.kind {
            IrExprKind::Local(_) | IrExprKind::Temp(_) => result,
            _ => self.emit_temp(result)?,
        };
        let id = TempId(self.next_temp_id);
        self.next_temp_id += 1;
        let ok_block = self.next_block("try_ok")?;
        let err_block = self.next_block("try_err")?;
        self.current.terminator = IrTerminator::ResultBranch {
            result: result.clone(),
            ok_block,
            err_block,
        };
        self.finish_current()?;

        self.start_block(err_block, "try_err");
        self.current.terminator = self.err_terminator(result.clone())?;
        self.finish_current()?;

        self.start_block(ok_block, "try_ok");
        emit_ir_instruction!(
            self,
            IrInst::BindOk {
                id,
                ty: ty.clone(),
                result,
            }
        );
        Ok(IrExpr {
            kind: IrExprKind::Temp(id),
            ty,
        })
    }

    fn err_terminator(&mut self, result: IrExpr) -> KuResult<IrTerminator> {
        let error_block = self.try_handlers.last().map(|handler| handler.error_block);
        let aborted = self
            .pending_borrow_temporaries
            .iter()
            .rev()
            .filter(|pending| pending.error_block == error_block)
            .map(|pending| pending.owner.clone())
            .collect::<Vec<_>>();
        for owner in aborted {
            self.emit_borrow_temporary_drop(owner)?;
        }
        // Do not remove compile-time records here: the sibling success edge
        // still owns them and emits its normal post-call cleanup.
        self.guard_cleanup_escape(self.try_handlers.len().checked_sub(1), Some(&result))?;
        // The try error slot stores just the bare KuError — the part shared by
        // every Result type — so `?` operators unwrapping different Result types
        // inside one try block all target a single, consistently-typed slot
        // (otherwise the first `?`'s Result type would pin the slot and a later
        // `?` of another type would clash). `result` is either a failed Result
        // (take its `.error`) or an already-extracted error being re-propagated
        // out of a finally block (use it as-is).
        let error_ty = error_ir_type();
        let is_error = matches!(&result.ty, IrType::Named(name) if name == "__ku_error_type");
        let error_value = if is_error {
            result.clone()
        } else {
            IrExpr {
                kind: IrExprKind::Field {
                    target: Box::new(result.clone()),
                    name: "error".to_string(),
                },
                ty: error_ty.clone(),
            }
        };
        if let Some(handler) = self.try_handlers.last().cloned() {
            let error_name = handler.error_name;
            if self.locals.contains_key(&error_name) {
                emit_ir_instruction!(
                    self,
                    IrInst::Store {
                        target: IrLValue::Local(error_name.clone()),
                        value: error_value,
                    }
                );
            } else {
                self.locals.insert(error_name.clone(), error_ty.clone());
                emit_ir_instruction!(
                    self,
                    IrInst::Let {
                        name: error_name.clone(),
                        ty: error_ty.clone(),
                        value: error_value,
                    }
                );
            }
            let result = if self.retire_foreach_before_try_transfer(handler.loop_floor)? {
                // The original Result owner may have retired with the body.
                IrExpr {
                    kind: IrExprKind::Local(error_name),
                    ty: error_ty,
                }
            } else {
                result
            };
            Ok(IrTerminator::JumpErr {
                result,
                target: handler.error_block,
            })
        } else {
            Ok(IrTerminator::PropagateErr(result))
        }
    }

    fn return_terminator(&mut self, value: Option<IrExpr>) -> KuResult<IrTerminator> {
        self.return_with_reason(
            value,
            IrExpr {
                kind: IrExprKind::Literal("false".into()),
                ty: IrType::Bool,
            },
        )
    }

    fn return_with_reason(
        &mut self,
        value: Option<IrExpr>,
        reason: IrExpr,
    ) -> KuResult<IrTerminator> {
        // A catch-only inner try cannot hide an enclosing return-finally.
        // Error propagation intentionally keeps its different nearest-catch rule.
        let destination =
            self.try_handlers
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, handler)| {
                    handler
                        .return_block
                        .map(|block| (index, handler.clone(), block))
                });
        // Materialize before branching: either the ordinary route owns this
        // value or the selected attempt discards it, never both. Do not add a
        // new clock poll while staging an already-selected timeout's zero.
        let value = match value {
            Some(value) if value.ty == IrType::Void => {
                // A void call has no temp, including outside a finally attempt.
                // Execute once, consume its signal, then preserve the existing
                // post-call deadline poll before routing this ordinary Return.
                let needs_safepoint = ir_expr_needs_post_call_safepoint(&value);
                let needs_sync_guard = ir_expr_needs_sync_guard(&value);
                emit_ir_instruction!(self, IrInst::Expr(value));
                if needs_sync_guard {
                    self.emit_sync_guard(None)?;
                }
                if needs_safepoint {
                    self.emit_safepoint()?;
                }
                None
            }
            // The private inference-time zero is side-effect-free and owns no
            // allocation. Keep its tag visible across attempt-floor branches
            // so lifted-return resolution can later assign the concrete type.
            Some(value) if !self.cleanup_attempts.is_empty() && !is_unknown_native_zero(&value) => {
                Some(self.emit_temp_with_safepoint(value, false)?)
            }
            value => value,
        };
        self.guard_cleanup_escape(
            destination.as_ref().map(|(index, _, _)| *index),
            value.as_ref(),
        )?;
        let Some((_, handler, return_block)) = destination else {
            return Ok(IrTerminator::Return(value));
        };
        if let (Some(name), Some(value)) = (handler.return_name, value) {
            emit_ir_instruction!(
                self,
                IrInst::Store {
                    target: IrLValue::Local(name),
                    value,
                }
            );
        }
        let reason_name = handler.return_reason.ok_or_else(|| {
            KuError::runtime("missing pending-return reason in IR finally", self.span)
        })?;
        emit_ir_instruction!(
            self,
            IrInst::Store {
                target: IrLValue::Local(reason_name),
                value: reason,
            }
        );
        self.retire_foreach_before_try_transfer(handler.loop_floor)?;
        Ok(IrTerminator::Jump(return_block))
    }

    /// Guard only transfers crossing a conditional attempt's lexical floor.
    /// The true branch discards this new escaping outcome and resumes the
    /// attempt's original pending timeout. A false inner reason may continue to
    /// a local catch before encountering any true outer boundary.
    fn guard_cleanup_escape(
        &mut self,
        destination: Option<usize>,
        payload: Option<&IrExpr>,
    ) -> KuResult<()> {
        for index in (0..self.cleanup_attempts.len()).rev() {
            let attempt = self.cleanup_attempts[index].clone();
            if destination.is_some_and(|destination| destination >= attempt.handler_floor) {
                break;
            }
            let suppress_block = self.next_block("cleanup_escape_suppress")?;
            let ordinary_block = self.next_block("cleanup_escape_ordinary")?;
            self.current.terminator = IrTerminator::Branch {
                condition: IrExpr {
                    kind: IrExprKind::Local(attempt.reason),
                    ty: IrType::Bool,
                },
                then_block: suppress_block,
                else_block: ordinary_block,
            };
            self.finish_current()?;

            self.start_block(suppress_block, "cleanup_escape_suppress");
            if let Some(payload) = payload.filter(|payload| ir_type_is_owned(&payload.ty)) {
                // Reuse the existing typed in-place drop intrinsic: it clears
                // the owner, making later structural frame cleanup a no-op.
                self.emit_borrow_temporary_drop(payload.clone())?;
            }
            self.current.terminator = IrTerminator::Jump(attempt.finish_block);
            self.finish_current()?;
            self.start_block(ordinary_block, "cleanup_escape_ordinary");
        }
        Ok(())
    }

    fn admit_instruction(&mut self) -> KuResult<()> {
        self.budget
            .borrow_mut()
            .instruction(self.current.instructions.len(), self.span)
    }

    fn next_block(&mut self, _name: &str) -> KuResult<BlockId> {
        self.budget
            .borrow_mut()
            .block(self.next_block_id, self.span)?;
        let id = BlockId(self.next_block_id);
        self.next_block_id += 1;
        Ok(id)
    }

    fn start_block(&mut self, id: BlockId, name: &str) {
        self.current = IrBlock {
            id,
            name: format!("{name}{}", id.0),
            instructions: Vec::new(),
            terminator: IrTerminator::Next,
        };
    }

    fn finish_current(&mut self) -> KuResult<()> {
        // next_block already paid for this ID; the placeholder created below is
        // not an emitted block and must not consume another admission token.
        self.budget
            .borrow_mut()
            .finish_block(self.blocks.len(), self.span)?;
        let mut next = IrBlock {
            id: BlockId(self.next_block_id),
            name: format!("block{}", self.next_block_id),
            instructions: Vec::new(),
            terminator: IrTerminator::Next,
        };
        std::mem::swap(&mut self.current, &mut next);
        self.blocks.push(next);
        Ok(())
    }
}

fn http_response_clone_may_signal(ty: &IrType) -> bool {
    match ty {
        IrType::Named(name) => name == HTTP_RESPONSE_TYPE,
        IrType::Result(inner) => http_response_clone_may_signal(inner),
        _ => false,
    }
}

/// Scalar binary64 division (including int/float) must reject both signs
/// of zero before C evaluates the operator. Keep statically nonzero literal
/// divisors on the old path. Tagged arithmetic uses its own checked intrinsic.
pub(crate) fn guarded_float_division(expr: &IrExpr) -> Option<(&IrExpr, &IrExpr)> {
    let IrExprKind::Binary {
        left,
        op: BinaryOp::Divide,
        right,
    } = &expr.kind
    else {
        return None;
    };
    if expr.ty != IrType::Float
        || !matches!(
            (&left.ty, &right.ty),
            (IrType::Float, IrType::Int | IrType::Float) | (IrType::Int, IrType::Float)
        )
    {
        return None;
    }
    if let IrExprKind::Literal(raw) = &right.kind {
        if raw.parse::<f64>().is_ok_and(|x| x.is_finite() && x != 0.0) {
            return None;
        }
    }
    Some((left, right))
}

/// Operations whose fresh native result cannot be used until the synchronous
/// return mailbox has been consumed.
pub(crate) fn ir_expr_needs_sync_guard(expr: &IrExpr) -> bool {
    if guarded_float_division(expr).is_some() {
        return true;
    }
    if let IrExprKind::Call {
        kind: IrCallKind::Intrinsic(name),
        args,
        ..
    } = &expr.kind
    {
        if name == "__ku_optional_select" {
            return args.get(1).is_some_and(ir_expr_needs_sync_guard);
        }
    }
    if matches!(&expr.kind,IrExprKind::Call{kind:IrCallKind::Intrinsic(name),args,..} if name=="__ku_clone" && args.first().is_some_and(|x| http_response_clone_may_signal(&x.ty)))
    {
        return true;
    }
    if matches!(&expr.kind, IrExprKind::Call { kind: IrCallKind::Intrinsic(name), .. }
        if matches!(name.as_str(), "__ku_http_json_status" | "__ku_http_json_response" | "__ku_http_response_from_object_owned" | "__ku_http_response_from_object_view" | "__ku_http_response_from_value_owned" | "__ku_http_response_from_value_view" | "__ku_http_response_headers_read" | "__ku_http_headers_get" | "__ku_http_response_headers_prepare" | "__ku_http_client_config_field_int" | "__ku_http_client_config_field_str" | "__ku_http_response_public_value" | "http.get" | "http.post" | "http.request" | "http.client"
            | "__ku_object_path_read" | "__ku_object_path_write" | "__ku_object_path_validate"
            | "__ku_union_math" | "__ku_object_take_required" | "__ku_object_pattern_convert" | "__ku_object_required_field" | "__ku_string_at"
            | "__ku_object_optional_field" | "__ku_value_optional_field"
            | "__ku_object_optional_field_view" | "__ku_value_optional_field_view"
            | "time.from_unix" | "time.from_millis" | "time.add" | "time.sub" | "time.diff" | "time.elapsed"))
    {
        return true;
    }
    if ir_expr_needs_post_call_safepoint(expr) {
        return true;
    }
    if expr.ty != IrType::Int {
        return false;
    }
    match &expr.kind {
        IrExprKind::Unary {
            op: UnaryOp::Negate,
            expr,
        } => expr.ty == IrType::Int,
        IrExprKind::Binary { left, op, right } => {
            left.ty == IrType::Int
                && right.ty == IrType::Int
                && matches!(
                    op,
                    BinaryOp::Add
                        | BinaryOp::Subtract
                        | BinaryOp::Multiply
                        | BinaryOp::Divide
                        | BinaryOp::Remainder
                )
        }
        _ => false,
    }
}

/// Indexing an object by key can produce a tagged value even when every
/// element turns out to be a string. Only this join needs the dynamic type
/// check, sync error guard and cooperative unwind. Keep [str] unchanged.
pub(crate) fn is_tagged_array_join(name: &str, args: &[IrExpr]) -> bool {
    name == "array.join"
        && matches!(args, [IrExpr { ty: IrType::Array(inner), .. }, IrExpr { ty: IrType::Str, .. }]
            if matches!(inner.as_ref(), IrType::Named(name) if name == "__ku_value"))
}

/// Calls into Ku code can discover a cooperative handler timeout in a deeper
/// frame, so their caller must poll immediately afterward and continue the
/// structured unwind. `array.map` is an intrinsic, but invokes a Ku closure from
/// its generated loop and participates in the same protocol.
fn ir_expr_needs_post_call_safepoint(expr: &IrExpr) -> bool {
    match &expr.kind {
        IrExprKind::Call {
            kind: IrCallKind::Direct(_) | IrCallKind::Indirect,
            ..
        } => true,
        IrExprKind::Call {
            kind: IrCallKind::Intrinsic(name),
            args,
            ..
        } if is_tagged_array_join(name, args) => true,
        IrExprKind::Call {
            kind: IrCallKind::Intrinsic(name),
            ..
        } => matches!(
            name.as_str(),
            "http.get"
                | "http.post"
                | "http.request"
                | "array.map"
                | "array.concat"
                | "array.first"
                | "array.last"
                | "__ku_clone_nullable"
                | "time.date"
                | "time.datetime"
                | "time.format"
                | "time.parse"
                | "time.parts"
                | "time.weekday"
                | "__ku_calendar_field_int"
                | "__ku_calendar_field_str"
                | "time.sleep"
                | "string.trim"
                | "string.lower"
                | "string.upper"
                | "zstd.compress"
                | "zstd.decompress"
                | "gzip.compress"
                | "gzip.decompress"
                | "deflate.compress"
                | "deflate.decompress"
        ),
        _ => false,
    }
}

fn inferred_nullable_closure_return(
    lowered: &FunctionLowerer<'_>,
    reachable: &HashSet<BlockId>,
) -> Option<IrType> {
    let returns = lowered.inferred_closure_returns.as_ref()?;
    if returns.is_empty() {
        return None;
    }
    let mut has_null = lowered.blocks.last().is_some_and(|block| {
        block.terminator == IrTerminator::Next && reachable.contains(&block.id)
    });
    let mut payload = None;
    for (block, ty) in returns {
        if !reachable.contains(block) {
            continue;
        }
        if matches!(ty, IrType::Null | IrType::Void) {
            has_null = true;
            continue;
        }
        let ty = match ty {
            IrType::Nullable(inner) => inner.as_ref(),
            other => other,
        };
        if !matches!(ty, IrType::Int | IrType::Float | IrType::Bool | IrType::Str)
            || payload.is_some_and(|previous| previous != ty)
        {
            return None;
        }
        payload = Some(ty);
    }
    if has_null {
        payload.cloned().map(nullable::nullable_type)
    } else {
        None
    }
}

/// Unannotated closure bodies are lowered with an Unknown return seed so their
/// source returns can drive inference. Timeout/signal cleanup paths created during
/// that pass therefore contain Unknown-typed zero payloads (and a try/finally
/// return slot may be Unknown too). Once inference succeeds, make only those
/// synthetic return artifacts concrete; ordinary Unknown expressions retain
/// their diagnostic meaning.
fn resolve_closure_safepoint_return_type(blocks: &mut [IrBlock], return_type: &IrType) {
    const RETURN_SLOT_PREFIX: &str = "__ku_return_";

    for block in blocks {
        for instruction in &mut block.instructions {
            match instruction {
                IrInst::Let { name, ty, value }
                    if name.starts_with(RETURN_SLOT_PREFIX) && *ty == IrType::Unknown =>
                {
                    *ty = return_type.clone();
                    if is_unknown_native_zero(value) {
                        *value = zero_expr(return_type.clone());
                    }
                }
                IrInst::Store {
                    target: IrLValue::Local(name),
                    value,
                } if name.starts_with(RETURN_SLOT_PREFIX) && is_unknown_native_zero(value) => {
                    *value = zero_expr(return_type.clone());
                }
                _ => {}
            }
        }

        if let IrTerminator::Return(Some(value)) = &mut block.terminator {
            // Attempt-floor guards can change the block name. The private
            // native-zero tag, not a user Unknown expression, is authoritative.
            let timeout_zero = is_unknown_native_zero(value);
            let return_slot = matches!(
                &value.kind,
                IrExprKind::Local(name) if name.starts_with(RETURN_SLOT_PREFIX)
            ) && value.ty == IrType::Unknown;
            if timeout_zero {
                *value = zero_expr(return_type.clone());
            } else if return_slot {
                value.ty = return_type.clone();
            }
        }
    }
}

fn is_unknown_native_zero(expr: &IrExpr) -> bool {
    expr.ty == IrType::Unknown
        && matches!(&expr.kind, IrExprKind::Literal(value) if value == "<native-zero>")
}

fn lower_type(ty: &TypeName, layouts: &IrLayoutTable) -> IrType {
    match ty {
        TypeName::Int => IrType::Int,
        TypeName::Float => IrType::Float,
        TypeName::Bool => IrType::Bool,
        TypeName::String => IrType::Str,
        TypeName::Null => IrType::Null,
        TypeName::Array(inner) => IrType::Array(Box::new(lower_type(inner, layouts))),
        TypeName::Result(inner) => IrType::Result(Box::new(lower_type(inner, layouts))),
        // A function-type annotation (`fn(int): int`) lowers to the same
        // monomorphized closure type as a closure value, so typed function
        // bindings and function-typed parameters share one representation.
        TypeName::Function {
            params,
            param_modes,
            return_type,
            ..
        } => IrType::Closure {
            params: params.iter().map(|p| lower_type(p, layouts)).collect(),
            param_modes: param_modes.clone(),
            ret: Box::new(lower_type(return_type, layouts)),
        },
        TypeName::Union(parts) => union::lower(parts, |arm| lower_type(arm, layouts)),
        TypeName::Custom(name) if name.starts_with("@ku_object_") => {
            IrType::Named("__ku_object".into())
        }
        TypeName::Custom(name) if name == "@ku_value" => IrType::Named("__ku_value".into()),
        TypeName::Custom(name) if layouts.enums.iter().any(|layout| layout.name == *name) => {
            enum_ir_type(name)
        }
        TypeName::Custom(name)
            if name == "KuValue" && !layouts.structs.iter().any(|layout| layout.name == *name) =>
        {
            IrType::Named("__ku_value".to_string())
        }
        TypeName::Custom(name)
            if name == "HttpRequest"
                && !layouts.structs.iter().any(|layout| layout.name == *name) =>
        {
            IrType::Named(HTTP_REQUEST_TYPE.to_string())
        }
        TypeName::Custom(name)
            if name == "HttpResponse"
                && !layouts.structs.iter().any(|layout| layout.name == *name) =>
        {
            IrType::Named(HTTP_RESPONSE_TYPE.to_string())
        }
        TypeName::Custom(name) => IrType::Named(name.clone()),
    }
}

fn lower_optional_type(ty: &Option<TypeName>, layouts: &IrLayoutTable) -> IrType {
    ty.as_ref()
        .map(|ty| lower_type(ty, layouts))
        .unwrap_or(IrType::Unknown)
}

fn lower_layouts(program: &Program) -> IrLayoutTable {
    let struct_names = program
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Struct(decl) => Some(decl.name.clone()),
            _ => None,
        })
        .collect::<HashSet<_>>();
    let enum_names = program
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Enum(decl) => Some(decl.name.clone()),
            _ => None,
        })
        .collect::<HashSet<_>>();
    let mut structs = Vec::new();
    let mut enums = Vec::new();
    for item in &program.items {
        match item {
            Item::Struct(decl) => {
                structs.push(lower_struct_layout(decl, &enum_names, &struct_names))
            }
            Item::Enum(decl) => enums.push(lower_enum_layout(decl, &enum_names, &struct_names)),
            _ => {}
        }
    }
    IrLayoutTable { structs, enums }
}

fn lower_struct_layout(
    decl: &StructDecl,
    enum_names: &HashSet<String>,
    struct_names: &HashSet<String>,
) -> IrStructLayout {
    IrStructLayout {
        name: decl.name.clone(),
        fields: decl
            .fields
            .iter()
            .enumerate()
            .map(|(offset, field)| IrFieldLayout {
                name: field.name.clone(),
                ty: lower_layout_type(&field.ty, enum_names, struct_names),
                offset,
                is_async_callable: matches!(
                    field.ty,
                    Some(TypeName::Function { is_async: true, .. })
                ),
            })
            .collect(),
    }
}

fn lower_enum_layout(
    decl: &EnumDecl,
    enum_names: &HashSet<String>,
    struct_names: &HashSet<String>,
) -> IrEnumLayout {
    IrEnumLayout {
        name: decl.name.clone(),
        variants: decl
            .variants
            .iter()
            .enumerate()
            .map(|(tag, variant)| IrVariantLayout {
                name: variant.name.clone(),
                tag,
                fields: variant
                    .fields
                    .iter()
                    .enumerate()
                    .map(|(offset, field)| IrFieldLayout {
                        name: field.name.clone(),
                        ty: lower_layout_type(&field.ty, enum_names, struct_names),
                        offset,
                        is_async_callable: matches!(
                            field.ty,
                            Some(TypeName::Function { is_async: true, .. })
                        ),
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn lower_layout_type(
    ty: &Option<TypeName>,
    enum_names: &HashSet<String>,
    struct_names: &HashSet<String>,
) -> IrType {
    fn lower(
        ty: &TypeName,
        enum_names: &HashSet<String>,
        struct_names: &HashSet<String>,
    ) -> IrType {
        match ty {
            TypeName::Int => IrType::Int,
            TypeName::Float => IrType::Float,
            TypeName::Bool => IrType::Bool,
            TypeName::String => IrType::Str,
            TypeName::Null => IrType::Null,
            TypeName::Array(inner) => {
                IrType::Array(Box::new(lower(inner, enum_names, struct_names)))
            }
            TypeName::Result(inner) => {
                IrType::Result(Box::new(lower(inner, enum_names, struct_names)))
            }
            TypeName::Function {
                params,
                param_modes,
                return_type,
                ..
            } => IrType::Closure {
                params: params
                    .iter()
                    .map(|p| lower(p, enum_names, struct_names))
                    .collect(),
                param_modes: param_modes.clone(),
                ret: Box::new(lower(return_type, enum_names, struct_names)),
            },
            TypeName::Union(parts) => {
                union::lower(parts, |arm| lower(arm, enum_names, struct_names))
            }
            TypeName::Custom(name) if enum_names.contains(name) => enum_ir_type(name),
            TypeName::Custom(name) if name == "KuValue" && !struct_names.contains(name) => {
                IrType::Named("__ku_value".to_string())
            }
            TypeName::Custom(name) => IrType::Named(name.clone()),
        }
    }
    ty.as_ref()
        .map(|ty| lower(ty, enum_names, struct_names))
        .unwrap_or(IrType::Unknown)
}

fn bool_literal(value: bool) -> IrExpr {
    IrExpr {
        kind: IrExprKind::Literal(value.to_string()),
        ty: IrType::Bool,
    }
}

fn and_expr(left: IrExpr, right: IrExpr) -> IrExpr {
    if left == bool_literal(true) {
        return right;
    }
    if right == bool_literal(true) {
        return left;
    }
    IrExpr {
        kind: IrExprKind::Binary {
            left: Box::new(left),
            op: BinaryOp::And,
            right: Box::new(right),
        },
        ty: IrType::Bool,
    }
}

const ENUM_TYPE_PREFIX: &str = "__ku_enum_type:";

fn enum_ir_type(name: &str) -> IrType {
    IrType::Named(format!("{ENUM_TYPE_PREFIX}{name}"))
}

fn enum_type_name(name: &str) -> Option<&str> {
    name.strip_prefix(ENUM_TYPE_PREFIX)
}

fn enum_tag_expr(value: IrExpr) -> IrExpr {
    intrinsic_expr("__ku_enum_tag", vec![value], IrType::Int)
}

fn intrinsic_expr(name: impl Into<String>, args: Vec<IrExpr>, ty: IrType) -> IrExpr {
    let name = name.into();
    IrExpr {
        kind: IrExprKind::Call {
            callee: Box::new(IrExpr {
                kind: IrExprKind::Local(name.clone()),
                ty: IrType::Function,
            }),
            args,
            kind: IrCallKind::Intrinsic(name),
        },
        ty,
    }
}

fn zero_expr(ty: IrType) -> IrExpr {
    if matches!(ty, IrType::Nullable(_)) {
        return intrinsic_expr("__ku_nullable_null", vec![], ty);
    }
    IrExpr {
        kind: IrExprKind::Literal("<native-zero>".to_string()),
        ty,
    }
}

pub(crate) const ERROR_FIELDS: [&str; 3] = ["domain", "code", "message"];

struct InlineErrorFields<'a> {
    fields: &'a [(String, Expr)],
    layout_order: [usize; 3],
}

fn inline_error_fields(value: &Expr) -> Option<InlineErrorFields<'_>> {
    let ExprKind::ObjectLiteral { fields } = &value.kind else {
        return None;
    };
    if fields.len() != ERROR_FIELDS.len() {
        return None;
    }
    let mut indices = [None; ERROR_FIELDS.len()];
    for (index, (name, _)) in fields.iter().enumerate() {
        let offset = ERROR_FIELDS.iter().position(|field| *field == name)?;
        indices[offset] = Some(index);
    }
    Some(InlineErrorFields {
        fields,
        layout_order: [indices[0]?, indices[1]?, indices[2]?],
    })
}

fn error_ir_type() -> IrType {
    IrType::Named("__ku_error_type".to_string())
}

fn literal_text(literal: &Literal) -> String {
    match literal {
        Literal::Int(value) => value.to_string(),
        Literal::Float(value) => value.to_string(),
        Literal::Bool(value) => value.to_string(),
        Literal::String(value) | Literal::TemplateString(value) => format!("{value:?}"),
        Literal::InputTemplate(_) => "<input-template>".into(),
        Literal::Null => "null".to_string(),
    }
}

fn literal_type(literal: &Literal) -> IrType {
    match literal {
        Literal::Int(_) => IrType::Int,
        Literal::Float(_) => IrType::Float,
        Literal::Bool(_) => IrType::Bool,
        Literal::String(_) | Literal::TemplateString(_) => IrType::Str,
        Literal::InputTemplate(_) => IrType::Unknown,
        Literal::Null => IrType::Null,
    }
}

fn binary_type(op: BinaryOp, left: &IrType, right: &IrType) -> IrType {
    match op {
        BinaryOp::Equal
        | BinaryOp::NotEqual
        | BinaryOp::Less
        | BinaryOp::LessEqual
        | BinaryOp::Greater
        | BinaryOp::GreaterEqual
        | BinaryOp::And
        | BinaryOp::Or => IrType::Bool,
        BinaryOp::Add
        | BinaryOp::Subtract
        | BinaryOp::Multiply
        | BinaryOp::Divide
        | BinaryOp::Remainder => {
            if left == &IrType::Float || right == &IrType::Float {
                IrType::Float
            } else if left == &IrType::Int && right == &IrType::Int {
                IrType::Int
            } else if left == &IrType::Str && right == &IrType::Str && op == BinaryOp::Add {
                IrType::Str
            } else {
                IrType::Unknown
            }
        }
    }
}

fn call_kind_and_type(
    callee: &Expr,
    args: &[IrExpr],
    signatures: &HashMap<String, FunctionSig>,
) -> (IrCallKind, IrType) {
    if let ExprKind::Variable(name) = &callee.kind {
        if let Some(signature) = signatures.get(name) {
            return (IrCallKind::Direct(signature.id), signature.returns.clone());
        }
        if let Some(signature) = metadata::builtin_signature(name) {
            return (
                IrCallKind::Intrinsic(name.clone()),
                signature_return_type(&signature, args),
            );
        }
    }
    if let Some(name) = dotted_name(callee) {
        if let Some((module, function)) = name.split_once('.') {
            if let Some(signature) = metadata::dotted_signature(module, function) {
                // The checker exposes Time as a dynamic object, but native needs a
                // dedicated type so an unrelated `{ kind, millis }` object cannot
                // accidentally enter the Time ABI. Stage 7 reserves now() for an
                // epoch-millisecond int; instant() constructs the native Time.
                if let Some(ty) = time_builtin_ir_type(module, function, args) {
                    return (IrCallKind::Intrinsic(name), ty);
                }
                // Stage 8a: give native HTTP builtins concrete synthetic types so
                // the server/response values flow through the backend as dedicated
                // C structs rather than the unknown-typed dynamic objects the
                // interpreter uses. Only affects native lowering.
                if let Some(ty) = http_builtin_ir_type(module, function) {
                    return (IrCallKind::Intrinsic(name), ty);
                }
                return (
                    IrCallKind::Intrinsic(name),
                    signature_return_type(&signature, args),
                );
            }
        }
        return (IrCallKind::Intrinsic(name), IrType::Unknown);
    }
    (IrCallKind::Indirect, IrType::Unknown)
}

/// Stage 8a: the synthetic IR type of the native HTTP server value, produced by
/// `http.server()`/`http.service()` and consumed by `app.get/listen`.
const HTTP_SERVER_TYPE: &str = "__ku_http_server";
/// Stage 8a: the synthetic IR type of an HTTP response produced by the response
/// helpers (`http.text`/`html`/`json`/`empty`/`redirect`).
const HTTP_RESPONSE_TYPE: &str = "__ku_http_response";
/// Stage 8a: the synthetic IR type of the request struct passed to `fn(req)`
/// route handlers (fields `method`/`path`/`body`).
const HTTP_REQUEST_TYPE: &str = "__ku_http_request";
pub(crate) const HTTP_STATUS_OBJECT_TYPE: &str = "__ku_http_status";
pub(crate) const HTTP_CODE_OBJECT_TYPE: &str = "__ku_http_code";

/// These are ordinary owned KuObject values. The nominal marker only preserves
/// the known integer fields while lowering aliases; the backend ABI is unchanged.
pub(crate) fn http_constant_object_table(name: &str) -> Option<&'static str> {
    match name {
        HTTP_STATUS_OBJECT_TYPE => Some("status"),
        HTTP_CODE_OBJECT_TYPE => Some("code"),
        _ => None,
    }
}
/// Dedicated by-value native Time ABI. Kept separate from `__ku_object` so
/// ordinary dynamic objects with fields named `kind`/`millis` are never
/// misclassified as values returned by `time.instant()`.
const TIME_TYPE: &str = "__ku_time";
const DURATION_TYPE: &str = "__ku_duration";

fn time_builtin_ir_type(module: &str, function: &str, args: &[IrExpr]) -> Option<IrType> {
    if module != "time" {
        return None;
    }
    match function {
        "date" if args.is_empty() => Some(IrType::Named("__ku_calendar_date".into())),
        "date" => Some(IrType::Result(Box::new(IrType::Named(
            "__ku_calendar_date".into(),
        )))),
        "datetime" | "parse" => Some(IrType::Result(Box::new(IrType::Named(TIME_TYPE.into())))),
        "format" if args.len() == 1 => Some(IrType::Str),
        "format" => Some(IrType::Result(Box::new(IrType::Str))),
        "parts" if args.len() == 1 => Some(IrType::Named("__ku_calendar_parts".into())),
        "parts" => Some(IrType::Result(Box::new(IrType::Named(
            "__ku_calendar_parts".into(),
        )))),
        "weekday" if args.len() == 1 => Some(IrType::Int),
        "weekday" => Some(IrType::Result(Box::new(IrType::Int))),
        "instant" if args.is_empty() => Some(IrType::Named(TIME_TYPE.to_string())),
        "from_unix" | "from_millis" if args.len() == 1 => {
            Some(IrType::Named(TIME_TYPE.to_string()))
        }
        "duration" if args.len() == 1 || args.len() == 2 => Some(IrType::Result(Box::new(
            IrType::Named(DURATION_TYPE.to_string()),
        ))),
        "add" | "sub" if args.len() == 2 => Some(IrType::Named(TIME_TYPE.to_string())),
        "diff" if args.len() == 2 => Some(IrType::Named(DURATION_TYPE.to_string())),
        "compare" if args.len() == 2 => Some(IrType::Int),
        "is_leap" if args.len() == 1 => Some(IrType::Bool),
        "days_in_month" if args.len() == 2 => Some(IrType::Result(Box::new(IrType::Int))),
        "sleep" if args.len() == 1 => Some(IrType::Result(Box::new(IrType::Null))),
        "now" | "elapsed" | "unix" | "millis" | "steady_millis" => Some(IrType::Int),
        _ => None,
    }
}

/// The synthetic native IR type for a native-lowered HTTP builtin, or `None` for
/// builtins that keep their metadata-derived type.
fn http_builtin_ir_type(module: &str, function: &str) -> Option<IrType> {
    match (module, function) {
        ("http", "server" | "service") => Some(IrType::Named(HTTP_SERVER_TYPE.to_string())),
        ("http", "get" | "post" | "request") => Some(IrType::Result(Box::new(IrType::Named(
            HTTP_RESPONSE_TYPE.into(),
        )))),
        ("http", "client") => Some(IrType::Named("__ku_http_client_config".into())),
        ("http", "text" | "html" | "json" | "empty" | "redirect") => {
            Some(IrType::Named(HTTP_RESPONSE_TYPE.to_string()))
        }
        _ => None,
    }
}

fn signature_return_type(signature: &Signature, args: &[IrExpr]) -> IrType {
    pattern_to_ir_type(&signature.returns, args).unwrap_or(IrType::Unknown)
}

fn pattern_to_ir_type(pattern: &TypePattern, args: &[IrExpr]) -> Option<IrType> {
    match pattern {
        TypePattern::Int => Some(IrType::Int),
        TypePattern::Float => Some(IrType::Float),
        TypePattern::Bool => Some(IrType::Bool),
        TypePattern::String => Some(IrType::Str),
        TypePattern::Null => Some(IrType::Null),
        TypePattern::KuValue => Some(IrType::Named("__ku_value".to_string())),
        TypePattern::Native(name) => Some(IrType::Named(name.to_string())),
        TypePattern::Unknown
        | TypePattern::Any
        | TypePattern::ObjectAny
        | TypePattern::ObjectFields(_)
        | TypePattern::StringOrStringArray => Some(IrType::Unknown),
        TypePattern::ArrayAny => Some(IrType::Array(Box::new(IrType::Unknown))),
        TypePattern::ArrayOf(inner) => {
            Some(IrType::Array(Box::new(pattern_to_ir_type(inner, args)?)))
        }
        TypePattern::ArrayElementOfArg(index) => match args.get(*index).map(|arg| &arg.ty) {
            Some(IrType::Array(inner)) => Some(*inner.clone()),
            _ => Some(IrType::Unknown),
        },
        TypePattern::ResultOf(inner) => {
            Some(IrType::Result(Box::new(pattern_to_ir_type(inner, args)?)))
        }
        TypePattern::NullableOf(inner) => {
            Some(nullable::nullable_type(pattern_to_ir_type(inner, args)?))
        }
        TypePattern::SameAsArg(index) => args.get(*index).map(|arg| arg.ty.clone()),
    }
}

/// A receiver expression with no side effects, safe to lower more than once
/// while probing for builtin method dispatch.
fn is_pure_path(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Variable(_) | ExprKind::Literal(_) => true,
        ExprKind::Field { target, .. } => is_pure_path(target),
        ExprKind::Index { target, index } => is_pure_path(target) && is_pure_path(index),
        _ => false,
    }
}

fn dotted_name(expr: &Expr) -> Option<String> {
    let ExprKind::Field { target, name } = &expr.kind else {
        return None;
    };
    let ExprKind::Variable(module) = &target.kind else {
        return None;
    };
    Some(format!("{module}.{name}"))
}

/// Copy scalar payloads need no ownership helper when moved into a shared cell.
/// `push_cell_new` separately admits owned ABI types, whose generated cell
/// helpers move/drop the payload.
fn is_copy_ir_type(ty: &IrType) -> bool {
    if union::copy_sum(ty) {
        return true;
    }
    if let IrType::Nullable(inner) = ty {
        return is_copy_ir_type(inner);
    }
    matches!(
        ty,
        IrType::Int | IrType::Float | IrType::Bool | IrType::Null
    ) || matches!(ty, IrType::Named(name) if name == TIME_TYPE || name == DURATION_TYPE)
}

/// A visible name either resolves to a binding site owned and boxable by this
/// function body (`Some`) or to a lexical binding this scan cannot box (`None`).
/// Body declarations and this function's parameters are `Some`; enclosing
/// captures and catch/match bindings are `None`. A captured loop iterator
/// uses its binding site to allocate a fresh cell in the loop body.
/// Non-boxable bindings still matter because they shadow an outer homonym.
type VisibleBoxBindings = HashMap<String, Option<BoxedBindingSite>>;

/// Stage 6b: find the exact body-owned bindings captured by closures at their
/// creation points. The scan follows statement order and block scope. It must
/// not recursively merge a closure body's own boxed locals into its parent: the
/// child FunctionLowerer scans that body separately, while the interpreter's
/// free-variable analysis already propagates any genuine transitive capture.
fn collect_boxed_candidates<P: BodyParameter>(
    body: &[Stmt],
    lexical_bindings: &HashSet<String>,
    parameters: &[P],
) -> KuResult<HashSet<BoxedBindingSite>> {
    let mut visible = lexical_bindings
        .iter()
        .cloned()
        .map(|name| (name, None))
        .collect::<VisibleBoxBindings>();
    // Parameters shadow every enclosing homonym, but unlike an enclosing
    // capture they belong to this function and have a stable binding site. A
    // deeper closure that names one must therefore cause an entry CellNew.
    for parameter in parameters {
        let name = parameter.binding_name();
        visible.insert(
            name.to_string(),
            Some(BoxedBindingSite::new(name, parameter.binding_span())),
        );
    }
    let mut out = HashSet::new();
    collect_boxed_candidates_block(body, &mut visible, &mut out)?;
    Ok(out)
}

fn collect_boxed_candidates_block(
    body: &[Stmt],
    visible: &mut VisibleBoxBindings,
    out: &mut HashSet<BoxedBindingSite>,
) -> KuResult<()> {
    for stmt in body {
        collect_boxed_candidates_stmt(stmt, visible, out)?;
        // Follow source-level static fallthrough: these statements terminate
        // the current block, so later declarations/closures are unreachable
        // and must not add entry-time cell allocations to a hot function.
        // Break/continue are still rejected by native lowering today, but
        // treating them as terminators here keeps this pre-scan correct when
        // that lowering is added.
        if matches!(
            stmt,
            Stmt::Return { .. }
                | Stmt::Fail { .. }
                | Stmt::Panic { .. }
                | Stmt::Break { .. }
                | Stmt::Continue { .. }
        ) {
            break;
        }
    }
    Ok(())
}

fn record_visible_captures(
    captures: HashSet<String>,
    visible: &VisibleBoxBindings,
    out: &mut HashSet<BoxedBindingSite>,
) {
    for name in captures {
        if let Some(Some(binding)) = visible.get(&name) {
            out.insert(binding.clone());
        }
    }
}

fn define_assignment_binding(name: &str, span: Span, visible: &mut VisibleBoxBindings) {
    visible
        .entry(name.to_string())
        .or_insert_with(|| Some(BoxedBindingSite::new(name, span)));
}

fn collect_boxed_candidates_stmt(
    stmt: &Stmt,
    visible: &mut VisibleBoxBindings,
    out: &mut HashSet<BoxedBindingSite>,
) -> KuResult<()> {
    match stmt {
        Stmt::VarDecl {
            name, value, span, ..
        } => {
            collect_boxed_candidates_expr(value, visible, out)?;
            // A declaration always creates a new binding in the current block,
            // shadowing any parameter/capture/outer-block homonym.
            visible.insert(name.clone(), Some(BoxedBindingSite::new(name, *span)));
        }
        Stmt::Assign { name, value, span } => {
            collect_boxed_candidates_expr(value, visible, out)?;
            // Plain assignment defines a local only when no lexical binding is
            // visible. This mirrors Env::contains/assign-or-define.
            define_assignment_binding(name, *span, visible);
        }
        Stmt::AssignTarget { target, value, .. } | Stmt::CompoundAssign { target, value, .. } => {
            // Assignment evaluates its RHS before resolving the destination.
            collect_boxed_candidates_expr(value, visible, out)?;
            collect_boxed_candidates_assign_target(target, visible, out)?;
        }
        Stmt::DestructureAssign {
            names,
            values,
            span,
        } => {
            for value in values {
                collect_boxed_candidates_expr(value, visible, out)?;
            }
            for name in names.iter().flatten() {
                define_assignment_binding(name, *span, visible);
            }
        }
        Stmt::ObjectDestructureAssign {
            bindings,
            rest,
            value,
            ..
        } => {
            collect_boxed_candidates_expr(value, visible, out)?;
            for binding in bindings {
                if let Some(default) = &binding.default {
                    collect_boxed_candidates_expr(default, visible, out)?;
                }
                if let Some(local) = &binding.local {
                    define_assignment_binding(local, binding.span, visible);
                }
            }
            if let Some((rest, local)) = rest
                .as_ref()
                .and_then(|rest| rest.local.as_ref().map(|name| (rest, name)))
            {
                define_assignment_binding(local, rest.span, visible);
            }
        }
        Stmt::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            collect_boxed_candidates_expr(condition, visible, out)?;
            collect_boxed_candidates_block(then_branch, &mut visible.clone(), out)?;
            collect_boxed_candidates_block(else_branch, &mut visible.clone(), out)?;
        }
        Stmt::While {
            condition, body, ..
        } => {
            collect_boxed_candidates_expr(condition, visible, out)?;
            collect_boxed_candidates_block(body, &mut visible.clone(), out)?;
        }
        Stmt::For {
            name,
            iterable,
            body,
            span,
        } => {
            collect_boxed_candidates_expr(iterable, visible, out)?;
            let mut scoped = visible.clone();
            // The iterator has a stable site, but its cell is created anew in
            // the body on each iteration.
            scoped.insert(name.clone(), Some(BoxedBindingSite::new(name, *span)));
            collect_boxed_candidates_block(body, &mut scoped, out)?;
        }
        Stmt::Function(function) => {
            record_visible_captures(
                crate::runtime::interpreter::function_capture_names(function)?,
                visible,
                out,
            );
            // The name becomes visible to later siblings once its closure has
            // been made. Capturing that sibling value may box the binding, but
            // self-recursion in the function itself still uses self_recurse.
            let binding =
                (!function.is_async).then(|| BoxedBindingSite::new(&function.name, function.span));
            visible.insert(function.name.clone(), binding);
        }
        Stmt::Try {
            body,
            catch_name,
            catch_body,
            finally_body,
            ..
        } => {
            collect_boxed_candidates_block(body, &mut visible.clone(), out)?;
            let mut catch_visible = visible.clone();
            if let Some(name) = catch_name {
                catch_visible.insert(name.clone(), None);
            }
            collect_boxed_candidates_block(catch_body, &mut catch_visible, out)?;
            collect_boxed_candidates_block(finally_body, &mut visible.clone(), out)?;
        }
        Stmt::Fail { value, .. } | Stmt::Panic { value, .. } | Stmt::Print { value, .. } => {
            collect_boxed_candidates_expr(value, visible, out)?
        }
        Stmt::Return { value, .. } => {
            if let Some(value) = value {
                collect_boxed_candidates_expr(value, visible, out)?;
            }
        }
        Stmt::Break { .. } | Stmt::Continue { .. } => {}
        Stmt::Expr { expr, .. } => collect_boxed_candidates_expr(expr, visible, out)?,
    }
    Ok(())
}

fn collect_boxed_candidates_assign_target(
    target: &AssignTarget,
    visible: &VisibleBoxBindings,
    out: &mut HashSet<BoxedBindingSite>,
) -> KuResult<()> {
    match target {
        AssignTarget::Variable(_) => {}
        AssignTarget::Index { target, index } => {
            collect_boxed_candidates_expr(target, visible, out)?;
            collect_boxed_candidates_expr(index, visible, out)?;
        }
        AssignTarget::Field { target, .. } => collect_boxed_candidates_expr(target, visible, out)?,
    }
    Ok(())
}

fn collect_boxed_candidates_expr(
    expr: &Expr,
    visible: &VisibleBoxBindings,
    out: &mut HashSet<BoxedBindingSite>,
) -> KuResult<()> {
    match &expr.kind {
        ExprKind::Function { params, body, .. } => {
            record_visible_captures(
                crate::runtime::interpreter::closure_capture_names(params, body)?,
                visible,
                out,
            );
        }
        ExprKind::Unary { expr, .. } | ExprKind::TryUnwrap { expr } | ExprKind::Await(expr) => {
            collect_boxed_candidates_expr(expr, visible, out)?
        }
        ExprKind::Binary { left, right, .. } => {
            collect_boxed_candidates_expr(left, visible, out)?;
            collect_boxed_candidates_expr(right, visible, out)?;
        }
        ExprKind::Call { callee, args } => {
            collect_boxed_candidates_expr(callee, visible, out)?;
            for arg in args {
                collect_boxed_candidates_expr(arg, visible, out)?;
            }
        }
        ExprKind::Array(values) => {
            for value in values {
                collect_boxed_candidates_expr(value, visible, out)?;
            }
        }
        ExprKind::Index { target, index } => {
            collect_boxed_candidates_expr(target, visible, out)?;
            collect_boxed_candidates_expr(index, visible, out)?;
        }
        ExprKind::Field { target, .. } | ExprKind::OptionalField { target, .. } => {
            collect_boxed_candidates_expr(target, visible, out)?
        }
        ExprKind::StructLiteral { fields, .. } | ExprKind::ObjectLiteral { fields } => {
            for (_, value) in fields {
                collect_boxed_candidates_expr(value, visible, out)?;
            }
        }
        ExprKind::Match { value, arms } => {
            collect_boxed_candidates_expr(value, visible, out)?;
            for arm in arms {
                let mut arm_visible = visible.clone();
                bind_non_boxable_pattern_names(&arm.pattern, &mut arm_visible);
                if let Some(guard) = &arm.guard {
                    collect_boxed_candidates_expr(guard, &arm_visible, out)?;
                }
                collect_boxed_candidates_expr(&arm.value, &arm_visible, out)?;
            }
        }
        ExprKind::Literal(Literal::TemplateString(raw)) => {
            // This pre-scan only discovers cells owned by the current body.
            // Without a boxable parent binding no interpolation can add one;
            // child closures scan their own locals when lowered. Leave parsing
            // to budget-admitted template staging instead of pre-empting its
            // earlier resource refusal with a later interpolation error.
            if visible.values().any(Option::is_some) {
                crate::runtime::interpreter::visit_template_capture_expressions(
                    raw,
                    expr.span,
                    |interpolation| collect_boxed_candidates_expr(interpolation, visible, out),
                )?;
            }
        }
        ExprKind::Literal(_) | ExprKind::Variable(_) => {}
    }
    Ok(())
}

fn bind_non_boxable_pattern_names(pattern: &MatchPattern, visible: &mut VisibleBoxBindings) {
    match pattern {
        MatchPattern::Binding(name) => {
            visible.insert(name.clone(), None);
        }
        MatchPattern::EnumVariant { fields, .. } => {
            for field in fields {
                bind_non_boxable_pattern_names(field, visible);
            }
        }
        MatchPattern::Wildcard | MatchPattern::Literal(_) => {}
    }
}

fn unary_text(op: UnaryOp) -> &'static str {
    match op {
        UnaryOp::Negate => "-",
        UnaryOp::Not => "!",
    }
}

fn binary_text(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Subtract => "-",
        BinaryOp::Multiply => "*",
        BinaryOp::Divide => "/",
        BinaryOp::Remainder => "%",
        BinaryOp::Equal => "==",
        BinaryOp::NotEqual => "!=",
        BinaryOp::Less => "<",
        BinaryOp::LessEqual => "<=",
        BinaryOp::Greater => ">",
        BinaryOp::GreaterEqual => ">=",
        BinaryOp::And => "&&",
        BinaryOp::Or => "||",
    }
}
