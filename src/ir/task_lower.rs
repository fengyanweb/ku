//! Bounded source lowering for the first native Task subset.
//!
//! This is separate from synchronous IR: no async flag is erased, and every
//! unsupported construct is rejected before an artifact can be written.

use std::collections::HashMap;

use crate::{
    ast::{
        BinaryOp, Expr, ExprKind, FnDecl, ImportKind, Item, Literal, ParamMode, Program, Stmt,
        TypeName, UnaryOp,
    },
    error::{KuError, KuResult},
    span::Span,
};

use super::{
    task::{
        self, SlotId, StateId, TaskBinaryOp, TaskCollectionOperation, TaskConstant, TaskFunction,
        TaskFunctionId, TaskLimits, TaskOp, TaskProgram, TaskScopeExitId, TaskScopeId, TaskSlot,
        TaskSlotType, TaskState, TaskTerminator, TaskUnaryOp,
    },
    IrType,
};
mod array_map;
mod captures;
mod nullable;
mod object_fields;
use captures::{LocalBinding, LocalScope};
mod reassign;
mod records;
pub(crate) mod sums;
mod text;

#[derive(Debug)]
pub struct NativeTaskProgram {
    pub tasks: TaskProgram,
    pub(crate) layouts: super::IrLayoutTable,
    pub entry: TaskFunctionId,
    pub(crate) synchronous: Option<super::IrProgram>,
}

#[derive(Clone)]
struct Signature {
    id: TaskFunctionId,
    parameters: Vec<TaskSlotType>,
    result: IrType,
}

#[derive(Clone)]
struct SyncSignature {
    function: super::FunctionId,
    parameters: Vec<IrType>,
    modes: Vec<ParamMode>,
    result: IrType,
}

/// A direct object or lexical closure constructor can use the caller's Task
/// frame. Construction itself cannot call, branch or suspend. Closure bodies
/// are checked independently, in the factory's own parameter scope.
fn task_constructor(declaration: &FnDecl) -> Option<&Expr> {
    if declaration.is_async
        || declaration.name == "main"
        || !declaration.type_params.is_empty()
        || declaration.params.len() > 64
        || declaration
            .params
            .iter()
            .any(|p| p.mode != ParamMode::Owned || p.ty.is_none())
    {
        return None;
    }
    let [prefix @ .., Stmt::Return {
        value: Some(value), ..
    }] = declaration.body.as_slice()
    else {
        return None;
    };
    if matches!(value.kind, ExprKind::Function { .. })
        && prefix.len() <= 16
        && prefix
            .iter()
            .all(|stmt| matches!(stmt, Stmt::VarDecl { .. } | Stmt::Assign { .. }))
        && matches!(
            declaration.return_type,
            None | Some(TypeName::Function {
                is_async: false,
                ..
            })
        )
    {
        return Some(value);
    }
    if !prefix.is_empty()
        || declaration.params.iter().any(|parameter| {
            !parameter.ty.as_ref().is_some_and(|ty| {
                matches!(ty, TypeName::Custom(_))
                    || primitive(ty).is_some_and(|ty| {
                        matches!(ty, IrType::Int | IrType::Bool | IrType::Null | IrType::Str)
                            || task::nullable_leaf(&ty)
                    })
            })
        })
    {
        return None;
    }
    match (&value.kind, &declaration.return_type) {
        (ExprKind::ObjectLiteral { .. }, None) => {}
        (ExprKind::StructLiteral { name, .. }, None) => {
            if name.starts_with("__ku_") {
                return None;
            }
        }
        (ExprKind::StructLiteral { name, .. }, Some(TypeName::Custom(result)))
            if name == result => {}
        _ => return None,
    }
    // This inspection is proportional to the admitted literal and cannot
    // recursively construct another expression stack before Task lowering.
    let mut pending = vec![value];
    let mut visited = 0usize;
    while let Some(value) = pending.pop() {
        visited += 1;
        if visited + pending.len() > 256 {
            return None;
        }
        match &value.kind {
            ExprKind::ObjectLiteral { fields } | ExprKind::StructLiteral { fields, .. }
                if fields.len() <= 64 =>
            {
                pending.extend(fields.iter().map(|(_, value)| value));
            }
            ExprKind::Field { target, .. } | ExprKind::OptionalField { target, .. } => {
                pending.push(target);
            }
            ExprKind::Literal(
                Literal::Int(_) | Literal::Bool(_) | Literal::Null | Literal::String(_),
            ) => {}
            ExprKind::Variable(name) if declaration.params.iter().any(|p| p.name == *name) => {}
            _ => return None,
        }
    }
    Some(value)
}

fn unsupported(message: &str, span: Span) -> KuError {
    KuError::runtime(
        format!("native async subset does not support {message}"),
        span,
    )
}

fn primitive(ty: &TypeName) -> Option<IrType> {
    match ty {
        TypeName::Union(parts) if parts.len() == 2 => {
            let payload = parts.iter().find(|part| !matches!(part, TypeName::Null))?;
            if !parts.iter().any(|part| matches!(part, TypeName::Null)) {
                return None;
            }
            Some(super::nullable::nullable_type(primitive(payload)?))
        }
        TypeName::Int => Some(IrType::Int),
        TypeName::Bool => Some(IrType::Bool),
        TypeName::Null => Some(IrType::Null),
        TypeName::String => Some(IrType::Str),
        TypeName::Custom(name) if name == "HttpRequest" => {
            Some(IrType::Named("__ku_http_request".into()))
        }
        TypeName::Custom(name) if name == "HttpResponse" => {
            Some(IrType::Named("__ku_http_response".into()))
        }
        // This spelling is synthesized only after checked capture-cell
        // binding. It is not a public type or a general async reference.
        TypeName::Custom(name) if name == "__KuPgCapture" => {
            Some(IrType::Named("__ku_pg_capture".into()))
        }
        _ => None,
    }
}

fn result_payload(ty: &TypeName) -> Option<IrType> {
    if ty == &TypeName::Float {
        return Some(IrType::Float);
    }
    if let Some(primitive) = primitive(ty) {
        return Some(primitive);
    }
    let mut depth = 0;
    let mut leaf = ty;
    while let TypeName::Array(item) = leaf {
        depth += 1;
        if depth > task::MAX_ARRAY_LAYERS {
            return None;
        }
        leaf = item;
    }
    let mut ty = if *leaf == TypeName::Float {
        IrType::Float
    } else {
        primitive(leaf).filter(|ty| matches!(ty, IrType::Int | IrType::Bool | IrType::Str))?
    };
    for _ in 0..depth {
        ty = IrType::Array(Box::new(ty));
    }
    Some(ty)
}

fn value_type(ty: &TypeName, span: Span, layouts: &super::IrLayoutTable) -> KuResult<IrType> {
    if let Some(ty) = records::payload(ty, layouts) {
        return Ok(ty);
    }
    if let TypeName::Result(inner) = ty {
        if let Some(inner) = records::payload(inner, layouts) {
            return Ok(IrType::Result(Box::new(inner)));
        }
    }
    Err(unsupported(
        &format!("parameter or local type {ty:?}"),
        span,
    ))
}

fn value_slot(ty: IrType) -> TaskSlotType {
    TaskSlotType::Value {
        ty,
        borrowed: false,
    }
}

fn owned_value(ty: &TaskSlotType) -> bool {
    matches!(ty, TaskSlotType::Callable { .. })
        || matches!(ty, TaskSlotType::Value { ty, borrowed: false }
        if matches!(ty, IrType::Str | IrType::Result(_)) || matches!(ty, IrType::Nullable(inner) if inner.as_ref() == &IrType::Str) || task::stored_array(ty) || task::pg_params_array(ty) || task::error_type(ty) || task::local_bytes_type(ty) || task::local_net_type(ty) || task::http_type(ty) || task::local_pg_type(ty) || task::local_json_type(ty) || task::record_type(ty) || task::nullable_record(ty) || task::enum_name(ty).is_some())
}

fn binding_type(
    ty: &TypeName,
    span: Span,
    layouts: &super::IrLayoutTable,
) -> KuResult<TaskSlotType> {
    if ty == &TypeName::Float {
        return Ok(value_slot(IrType::Float));
    }
    if let TypeName::Array(element) = ty {
        if let Ok(inner) = value_type(element, span, layouts) {
            if task::local_map_element(&inner) {
                return Ok(value_slot(IrType::Array(Box::new(inner))));
            }
        }
    }
    local_type(ty, span, layouts)
}

fn local_type(ty: &TypeName, span: Span, layouts: &super::IrLayoutTable) -> KuResult<TaskSlotType> {
    if let TypeName::Function {
        params,
        param_modes,
        return_type,
        is_async: true,
    } = ty
    {
        if params.len() != param_modes.len()
            || params.len() > 64
            || param_modes.iter().any(|mode| *mode != ParamMode::Owned)
        {
            return Err(unsupported(
                "borrowed or oversized async callable signatures",
                span,
            ));
        }
        let result = value_type(return_type, span, layouts)?;
        if !matches!(result, IrType::Result(_)) {
            return Err(unsupported(
                "async callable signatures without a Result return",
                span,
            ));
        }
        return Ok(TaskSlotType::Callable {
            parameters: params
                .iter()
                .map(|ty| value_type(ty, span, layouts))
                .collect::<KuResult<_>>()?,
            result,
        });
    }
    Ok(value_slot(value_type(ty, span, layouts)?))
}

fn copy_value(ty: &TaskSlotType) -> bool {
    if let TaskSlotType::Value {
        ty: IrType::Nullable(inner),
        borrowed: false,
    } = ty
    {
        return copy_value(&value_slot(*inner.clone()));
    }
    if matches!(ty, TaskSlotType::Value { ty, .. } if task::local_time_type(ty)) {
        return true;
    }
    matches!(
        ty,
        TaskSlotType::Value {
            ty: IrType::Float | IrType::Int | IrType::Bool | IrType::Null,
            ..
        }
    )
}

/// Only an explicitly async entry selects this experimental source path. Other
/// forms still pass through the existing exhaustive compiled-async rejection.
pub fn has_async_entry(program: &Program) -> bool {
    program.items.iter().any(|item| {
        matches!(item, Item::Function(function) if function.name == "main" && function.is_async)
    })
}

struct Budget {
    operations: usize,
    names_and_literals: usize,
    expressions: usize,
}

impl Budget {
    fn analysis(&mut self, units: usize, span: Span) -> KuResult<()> {
        self.expressions = self
            .expressions
            .checked_add(units)
            .filter(|&total| total <= TaskLimits::default().max_analysis_work)
            .ok_or_else(|| unsupported("work beyond the Task analysis budget", span))?;
        Ok(())
    }

    fn text(&mut self, bytes: usize, span: Span) -> KuResult<()> {
        self.names_and_literals = self
            .names_and_literals
            .checked_add(bytes)
            .filter(|&total| total <= TaskLimits::default().max_literal_bytes)
            .ok_or_else(|| unsupported("source text beyond the Task literal budget", span))?;
        Ok(())
    }

    fn expression(&mut self, depth: usize, span: Span) -> KuResult<()> {
        if depth > 64 || self.expressions >= TaskLimits::default().max_analysis_work {
            return Err(unsupported(
                "expressions beyond the Task analysis budget",
                span,
            ));
        }
        self.expressions += 1;
        Ok(())
    }
}

/// The caller runs the ordinary checker first. The Task verifier is also run
/// here: malformed types, use-after-move or edge facts cannot bypass it through
/// this internal API. No source runtime/runner is included in the result.
pub fn lower_program(program: &Program) -> KuResult<NativeTaskProgram> {
    lower_program_impl(program, true)
}

pub(crate) fn requires_sync_helpers(program: &Program) -> bool {
    program.items.iter().any(|item| {
        matches!(item, Item::Function(function)
        if !function.is_async && task_constructor(function).is_none())
    })
}

pub(crate) fn lower_program_with_synchronous(
    program: &Program,
    synchronous: super::IrProgram,
) -> KuResult<NativeTaskProgram> {
    let mut native = lower_program_with_sync(program, true, Some(&synchronous))?;
    if native
        .tasks
        .functions
        .iter()
        .flat_map(|function| &function.states)
        .flat_map(|state| &state.operations)
        .any(|operation| matches!(operation, TaskOp::SyncCall { .. }))
    {
        native.synchronous = Some(synchronous);
    }
    Ok(native)
}

/// Async bodies used by the native HTTP service's synchronous setup/main.
/// The normal checker runs on the complete source before this bounded split.
pub fn lower_service_handlers(program: &Program) -> KuResult<TaskProgram> {
    lower_bound_service_handlers(program, &[])
}

pub fn lower_bound_service_handlers(
    program: &Program,
    bindings: &[super::MixedAsyncHandler],
) -> KuResult<TaskProgram> {
    lower_bound_service_handlers_with_layouts(program, bindings).map(|native| native.tasks)
}

pub(crate) fn lower_bound_service_handlers_with_layouts(
    program: &Program,
    bindings: &[super::MixedAsyncHandler],
) -> KuResult<NativeTaskProgram> {
    lower_bound_service_handlers_impl(program, bindings, None)
}

pub(crate) fn lower_bound_service_handlers_with_sync(
    program: &Program,
    bindings: &[super::MixedAsyncHandler],
    synchronous: &super::IrProgram,
) -> KuResult<NativeTaskProgram> {
    lower_bound_service_handlers_impl(program, bindings, Some(synchronous))
}

fn lower_bound_service_handlers_impl(
    program: &Program,
    bindings: &[super::MixedAsyncHandler],
    synchronous: Option<&super::IrProgram>,
) -> KuResult<NativeTaskProgram> {
    let supported = |name: &str| {
        matches!(
            name,
            "time" | "fs" | "net" | "bytes" | "http" | "json" | "array" | "string" | "math"
        )
    };
    let mut filtered = Program {
        items: program
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Function(function) if function.is_async && bindings.is_empty() => {
                    Some(item.clone())
                }
                Item::Function(function) if task_constructor(function).is_some() => {
                    Some(item.clone())
                }
                Item::Struct(_) => Some(item.clone()),
                Item::Module(module) if module.name.strip_prefix("std:").is_some_and(supported) => {
                    Some(item.clone())
                }
                Item::Import(import) if import.path == "std" => {
                    let ImportKind::Named(names) = &import.kind else {
                        return None;
                    };
                    let names = names
                        .iter()
                        .filter(|name| supported(&name.source))
                        .cloned()
                        .collect::<Vec<_>>();
                    if names.is_empty() {
                        None
                    } else {
                        let mut filtered = import.clone();
                        filtered.kind = ImportKind::Named(names);
                        Some(Item::Import(filtered))
                    }
                }
                Item::Import(import) if import.path.strip_prefix("std.").is_some_and(supported) => {
                    Some(item.clone())
                }
                _ => None,
            })
            .collect(),
    };
    for binding in bindings {
        let mut declaration = binding.declaration.clone();
        for (source, _, ty) in &binding.captures {
            if !matches!(ty, IrType::Cell(inner) if matches!(inner.as_ref(), IrType::Named(name) if name == "__ku_pg_client"))
            {
                return Err(unsupported(
                    "native async HTTP captures other than a read-only PostgreSQL client",
                    declaration.span,
                ));
            }
            declaration.params.push(crate::ast::Param {
                name: source.clone(),
                mode: ParamMode::Owned,
                ty: Some(TypeName::Custom("__KuPgCapture".into())),
                span: declaration.span,
            });
        }
        filtered.items.push(Item::Function(declaration));
    }
    lower_program_with_sync(&filtered, false, synchronous)
}

fn lower_program_impl(program: &Program, require_entry: bool) -> KuResult<NativeTaskProgram> {
    lower_program_with_sync(program, require_entry, None)
}

fn lower_program_with_sync(
    program: &Program,
    require_entry: bool,
    synchronous: Option<&super::IrProgram>,
) -> KuResult<NativeTaskProgram> {
    // The checked entry still contains generic templates. Use the same
    // bounded instance plan and symbols as the ordinary half of a mixed
    // program. The HTTP path already receives specialized handler bindings.
    let concrete = if require_entry
        && program
            .items
            .iter()
            .any(|item| matches!(item, Item::Function(f) if !f.type_params.is_empty()))
    {
        super::monomorph::specialize(program)?
    } else {
        None
    };
    let program = concrete.as_ref().unwrap_or(program);
    let limits = TaskLimits::default();
    if program
        .items
        .iter()
        .filter(|item| matches!(item, Item::Function(_)))
        .count()
        > limits.max_functions
    {
        return Err(unsupported(
            "more than 64 expanded top-level functions",
            Span::default(),
        ));
    }
    let mut budget = Budget {
        operations: 0,
        names_and_literals: 0,
        expressions: 0,
    };
    let mut layouts = records::layouts(program);
    let mut signatures = HashMap::new();
    let sync_signatures: HashMap<_, _> = synchronous
        .into_iter()
        .flat_map(|program| &program.functions)
        .filter(|function| !function.is_closure_body)
        .map(|function| {
            (
                function.name.clone(),
                SyncSignature {
                    function: function.id,
                    parameters: function.params.iter().map(|p| p.ty.clone()).collect(),
                    modes: function.params.iter().map(|p| p.mode).collect(),
                    result: function.return_type.clone(),
                },
            )
        })
        .collect();
    let mut constructors = HashMap::new();
    let mut declarations = Vec::new();
    let mut entry = None;
    let mut std_time = false;
    let mut std_fs = false;
    let mut std_net = false;
    let mut std_bytes = false;
    let mut std_http = false;
    // json is also a prelude module. Local bindings and user functions
    // still take precedence in field_call_expression.
    let mut std_json = !sync_signatures.contains_key("json");
    for item in &program.items {
        budget.analysis(1, Span::default())?;
        match item {
            // Array intrinsics are also visible without an import. Accept the
            // explicit standard module forms without changing dispatch or scope.
            Item::Module(module)
                if matches!(
                    module.name.as_str(),
                    "std:array" | "std:string" | "std:math" | "std:object"
                ) =>
            {
                continue
            }
            Item::Import(import)
                if matches!(
                    import.path.as_str(),
                    "std.array" | "std.string" | "std.math" | "std.object"
                ) && (matches!(&import.kind, ImportKind::Glob)
                    || matches!(&import.kind, ImportKind::Namespace(name) if Some(name.as_str()) == import.path.strip_prefix("std."))) =>
            {
                continue;
            }
            Item::Module(module) if module.name == "std:json" => {
                std_json = true;
                continue;
            }
            Item::Import(import)
                if import.path == "std.json"
                    && (matches!(&import.kind, ImportKind::Glob)
                        || matches!(&import.kind,ImportKind::Namespace(name) if name=="json")) =>
            {
                std_json = true;
                continue;
            }
            Item::Module(module) if module.name == "std:http" => {
                std_http = true;
                continue;
            }
            Item::Import(import)
                if import.path == "std.http"
                    && (matches!(&import.kind, ImportKind::Glob)
                        || matches!(&import.kind,ImportKind::Namespace(name) if name=="http")) =>
            {
                std_http = true;
                continue;
            }
            Item::Import(import)
                if import.path == "std"
                    && matches!(&import.kind,ImportKind::Named(names)
                if names.iter().all(|name|name.alias.is_none() && matches!(name.source.as_str(),"time"|"fs"|"net"|"bytes"|"http"|"json"|"array"|"string"|"math"|"object"))) =>
            {
                if let ImportKind::Named(names) = &import.kind {
                    for name in names {
                        match name.source.as_str() {
                            "time" => std_time = true,
                            "fs" => std_fs = true,
                            "net" => std_net = true,
                            "bytes" => std_bytes = true,
                            "http" => std_http = true,
                            "json" => std_json = true,
                            _ => {}
                        }
                    }
                }
                continue;
            }
            Item::Module(module) if matches!(module.name.as_str(), "std:net" | "std:bytes") => {
                std_net |= module.name == "std:net";
                std_bytes |= module.name == "std:bytes";
                continue;
            }
            Item::Import(import)
                if matches!(import.path.as_str(), "std.net" | "std.bytes")
                    && (matches!(&import.kind, ImportKind::Glob)
                        || matches!(&import.kind, ImportKind::Namespace(name) if Some(name.as_str()) == import.path.strip_prefix("std."))) =>
            {
                std_net |= import.path == "std.net";
                std_bytes |= import.path == "std.bytes";
                continue;
            }
            Item::Import(import)
                if import.path == "std"
                    && matches!(&import.kind, ImportKind::Named(names) if names.len() == 1 && matches!(names[0].source.as_str(), "net" | "bytes") && names[0].alias.is_none()) =>
            {
                if let ImportKind::Named(names) = &import.kind {
                    std_net |= names[0].source == "net";
                    std_bytes |= names[0].source == "bytes";
                }
                continue;
            }
            Item::Module(module) if module.name == "std:fs" => {
                std_fs = true;
                continue;
            }
            Item::Import(import)
                if (import.path == "std.fs"
                    && (matches!(&import.kind, ImportKind::Glob)
                        || matches!(&import.kind, ImportKind::Namespace(name) if name == "fs")))
                    || (import.path == "std"
                        && matches!(&import.kind, ImportKind::Named(names) if names.len() == 1 && names[0].source == "fs" && names[0].alias.is_none())) =>
            {
                std_fs = true;
                continue;
            }
            Item::Module(module) if module.name == "std:time" => {
                std_time = true;
                continue;
            }
            Item::Import(import)
                if import.path == "std.time"
                    && (matches!(&import.kind, ImportKind::Glob)
                        || matches!(&import.kind, ImportKind::Namespace(name) if name == "time")) =>
            {
                std_time = true;
                continue;
            }
            Item::Import(import)
                if import.path == "std"
                    && matches!(&import.kind, ImportKind::Named(names) if names.len() == 1 && names[0].source == "time" && names[0].alias.is_none()) =>
            {
                std_time = true;
                continue;
            }
            _ => {}
        }

        if matches!(item, Item::Struct(_) | Item::Enum(_)) {
            continue;
        }
        let Item::Function(function) = item else {
            return Err(unsupported(
                "non-function items after import expansion",
                Span::default(),
            ));
        };
        if let Some(body) = task_constructor(function) {
            if signatures.contains_key(function.name.as_str())
                || constructors
                    .insert(function.name.as_str(), (function, body))
                    .is_some()
            {
                return Err(unsupported(
                    "duplicate Task constructor names",
                    function.span,
                ));
            }
            continue;
        }
        if !function.is_async && sync_signatures.contains_key(&function.name) {
            continue;
        }
        if !function.is_async || !function.type_params.is_empty() {
            return Err(unsupported(
                "synchronous or generic functions in a native async program",
                function.span,
            ));
        }
        if function.params.len() > limits.max_slots || function.body.len() > limits.max_operations {
            return Err(unsupported(
                "function parameters or statements beyond the Task budget",
                function.span,
            ));
        }
        budget.text(function.name.len(), function.span)?;
        let Some(TypeName::Result(inner)) = &function.return_type else {
            return Err(unsupported(
                "an async function without an explicit supported Result return type",
                function.span,
            ));
        };
        let payload = records::enum_type(inner, &layouts)
            .or_else(|| records::payload(inner, &layouts))
            .ok_or_else(|| {
                unsupported(&format!("async Result payload {inner:?}"), function.span)
            })?;
        let result = IrType::Result(Box::new(payload));
        let mut parameters = Vec::new();
        for parameter in &function.params {
            if parameter.mode != ParamMode::Owned {
                return Err(unsupported("borrowed async parameters", parameter.span));
            }
            budget.text(parameter.name.len(), parameter.span)?;
            let annotation = parameter
                .ty
                .as_ref()
                .ok_or_else(|| unsupported("untyped async parameters", parameter.span))?;
            let parameter_type = if let Some(ty) = records::enum_type(annotation, &layouts) {
                if task::unit_enum_layout(&layouts, &ty).is_none() {
                    return Err(unsupported(
                        "a payload-bearing enum Task parameter",
                        parameter.span,
                    ));
                }
                value_slot(ty)
            } else {
                local_type(annotation, parameter.span, &layouts)?
            };
            parameters.push(parameter_type);
        }
        let id = TaskFunctionId(declarations.len());
        if function.name == "main" {
            if !parameters.is_empty() || result != IrType::Result(Box::new(IrType::Null)) {
                return Err(unsupported(
                    "an entry other than async fn main(): null!",
                    function.span,
                ));
            }
            entry = Some(id);
        }
        if constructors.contains_key(function.name.as_str())
            || signatures
                .insert(
                    function.name.clone(),
                    Signature {
                        id,
                        parameters,
                        result,
                    },
                )
                .is_some()
        {
            return Err(unsupported(
                "duplicate expanded function names",
                function.span,
            ));
        }
        declarations.push(function);
    }
    let entry = if require_entry {
        entry.ok_or_else(|| {
            unsupported("a program without async fn main(): null!", Span::default())
        })?
    } else {
        entry.unwrap_or(TaskFunctionId(0))
    };
    let mut functions = Vec::new();
    for declaration in declarations {
        functions.push(
            FunctionLowerer::new(
                declaration,
                &signatures,
                &sync_signatures,
                &constructors,
                &mut layouts,
                &mut budget,
                std_time,
                std_fs,
                std_net,
                std_bytes,
                std_http,
                std_json,
            )?
            .lower(declaration)?,
        );
    }
    let tasks = TaskProgram { functions };
    sums::register(&tasks, &mut layouts)?;
    if !require_entry {
        records::retain_used_layouts(&mut layouts, &tasks);
    }
    records::retain_used_enums(&mut layouts, &tasks);
    task::verify_and_plan_with_layouts(&tasks, limits, &layouts)?;
    Ok(NativeTaskProgram {
        tasks,
        entry,
        layouts,
        synchronous: None,
    })
}

struct FunctionLowerer<'a> {
    signatures: &'a HashMap<String, Signature>,
    sync_signatures: &'a HashMap<String, SyncSignature>,
    constructors: &'a HashMap<&'a str, (&'a FnDecl, &'a Expr)>,
    layouts: &'a mut super::IrLayoutTable,
    std_time: bool,
    std_fs: bool,
    std_net: bool,
    std_bytes: bool,
    std_http: bool,
    std_json: bool,
    budget: &'a mut Budget,
    function: TaskFunction,
    locals: Vec<LocalScope<'a>>,
    // Compiler-only provenance. Only JSON constructors, never decoded data,
    // give a statically checkable structural object.
    object_origins: HashMap<SlotId, (StateId, usize)>,
    // Only allocated while mapping rows or local anonymous object literals.
    map_rows: Vec<(SlotId, SlotId, SlotId)>,
    map_layouts: Vec<usize>,
    iterated_results: Vec<SlotId>,
    nullable_facts: HashMap<SlotId, bool>,
    catch_nullable_facts: HashMap<StateId, Option<HashMap<SlotId, bool>>>,
    protected_nullable_facts: Option<HashMap<SlotId, bool>>,
    nullable_views: HashMap<SlotId, SlotId>,
    // ROOT is None. Slots never change their lexical birth scope; Task moves
    // across these owners are deliberately outside this first scoped subset.
    slot_owners: Vec<Option<TaskScopeId>>,
    stable_slots: Vec<bool>,
    sync_reassignment_candidate: bool,
    has_sync_calls: bool,
    scopes: Vec<TaskScopeId>,
    next_scope: usize,
    loops: Vec<LoopContext>,
    handlers: Vec<ErrorHandler>,
    next_scope_exit: usize,
    finalies: Vec<FinallyContext<'a>>,
    protected: bool,
    in_finally_body: bool,
    statement_depth: usize,
    finally_body_handler_depth: usize,
    pending_primaries: Vec<SlotId>,
    protected_finish: Option<StateId>,
    unwinding: bool,
    scope_drop_states: Vec<(StateId, TaskScopeId)>,
    current: Option<StateId>,
    // Suspend/Await/ScopeDrain exits receive synthetic Value cleanup. Normal
    // Exit leaves its current owners for generated all-Task handoff/finish glue.
    // Fill these finite cleanup regions after every slot is known.
    cleanup_exits: Vec<StateId>,
    span: Span,
}

struct LoopContext {
    break_target: StateId,
    continue_target: StateId,
    retained_depth: usize,
    has_continue: bool,
    finally_depth: usize,
}

#[derive(Clone, Copy)]
struct ErrorHandler {
    target: StateId,
    error: SlotId,
    retained_depth: usize,
    used: bool,
    finally_depth: usize,
}

#[derive(Clone, Copy)]
struct FinallyContext<'a> {
    body: &'a [Stmt],
    cleanup: StateId,
    locals_depth: usize,
    scope_depth: usize,
    handlers_depth: usize,
}

#[derive(Clone, Copy)]
enum FinallyExit {
    Return(SlotId),
    Jump(StateId),
}

impl<'a> FunctionLowerer<'a> {
    // These standard-module capabilities belong to the one existing lowering
    // context; keeping the constructor explicit avoids a second import policy.
    #[allow(clippy::too_many_arguments)]
    fn new(
        declaration: &'a FnDecl,
        signatures: &'a HashMap<String, Signature>,
        sync_signatures: &'a HashMap<String, SyncSignature>,
        constructors: &'a HashMap<&'a str, (&'a FnDecl, &'a Expr)>,
        layouts: &'a mut super::IrLayoutTable,
        budget: &'a mut Budget,
        std_time: bool,
        std_fs: bool,
        std_net: bool,
        std_bytes: bool,
        std_http: bool,
        std_json: bool,
    ) -> KuResult<Self> {
        let signature = &signatures[&declaration.name];
        let sync_reassignment_candidate = if sync_signatures.is_empty() {
            false
        } else {
            reassign::sync_candidate(declaration, budget, |name| {
                sync_signatures.contains_key(name)
                    && !signatures.contains_key(name)
                    && !constructors.contains_key(name)
            })?
        };
        let mut lowerer = Self {
            signatures,
            sync_signatures,
            constructors,
            layouts,
            std_time,
            std_fs,
            std_net,
            std_bytes,
            std_http,
            std_json,
            budget,
            function: TaskFunction {
                id: signature.id,
                name: declaration.name.clone(),
                slots: Vec::new(),
                parameters: Vec::new(),
                entry: StateId(0),
                states: Vec::new(),
                result: signature.result.clone(),
            },
            locals: vec![LocalScope::default()],
            object_origins: HashMap::new(),
            map_rows: Vec::new(),
            map_layouts: Vec::new(),
            iterated_results: Vec::new(),
            nullable_facts: HashMap::new(),
            catch_nullable_facts: HashMap::new(),
            protected_nullable_facts: None,
            nullable_views: HashMap::new(),
            slot_owners: Vec::new(),
            stable_slots: Vec::new(),
            sync_reassignment_candidate,
            has_sync_calls: false,
            scopes: Vec::new(),
            next_scope: 0,
            loops: Vec::new(),
            handlers: Vec::new(),
            next_scope_exit: 0,
            finalies: Vec::new(),
            protected: false,
            in_finally_body: false,
            statement_depth: 0,
            finally_body_handler_depth: 0,
            pending_primaries: Vec::new(),
            protected_finish: None,
            unwinding: false,
            scope_drop_states: Vec::new(),
            current: None,
            cleanup_exits: Vec::new(),
            span: declaration.span,
        };
        lowerer.current = Some(lowerer.state(TaskTerminator::Terminate)?);
        for (parameter, ty) in declaration.params.iter().zip(&signature.parameters) {
            if let TaskSlotType::Callable { parameters, .. } = ty {
                lowerer.budget.analysis(parameters.len(), parameter.span)?;
            }
            let slot = lowerer.slot(ty.clone())?;
            lowerer.stable_slots[slot.0] = true;
            if lowerer.locals[0]
                .insert(parameter.name.clone(), slot)
                .is_some()
            {
                return Err(unsupported("duplicate parameter names", parameter.span));
            }
            lowerer.function.parameters.push(slot);
        }
        Ok(lowerer)
    }

    fn slot(&mut self, ty: TaskSlotType) -> KuResult<SlotId> {
        if self.function.slots.len() >= task::MAX_SOURCE_LOGICAL_SLOTS {
            return Err(unsupported(
                "more than 512 logical Task slots before physical frame allocation",
                self.span,
            ));
        }
        let slot = SlotId(self.function.slots.len());
        self.budget.analysis(1, self.span)?;
        self.slot_owners.push(self.scopes.last().copied());
        self.stable_slots.push(false);
        self.function.slots.push(TaskSlot { ty });
        Ok(slot)
    }

    fn state(&mut self, terminator: TaskTerminator) -> KuResult<StateId> {
        if self.function.states.len() >= TaskLimits::default().max_states {
            return Err(unsupported(
                "more than 256 generated Task states",
                self.span,
            ));
        }
        let state = StateId(self.function.states.len());
        self.budget.analysis(1, self.span)?;
        self.function.states.push(TaskState {
            operations: Vec::new(),
            terminator,
        });
        Ok(state)
    }

    fn emit_at(&mut self, state: StateId, operation: TaskOp) -> KuResult<()> {
        if self.budget.operations >= TaskLimits::default().max_operations {
            return Err(unsupported(
                "instructions beyond the Task operation budget",
                self.span,
            ));
        }
        if let Some(facts) = &mut self.protected_nullable_facts {
            // A later branch may refine the same binding again. Its old
            // proof still cannot be used at every cancellation point.
            match &operation {
                TaskOp::Move { dst, src } => {
                    facts.remove(dst);
                    facts.remove(src);
                }
                TaskOp::Copy { dst, .. }
                | TaskOp::Drop { slot: dst }
                | TaskOp::DropIfInit { slot: dst } => {
                    facts.remove(dst);
                }
                TaskOp::Collection {
                    source: Some(source),
                    operation: TaskCollectionOperation::NullableTake,
                    ..
                } => {
                    facts.remove(source);
                }
                TaskOp::WrapOk { src, .. } if owned_value(&self.function.slots[src.0].ty) => {
                    facts.remove(src);
                }
                _ => {}
            }
        }
        match &operation {
            TaskOp::JsonObject { dst, .. } => {
                self.object_origins.insert(
                    *dst,
                    (state, self.function.states[state.0].operations.len()),
                );
            }
            TaskOp::Move { dst, src } if !self.object_origins.is_empty() => {
                // Track moves into fresh slots. Assignments can join values
                // from multiple branches and must not establish a new proof.
                self.object_origins.remove(dst);
                if !self.stable_slots[dst.0] {
                    if let Some(origin) = self.object_origins.get(src).copied() {
                        self.object_origins.insert(*dst, origin);
                    }
                }
            }
            _ => {}
        }
        self.budget.operations += 1;
        self.function.states[state.0].operations.push(operation);
        Ok(())
    }

    fn emit(&mut self, operation: TaskOp) -> KuResult<()> {
        self.emit_at(
            self.current
                .ok_or_else(|| unsupported("statements after unconditional exit", self.span))?,
            operation,
        )
    }

    fn terminate(&mut self, terminator: TaskTerminator) -> KuResult<StateId> {
        let state = self
            .current
            .take()
            .ok_or_else(|| unsupported("statements after unconditional exit", self.span))?;
        self.function.states[state.0].terminator = terminator;
        Ok(state)
    }

    fn copy_or_move(&mut self, source: SlotId) -> KuResult<SlotId> {
        if let Some(owner) = self.nullable_views.get(&source).copied() {
            let ty = self.function.slots[source.0].ty.clone();
            if matches!(ty, TaskSlotType::Value { borrowed: true, .. }) {
                let TaskSlotType::Value { ty, .. } = ty else {
                    unreachable!()
                };
                let destination = self.slot(value_slot(ty))?;
                self.end_nullable_view(source)?;
                self.emit(TaskOp::Collection {
                    dst: destination,
                    source: Some(owner),
                    other: None,
                    operation: TaskCollectionOperation::NullableTake,
                })?;
                self.nullable_facts.remove(&owner);
                return Ok(destination);
            }
        }
        let ty = self.function.slots[source.0].ty.clone();
        if self.in_finally_body && matches!(ty, TaskSlotType::Task { .. }) {
            return Err(unsupported(
                "moving a Task inside a native Task finally body",
                self.span,
            ));
        }
        if matches!(ty, TaskSlotType::Task { .. })
            && self.slot_owners[source.0] != self.scopes.last().copied()
        {
            return Err(unsupported(
                "moving a Task across lexical scopes",
                self.span,
            ));
        }
        // An anonymous owned result already has one initialized owner in this
        // exact lexical scope. Forward its header to the consuming caller;
        // introducing another Move would only add an empty logical slot.
        // Named bindings, loans, Task/Callable identities and protected exits
        // keep their distinct snapshot/ownership transfer below. None is the
        // ordinary function-root scope, not permission to cross a scope edge.
        if matches!(&ty, TaskSlotType::Value {ty,borrowed:false}
                if !matches!(ty,IrType::Nullable(_)))
            && owned_value(&ty)
            && !self.stable_slots[source.0]
            && self.slot_owners[source.0] == self.scopes.last().copied()
            && !self.protected
            && !self.in_finally_body
            && self.finalies.is_empty()
            && !self.pending_primaries.contains(&source)
            && !self.nullable_views.contains_key(&source)
            && !self.nullable_views.values().any(|owner| *owner == source)
        {
            return Ok(source);
        }
        let destination = self.slot(ty.clone())?;
        self.emit(if copy_value(&ty) {
            TaskOp::Copy {
                dst: destination,
                src: source,
            }
        } else {
            TaskOp::Move {
                dst: destination,
                src: source,
            }
        })?;
        Ok(destination)
    }

    fn exit_result(&mut self, value: SlotId) -> KuResult<()> {
        if self.function.slots[value.0].ty != value_slot(self.function.result.clone()) {
            return Err(unsupported(
                "return values that do not match the declared Result",
                self.span,
            ));
        }
        if self.in_finally_body && !self.protected {
            self.discard_finally_primaries()?;
        }
        if self.protected {
            self.terminate(TaskTerminator::Jump {
                target: self
                    .protected_finish
                    .expect("protected finally continuation"),
            })?;
        } else if !self.finalies.is_empty() {
            // A saved return must survive the lexical drops before finally.
            let saved = self.slot(value_slot(self.function.result.clone()))?;
            self.slot_owners[saved.0] = None;
            self.emit(TaskOp::Move {
                dst: saved,
                src: value,
            })?;
            self.pending_primaries.push(saved);
            self.lower_finally_exit(FinallyExit::Return(saved), 0, 0, self.statement_depth)?;
            self.pending_primaries.pop();
        } else {
            self.terminate(TaskTerminator::Exit { value })?;
        }
        Ok(())
    }

    fn discard_finally_primaries(&mut self) -> KuResult<()> {
        for index in (0..self.pending_primaries.len()).rev() {
            self.emit(TaskOp::DropIfInit {
                slot: self.pending_primaries[index],
            })?;
        }
        Ok(())
    }

    fn cleanup_state(&mut self) -> KuResult<StateId> {
        if let Some(context) = self.finalies.last() {
            return Ok(context.cleanup);
        }
        let state = self.state(TaskTerminator::Terminate)?;
        self.cleanup_exits.push(state);
        Ok(state)
    }

    fn marker(&mut self, operation: TaskOp) -> KuResult<()> {
        let entry = self.state(TaskTerminator::Terminate)?;
        self.terminate(TaskTerminator::Jump { target: entry })?;
        self.current = Some(entry);
        self.emit(operation)?;
        let after = self.state(TaskTerminator::Terminate)?;
        self.terminate(TaskTerminator::Jump { target: after })?;
        self.current = Some(after);
        Ok(())
    }

    fn fail_payload(&mut self, value: &Expr, span: Span, depth: usize) -> KuResult<SlotId> {
        if let Some(super::InlineErrorFields {
            fields,
            layout_order,
        }) = super::inline_error_fields(value)
        {
            self.budget.expression(depth, value.span)?;
            self.budget.analysis(fields.len(), value.span)?;
            let string = value_slot(IrType::Str);
            let mut sources = Vec::with_capacity(fields.len());
            for (name, expression) in fields {
                self.budget.text(name.len(), expression.span)?;
                let source = self.expression(expression, depth + 1)?;
                let source = self.copy_or_move(source)?;
                if self.function.slots[source.0].ty != string {
                    return Err(unsupported(
                        &format!("non-str Error field {name}"),
                        expression.span,
                    ));
                }
                sources.push(source);
            }
            let dst = self.slot(value_slot(super::error_ir_type()))?;
            let elements = layout_order.map(|index| sources[index]).into();
            self.emit(TaskOp::RecordMake { dst, elements })?;
            return Ok(dst);
        }

        let mut source = self.expression(value, depth)?;
        if self.nullable_views.contains_key(&source) {
            source = self.copy_or_move(source)?;
        }
        if self.function.slots[source.0].ty == value_slot(IrType::Str) {
            let dst = self.slot(value_slot(super::error_ir_type()))?;
            self.emit(TaskOp::MakeError {
                dst,
                message: source,
            })?;
            Ok(dst)
        } else if matches!(&self.function.slots[source.0].ty,
            TaskSlotType::Value { ty, .. } if task::error_type(ty))
        {
            Ok(source)
        } else {
            Err(unsupported("fail of a value other than str or Error", span))
        }
    }

    fn raise_error(&mut self, error: SlotId) -> KuResult<()> {
        let leaves_finally =
            self.in_finally_body && self.handlers.len() <= self.finally_body_handler_depth;
        if leaves_finally && !self.protected {
            self.discard_finally_primaries()?;
        }
        if let Some(handler) = self.handlers.last().copied() {
            if error == handler.error {
                // A plain try/catch may receive the Result error directly in
                // its one parent-scope delivery slot. It is already owned here;
                // keep the same drain/jump without an invalid self-Move.
                self.emit(TaskOp::Read { slot: error })?;
            } else {
                self.emit(TaskOp::Move {
                    dst: handler.error,
                    src: error,
                })?;
            }
            if self.protected {
                self.handlers.last_mut().expect("active handler").used = true;
                self.terminate(TaskTerminator::Jump {
                    target: handler.target,
                })?;
                Ok(())
            } else if self.finalies.len() > handler.finally_depth
                || (self.unwinding && leaves_finally)
            {
                self.pending_primaries.push(handler.error);
                let result = self.lower_finally_exit(
                    FinallyExit::Jump(handler.target),
                    handler.finally_depth,
                    handler.retained_depth,
                    self.statement_depth,
                );
                self.pending_primaries.pop();
                result
            } else {
                self.handlers.last_mut().expect("active handler").used = true;
                self.record_catch_nullable_facts(handler.target)?;
                self.lower_scoped_jump(handler.target, handler.retained_depth)
            }
        } else if self.protected {
            self.terminate(TaskTerminator::Jump {
                target: self
                    .protected_finish
                    .expect("protected finally continuation"),
            })?;
            Ok(())
        } else {
            let result = self.slot(value_slot(self.function.result.clone()))?;
            self.emit(TaskOp::WrapError {
                dst: result,
                src: error,
            })?;
            self.exit_result(result)
        }
    }

    fn record_catch_nullable_facts(&mut self, target: StateId) -> KuResult<()> {
        let Some(incoming) = self.catch_nullable_facts.get_mut(&target) else {
            return Ok(());
        };
        if let Some(facts) = incoming {
            self.budget.analysis(facts.len(), self.span)?;
            facts.retain(|slot, present| self.nullable_facts.get(slot) == Some(present));
        } else {
            self.budget.analysis(self.nullable_facts.len(), self.span)?;
            *incoming = Some(self.nullable_facts.clone());
        }
        Ok(())
    }

    fn save_nullable_facts_during_catch_lowering(
        &mut self,
    ) -> KuResult<Option<HashMap<SlotId, bool>>> {
        if self.catch_nullable_facts.is_empty() {
            return Ok(None);
        }
        self.budget.analysis(self.nullable_facts.len(), self.span)?;
        Ok(Some(self.nullable_facts.clone()))
    }

    fn constant(&mut self, value: TaskConstant, ty: IrType) -> KuResult<SlotId> {
        let slot = self.slot(value_slot(ty))?;
        self.emit(TaskOp::Init { dst: slot, value })?;
        Ok(slot)
    }

    fn expression(&mut self, expression: &Expr, depth: usize) -> KuResult<SlotId> {
        self.budget.expression(depth, expression.span)?;
        match &expression.kind {
            ExprKind::Unary {
                op: UnaryOp::Negate,
                expr,
            } if matches!(expr.kind, ExprKind::Literal(Literal::Float(number)) if number.is_finite()) =>
            {
                let ExprKind::Literal(Literal::Float(number)) = expr.kind else {
                    unreachable!()
                };
                self.constant(TaskConstant::FloatBits((-number).to_bits()), IrType::Float)
            }
            ExprKind::Unary { op, expr } => {
                let source = self.expression(expr, depth + 1)?;
                let (op, ty) = match op {
                    UnaryOp::Negate
                        if self.function.slots[source.0].ty == value_slot(IrType::Float) =>
                    {
                        (TaskUnaryOp::Negate, IrType::Float)
                    }
                    UnaryOp::Negate => (TaskUnaryOp::Negate, IrType::Int),
                    UnaryOp::Not => (TaskUnaryOp::Not, IrType::Bool),
                };
                if self.function.slots[source.0].ty != value_slot(ty.clone()) {
                    return Err(unsupported(
                        "unary operands other than numbers for - or bool for !",
                        expression.span,
                    ));
                }
                let destination = self.slot(value_slot(ty))?;
                self.emit(TaskOp::Unary {
                    dst: destination,
                    op,
                    src: source,
                })?;
                Ok(destination)
            }
            ExprKind::Binary { left, op, right } if matches!(op, BinaryOp::And | BinaryOp::Or) => {
                self.logical_expression(left, *op, right, depth, expression.span)
            }
            ExprKind::Binary { left, op, right } => {
                if let Some(result) = self.nullable_null_comparison(left, *op, right, depth)? {
                    return Ok(result);
                }
                let source = self.expression(left, depth + 1)?;
                if *op == BinaryOp::Add
                    && matches!(
                        &self.function.slots[source.0].ty,
                        TaskSlotType::Value {
                            ty: IrType::Str,
                            ..
                        }
                    )
                {
                    return self.string_concat_expression(
                        source,
                        !matches!(&left.kind, ExprKind::Variable(_)),
                        right,
                        expression.span,
                        depth,
                    );
                }
                let equality = matches!(op, BinaryOp::Equal | BinaryOp::NotEqual);
                if equality
                    && matches!(&self.function.slots[source.0].ty,
                        TaskSlotType::Value { ty, .. } if task::enum_name(ty).is_some())
                {
                    return self.unit_enum_equality(source, *op, right, depth);
                }
                if equality && nullable::string_like(&self.function.slots[source.0].ty) {
                    return self.string_equality_expression(
                        source,
                        !matches!(&left.kind, ExprKind::Variable(_)),
                        *op,
                        right,
                        expression.span,
                        depth,
                    );
                }
                let input_type = match &self.function.slots[source.0].ty {
                    TaskSlotType::Value {
                        ty: IrType::Nullable(inner),
                        borrowed: false,
                    } if equality && matches!(inner.as_ref(), IrType::Int | IrType::Bool) => {
                        IrType::Nullable(inner.clone())
                    }
                    TaskSlotType::Value {
                        ty: IrType::Int,
                        borrowed: false,
                    } => IrType::Int,
                    TaskSlotType::Value {
                        ty: IrType::Float,
                        borrowed: false,
                    } => IrType::Float,
                    TaskSlotType::Value {
                        ty: IrType::Bool,
                        borrowed: false,
                    } if equality => IrType::Bool,
                    _ => {
                        return Err(unsupported(
                            "binary operands other than numbers or same-type bool/str equality",
                            left.span,
                        ))
                    }
                };
                // Freeze the completed LHS before any RHS Start/Await/TryResult.
                // Do not rely on C operand order or reread a live source slot.
                let left = self.copy_or_move(source)?;
                let right = self.expression(right, depth + 1)?;
                let numeric = |slot: SlotId| {
                    matches!(
                        self.function.slots[slot.0].ty,
                        TaskSlotType::Value {
                            ty: IrType::Int | IrType::Float,
                            borrowed: false
                        }
                    )
                };
                let floating = numeric(left)
                    && numeric(right)
                    && (input_type == IrType::Float
                        || self.function.slots[right.0].ty == value_slot(IrType::Float));
                let compatible = if floating && !equality {
                    *op != BinaryOp::Remainder
                } else if equality {
                    let left = match &input_type {
                        IrType::Nullable(inner) => inner.as_ref(),
                        ty => ty,
                    };
                    let right = match &self.function.slots[right.0].ty {
                        TaskSlotType::Value {
                            ty: IrType::Nullable(inner),
                            ..
                        } => inner.as_ref(),
                        TaskSlotType::Value { ty, .. } => ty,
                        _ => return Err(unsupported("Task equality operand", expression.span)),
                    };
                    left == right
                } else {
                    self.function.slots[right.0].ty == value_slot(input_type)
                };
                if !compatible {
                    return Err(unsupported(
                        "mixed binary operand types in a Task frame",
                        expression.span,
                    ));
                }
                let number = if floating { IrType::Float } else { IrType::Int };
                let (op, output_type) = match op {
                    BinaryOp::Add => (TaskBinaryOp::Add, number),
                    BinaryOp::Subtract => (TaskBinaryOp::Subtract, number),
                    BinaryOp::Multiply => (TaskBinaryOp::Multiply, number),
                    BinaryOp::Divide => (TaskBinaryOp::Divide, number),
                    BinaryOp::Remainder => (TaskBinaryOp::Remainder, IrType::Int),
                    BinaryOp::Equal => (TaskBinaryOp::Equal, IrType::Bool),
                    BinaryOp::NotEqual => (TaskBinaryOp::NotEqual, IrType::Bool),
                    BinaryOp::Less => (TaskBinaryOp::Less, IrType::Bool),
                    BinaryOp::LessEqual => (TaskBinaryOp::LessEqual, IrType::Bool),
                    BinaryOp::Greater => (TaskBinaryOp::Greater, IrType::Bool),
                    BinaryOp::GreaterEqual => (TaskBinaryOp::GreaterEqual, IrType::Bool),
                    BinaryOp::And | BinaryOp::Or => {
                        unreachable!("logical expressions lower through branches")
                    }
                };
                let destination = self.slot(value_slot(output_type))?;
                self.emit(TaskOp::Binary {
                    dst: destination,
                    op,
                    left,
                    right,
                })?;
                Ok(destination)
            }
            ExprKind::Literal(literal) => match literal {
                Literal::Int(value) => self.constant(TaskConstant::Int(*value), IrType::Int),
                Literal::Float(value) if value.is_finite() => {
                    self.constant(TaskConstant::FloatBits(value.to_bits()), IrType::Float)
                }
                Literal::Bool(value) => self.constant(TaskConstant::Bool(*value), IrType::Bool),
                Literal::Null => self.constant(TaskConstant::Null, IrType::Null),
                Literal::String(value) => {
                    self.budget.text(value.len(), expression.span)?;
                    self.constant(TaskConstant::Str(value.clone()), IrType::Str)
                }
                _ => Err(unsupported("this literal in a Task frame", expression.span)),
            },
            ExprKind::Array(elements) => {
                self.array_literal_expression(elements, expression.span, depth)
            }
            ExprKind::Variable(name) => self.variable_expression(name, expression.span),
            ExprKind::ObjectLiteral { fields } => {
                self.json_object_expression(fields, expression.span, depth)
            }
            ExprKind::Index { target, index } => {
                self.index_expression(target, index, expression.span, depth, false)
            }
            ExprKind::StructLiteral { name, fields } => {
                self.record_literal(name, fields, expression.span, depth)
            }
            ExprKind::OptionalField { target, name } => self
                .record_field_expression(target, name, true, expression.span, depth)?
                .ok_or_else(|| {
                    unsupported("optional projection of this Task value", expression.span)
                }),
            ExprKind::Field { target, name } => {
                if let Some(value) = self.enum_literal(target, name, expression.span)? {
                    return Ok(value);
                }
                if let Some(field) =
                    self.record_field_expression(target, name, false, expression.span, depth)?
                {
                    return Ok(field);
                }
                if let ExprKind::Field {
                    target: module,
                    name: table,
                } = &target.kind
                {
                    if self.std_http
                        && matches!(&module.kind, ExprKind::Variable(module) if module == "http")
                        && self.local_binding("http").is_none()
                        && !self.signatures.contains_key("http")
                        && matches!(table.as_str(), "status" | "code")
                    {
                        let value =
                            crate::stdlib::http::constant_code(table, name).ok_or_else(|| {
                                unsupported("an unknown HTTP status constant", expression.span)
                            })?;
                        return self.constant(TaskConstant::Int(value), IrType::Int);
                    }
                }
                if self.std_http
                    && matches!(&target.kind, ExprKind::Variable(module) if module == "http")
                    && self.local_binding("http").is_none()
                    && matches!(name.as_str(), "status" | "code")
                {
                    return Err(unsupported("HTTP constant objects as Task values; read a status/code member into an int instead", expression.span));
                }
                if let ExprKind::Field {
                    target: request,
                    name: map,
                } = &target.kind
                {
                    if matches!(map.as_str(), "params" | "query" | "headers") {
                        let source = self.expression(request, depth + 2)?;
                        if matches!(&self.function.slots[source.0].ty,TaskSlotType::Value {ty,..} if task::http_request_type(ty) || task::http_response_type(ty) && map=="headers")
                        {
                            let destination = self.slot(value_slot(IrType::Str))?;
                            let key =
                                self.constant(TaskConstant::Str(name.clone()), IrType::Str)?;
                            self.emit(TaskOp::HttpMapGet {
                                dst: destination,
                                request: source,
                                key,
                                map: map.clone(),
                            })?;
                            self.emit(TaskOp::Drop { slot: key })?;
                            return Ok(destination);
                        }
                        if let Some(field) =
                            self.temporary_record_projection(source, &[map, name], expression.span)?
                        {
                            return Ok(field);
                        }
                        return Err(unsupported("this request map projection", expression.span));
                    }
                }
                let source = self.expression(target, depth + 1)?;
                if self.object_origins.contains_key(&source) {
                    let key = Expr::new(
                        ExprKind::Literal(Literal::String(name.clone())),
                        expression.span,
                    );
                    return self.json_read_materialized(
                        source,
                        !matches!(&target.kind, ExprKind::Variable(_)),
                        &key,
                        expression.span,
                        depth,
                        false,
                    );
                }
                if let Some(field) =
                    self.temporary_record_projection(source, &[name], expression.span)?
                {
                    return Ok(field);
                }
                if !matches!(&self.function.slots[source.0].ty,
                    TaskSlotType::Value { ty, .. }
                    if task::error_type(ty) && matches!(name.as_str(), "domain" | "code" | "message")
                    || task::http_request_type(ty) && matches!(name.as_str(),"method"|"path"|"body")
                    || task::http_response_type(ty) && matches!(name.as_str(),"status"|"body"))
                {
                    return Err(unsupported("this field projection", expression.span));
                }
                let field_type = if name == "status" {
                    IrType::Int
                } else {
                    IrType::Str
                };
                let destination = self.slot(value_slot(field_type))?;
                self.emit(TaskOp::ErrorField {
                    dst: destination,
                    src: source,
                    field: name.clone(),
                })?;
                Ok(destination)
            }
            ExprKind::Call { callee, args } => {
                self.call_expression(callee, args, expression.span, depth)
            }
            ExprKind::Await(expression) => {
                if self.in_finally_body {
                    return Err(unsupported(
                        "Await inside a native Task finally body",
                        expression.span,
                    ));
                }
                let source = self.expression(expression, depth + 1)?;
                let TaskSlotType::Task { result } = &self.function.slots[source.0].ty else {
                    return Err(unsupported("await of a non-Task value", expression.span));
                };
                let result = result.clone();
                // Await consumes the existing outer owner directly. Introducing
                // an inner hidden Move would change its cancellation duty.
                let hidden = if self.slot_owners[source.0] != self.scopes.last().copied() {
                    source
                } else {
                    self.copy_or_move(source)?
                };
                let destination = self.slot(value_slot(result))?;
                let poll = self.state(TaskTerminator::Terminate)?;
                let ready = self.state(TaskTerminator::Terminate)?;
                let cleanup = self.cleanup_state()?;
                self.terminate(TaskTerminator::Jump { target: poll })?;
                self.function.states[poll.0].terminator = TaskTerminator::Await {
                    task: hidden,
                    dst: destination,
                    ready,
                    cleanup,
                };
                self.current = Some(ready);
                Ok(destination)
            }
            ExprKind::TryUnwrap { expr } => {
                let source = if let ExprKind::Index { target, index } = &expr.kind {
                    self.budget.expression(depth + 1, expr.span)?;
                    self.index_expression(target, index, expr.span, depth + 1, true)?
                } else {
                    self.expression(expr, depth + 1)?
                };
                let TaskSlotType::Value {
                    ty: IrType::Result(inner),
                    ..
                } = &self.function.slots[source.0].ty
                else {
                    return Err(unsupported("? on a non-Result value", expression.span));
                };
                let destination = self.slot(value_slot(inner.as_ref().clone()))?;
                let catches_error = !self.handlers.is_empty();
                let unwind_error = !self.finalies.is_empty() || self.protected;
                // Every error edge leaves this plain try body. Deliver into
                // its existing parent-scope catch owner directly rather than
                // allocating a terminator-owned Error header only to move it
                // there immediately. Catch binding/drop clears this slot before
                // re-entry; all finally/protected paths keep their old staging.
                let direct_catch = catches_error
                    && self.finalies.is_empty()
                    && !self.protected
                    && !self.in_finally_body
                    && !self.unwinding
                    && self.pending_primaries.is_empty();
                let error = if direct_catch {
                    self.handlers.last().expect("active catch owner").error
                } else {
                    self.slot(value_slot(if catches_error {
                        super::error_ir_type()
                    } else {
                        self.function.result.clone()
                    }))?
                };
                let ok = self.state(TaskTerminator::Terminate)?;
                let err = self.state(if catches_error || unwind_error {
                    TaskTerminator::Terminate
                } else {
                    TaskTerminator::Exit { value: error }
                })?;
                self.terminate(TaskTerminator::TryResult {
                    src: source,
                    ok_value: destination,
                    err_result: error,
                    ok,
                    err,
                })?;
                if catches_error || unwind_error {
                    self.current = Some(err);
                    if catches_error {
                        self.raise_error(error)?;
                    } else {
                        self.exit_result(error)?;
                    }
                }
                self.current = Some(ok);
                Ok(destination)
            }
            ExprKind::Match { value, arms } => self.enum_match(value, arms, expression.span, depth),
            _ => Err(unsupported(
                "this expression in the bounded primitive Task subset",
                expression.span,
            )),
        }
    }

    // A comparison only reads its operands. Keep ordinary string owners alive;
    // snapshot a named LHS only when RHS effects can move or replace it. The
    // existing bounded read-only expression check also covers literal RHSs.
    #[inline(never)]
    fn string_equality_expression(
        &mut self,
        source: SlotId,
        temporary_left: bool,
        op: BinaryOp,
        right: &Expr,
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        let snapshot = !temporary_left && !self.pure_array_index(right)?;
        let left = if snapshot {
            let ty = match &self.function.slots[source.0].ty {
                TaskSlotType::Value { ty, .. } => ty.clone(),
                _ => unreachable!(),
            };
            let left = self.slot(value_slot(ty.clone()))?;
            if matches!(ty, IrType::Nullable(_)) {
                self.emit(TaskOp::Collection {
                    dst: left,
                    source: Some(source),
                    other: None,
                    operation: TaskCollectionOperation::NullableClone,
                })?;
            } else {
                self.emit(TaskOp::StringClone {
                    dst: left,
                    src: source,
                })?;
            }
            self.end_nullable_view(source)?;
            left
        } else {
            source
        };
        let temporary_right = !matches!(&right.kind, ExprKind::Variable(_));
        let right = self.expression(right, depth + 1)?;
        if !nullable::string_like(&self.function.slots[right.0].ty) {
            return Err(unsupported(
                "mixed binary operand types in a Task frame",
                span,
            ));
        }
        let destination = self.slot(value_slot(IrType::Bool))?;
        self.emit(TaskOp::Binary {
            dst: destination,
            op: match op {
                BinaryOp::Equal => TaskBinaryOp::Equal,
                BinaryOp::NotEqual => TaskBinaryOp::NotEqual,
                _ => unreachable!("only string equality reaches this lowering"),
            },
            left,
            right,
        })?;
        self.end_nullable_view(left)?;
        self.end_nullable_view(right)?;
        if temporary_left || snapshot {
            self.emit(TaskOp::Drop { slot: left })?;
        }
        if temporary_right {
            self.emit(TaskOp::Drop { slot: right })?;
        }
        Ok(destination)
    }

    // String owners and allocation temporaries stay outside ordinary recursive
    // expression frames. Preserve the completed left value before RHS effects.
    #[inline(never)]
    fn string_concat_expression(
        &mut self,
        source: SlotId,
        temporary_left: bool,
        right: &Expr,
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        let left = self.slot(value_slot(IrType::Str))?;
        self.emit(TaskOp::StringClone {
            dst: left,
            src: source,
        })?;
        self.end_nullable_view(source)?;
        if temporary_left {
            self.emit(TaskOp::Drop { slot: source })?;
        }
        let temporary_right = !matches!(&right.kind, ExprKind::Variable(_));
        let right = self.expression(right, depth + 1)?;
        if !matches!(
            &self.function.slots[right.0].ty,
            TaskSlotType::Value {
                ty: IrType::Str,
                ..
            }
        ) {
            return Err(unsupported(
                "mixed string concatenation operand types",
                span,
            ));
        }
        let destination = self.slot(value_slot(IrType::Str))?;
        self.emit(TaskOp::StringConcat {
            dst: destination,
            left,
            right,
        })?;
        self.end_nullable_view(right)?;
        // This owner is a lowering-only snapshot. Both input expressions retain
        // their ordinary ownership, including any explicit move in the RHS.
        self.emit(TaskOp::Drop { slot: left })?;
        if temporary_right {
            self.emit(TaskOp::Drop { slot: right })?;
        }
        Ok(destination)
    }

    // Keep the large Option<IrType> argument out of every recursive Unary
    // frame, including frames which never evaluate an array expression.
    #[inline(never)]
    fn array_literal_expression(
        &mut self,
        elements: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        self.array_expression(elements, None, span, depth)
    }

    #[inline(never)]
    fn array_expression(
        &mut self,
        elements: &[Expr],
        expected: Option<IrType>,
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        if elements.len() > TaskLimits::default().max_slots {
            return Err(unsupported(
                "array elements beyond the Task slot limit",
                span,
            ));
        }
        self.budget.analysis(elements.len(), span)?;
        let boxed_pg = matches!(&expected, Some(IrType::Named(name)) if name == "__ku_value");
        let mut element_type = expected;
        let mut sources = Vec::with_capacity(elements.len());
        for expression in elements {
            let value = if !boxed_pg && matches!(expression.kind, ExprKind::ObjectLiteral { .. }) {
                self.map_element_expression(expression, depth + 1)?
            } else if let Some(row) = element_type
                .as_ref()
                .filter(|t| task::frame_array(t) || task::local_map_element(t))
            {
                // Keep empty rows typed and charge the nested expression using
                // the same depth and work limits as any flat array literal.
                self.direct_argument_expression(expression, &value_slot(row.clone()), depth + 1)?
            } else {
                self.expression(expression, depth + 1)?
            };
            let TaskSlotType::Value {
                ty,
                borrowed: false,
            } = &self.function.slots[value.0].ty
            else {
                return Err(unsupported(
                    "array element other than int, float, bool or str",
                    span,
                ));
            };
            if if boxed_pg {
                !matches!(ty, IrType::Int | IrType::Bool | IrType::Null | IrType::Str)
            } else {
                !(matches!(ty, IrType::Int | IrType::Bool | IrType::Str | IrType::Float)
                    || task::frame_array(ty)
                    || task::local_map_element(ty))
                    || element_type.as_ref().is_some_and(|expected| expected != ty)
            } {
                return Err(unsupported("mixed or nested array elements", span));
            }
            if !boxed_pg {
                element_type = Some(ty.clone());
            }
            sources.push(self.copy_or_move(value)?);
        }
        let ty = element_type.ok_or_else(|| {
            unsupported(
                "empty array without an explicit flat array annotation",
                span,
            )
        })?;
        let dst = self.slot(value_slot(IrType::Array(Box::new(ty))))?;
        self.emit(TaskOp::ArrayMake {
            dst,
            elements: sources,
        })?;
        Ok(dst)
    }

    // Keep function signatures and Callable temporaries outside each recursive
    // expression frame. Even a Unary-only AST must fit the original depth gate.
    #[inline(never)]
    fn variable_expression(&mut self, name: &str, span: Span) -> KuResult<SlotId> {
        if matches!(self.local_binding(name), Some(LocalBinding::Closure(_))) {
            return Err(unsupported(
                "a Task lexical closure escaping a direct call",
                span,
            ));
        }
        if let Some(local) = self.local(name) {
            return self.nullable_variable_read(local);
        }
        let Some(signature) = self.signatures.get(name) else {
            return Err(unsupported(
                "an unknown local or first-class function value",
                span,
            ));
        };
        let work = signature
            .parameters
            .iter()
            .try_fold(1usize, |work, parameter| {
                work.checked_add(match parameter {
                    TaskSlotType::Callable { parameters, .. } => parameters.len() + 1,
                    _ => 1,
                })
            })
            .ok_or_else(|| unsupported("signature work beyond the Task analysis budget", span))?;
        self.budget.analysis(work, span)?;
        let signature = signature.clone();
        // Callable identities remain first-order. A helper that accepts a
        // callable may be called directly, but is not itself a callable value.
        let mut parameters = Vec::with_capacity(signature.parameters.len());
        for parameter in signature.parameters {
            self.budget.analysis(1, span)?;
            let TaskSlotType::Value {
                ty,
                borrowed: false,
            } = parameter
            else {
                return Err(unsupported(
                    "a higher-order helper as a function value",
                    span,
                ));
            };
            parameters.push(ty);
        }
        let slot = self.slot(TaskSlotType::Callable {
            parameters,
            result: signature.result,
        })?;
        self.emit(TaskOp::InitCallable {
            dst: slot,
            function: signature.id,
        })?;
        Ok(slot)
    }

    // Array type construction and slot temporaries must not enlarge every
    // recursive ordinary-call frame on the original nested-call depth route.
    #[inline(never)]
    fn array_slot_method(&mut self, source: SlotId, name: &str) -> KuResult<Option<SlotId>> {
        if matches!(&self.function.slots[source.0].ty,TaskSlotType::Value {ty,..}
                if task::frame_array(ty) || (name != "clone" && task::local_map_array(ty)))
        {
            let ty = if name == "clone" {
                self.function.slots[source.0].ty.clone()
            } else {
                value_slot(IrType::Int)
            };
            let dst = self.slot(ty)?;
            self.emit(if name == "clone" {
                TaskOp::ArrayClone { dst, src: source }
            } else {
                TaskOp::ArrayLen { dst, src: source }
            })?;
            if name == "is_empty" {
                let zero = self.constant(TaskConstant::Int(0), IrType::Int)?;
                let empty = self.slot(value_slot(IrType::Bool))?;
                self.emit(TaskOp::Binary {
                    dst: empty,
                    op: TaskBinaryOp::Equal,
                    left: dst,
                    right: zero,
                })?;
                return Ok(Some(empty));
            }
            return Ok(Some(dst));
        }
        Ok(None)
    }

    // This precheck never recursively walks the source or grows its worklist.
    // Unknown/effectful syntax and the 64-node boundary conservatively snapshot.
    #[inline(never)]
    fn pure_array_index(&mut self, expression: &Expr) -> KuResult<bool> {
        let mut pending = [None; 64];
        pending[0] = Some(expression);
        let mut count = 1usize;
        let mut visited = 0usize;
        while count != 0 {
            if visited == pending.len() {
                return Ok(false);
            }
            count -= 1;
            let expression = pending[count].take().expect("bounded index worklist");
            visited += 1;
            self.budget.analysis(1, expression.span)?;
            match &expression.kind {
                ExprKind::Literal(_) | ExprKind::Variable(_) => {}
                ExprKind::Unary { expr, .. } => {
                    if count == pending.len() {
                        return Ok(false);
                    }
                    pending[count] = Some(expr.as_ref());
                    count += 1;
                }
                ExprKind::Binary { left, right, .. } => {
                    if count + 2 > pending.len() {
                        return Ok(false);
                    }
                    pending[count] = Some(right.as_ref());
                    pending[count + 1] = Some(left.as_ref());
                    count += 2;
                }
                ExprKind::Call { callee, args } if args.is_empty() => {
                    let ExprKind::Field { target, name } = &callee.kind else {
                        return Ok(false);
                    };
                    let ExprKind::Variable(binding) = &target.kind else {
                        return Ok(false);
                    };
                    let Some(source) = self.local(binding) else {
                        return Ok(false);
                    };
                    let TaskSlotType::Value {
                        ty,
                        borrowed: false,
                    } = &self.function.slots[source.0].ty
                    else {
                        return Ok(false);
                    };
                    let readonly = match name.as_str() {
                        "len" => ty == &IrType::Str || task::flat_array(ty),
                        "byte_len" => ty == &IrType::Str,
                        "is_empty" => task::flat_array(ty),
                        _ => false,
                    };
                    if !readonly || visited + 2 > pending.len() {
                        return Ok(false);
                    }
                    // The direct Field and Variable nodes are known without
                    // visiting another subtree, but still pay for their work.
                    self.budget.analysis(2, expression.span)?;
                    visited += 2;
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    #[inline(never)]
    fn array_try_get_expression(
        &mut self,
        object: &Expr,
        index: &Expr,
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        let source = self.expression(object, depth + 1)?;
        self.array_read_slot(object, source, index, span, depth, true)
    }

    #[inline(never)]
    fn array_read_slot(
        &mut self,
        object: &Expr,
        source: SlotId,
        index: &Expr,
        span: Span,
        depth: usize,
        recoverable: bool,
    ) -> KuResult<SlotId> {
        let TaskSlotType::Value { ty, borrowed } = &self.function.slots[source.0].ty else {
            return Err(unsupported("indexing a non-array value", span));
        };
        let IrType::Array(element) = ty else {
            return Err(unsupported("try_get on a non-array value", span));
        };
        let optional = matches!(element.as_ref(), IrType::Nullable(_)) && task::local_map_array(ty);
        if !(task::flat_array(ty) || optional) || recoverable && (*borrowed || optional) {
            return Err(unsupported(
                "try_get on a nested, borrowed or unsupported array",
                span,
            ));
        }
        let snapshot_allowed = !*borrowed && !optional;
        let array_type = ty.clone();
        let result_type = if recoverable {
            IrType::Result(element.clone())
        } else {
            (**element).clone()
        };
        let temporary = !matches!(&object.kind, ExprKind::Variable(_));
        let array = if !temporary && !self.pure_array_index(index)? {
            if !snapshot_allowed {
                return Err(unsupported(
                    "evaluate this index before reading a borrowed row or an optional element",
                    index.span,
                ));
            }
            let snapshot = self.slot(value_slot(array_type))?;
            self.emit(TaskOp::ArrayClone {
                dst: snapshot,
                src: source,
            })?;
            snapshot
        } else {
            source
        };
        let index = self.expression(index, depth + 1)?;
        if self.function.slots[index.0].ty != value_slot(IrType::Int) {
            return Err(unsupported("try_get with a non-int index", span));
        }
        let destination = self.slot(value_slot(result_type))?;
        self.emit(if !recoverable {
            TaskOp::ArrayRead {
                dst: destination,
                array,
                index,
            }
        } else {
            TaskOp::ArrayTryGet {
                dst: destination,
                array,
                index,
            }
        })?;
        if temporary || array != source {
            self.emit(TaskOp::Drop { slot: array })?;
        }
        Ok(destination)
    }

    #[inline(never)]
    fn string_or_callable_method_expression(
        &mut self,
        object: &Expr,
        name: &str,
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        let source = self.expression(object, depth + 1)?;
        if name != "byte_len" {
            if let Some(dst) = self.array_slot_method(source, name)? {
                if !matches!(object.kind, ExprKind::Variable(_)) {
                    self.emit(TaskOp::Drop { slot: source })?;
                }
                return Ok(dst);
            }
        }
        if name == "is_empty" {
            return Err(unsupported("is_empty on a non-array receiver", span));
        }
        let ty = self.function.slots[source.0].ty.clone();
        if name == "clone"
            && (matches!(object.kind, ExprKind::Index { .. })
                || matches!(
                    self.current.and_then(|state| self.function.states[state.0].operations.last()),
                    Some(TaskOp::RecordField {dst,src,take:false,..}) if *dst==source
                    && matches!(self.function.slots[src.0].ty, TaskSlotType::Value{borrowed:true,..})
                ))
            && ty == value_slot(IrType::Str)
            && !self.stable_slots[source.0]
            && self.slot_owners[source.0] == self.scopes.last().copied()
        {
            // The element read already produced an independent owner.
            return Ok(source);
        }
        if name == "clone"
            && matches!(
                object.kind,
                ExprKind::Field { .. } | ExprKind::OptionalField { .. }
            )
            && !self.stable_slots[source.0]
            && self.slot_owners[source.0] == self.scopes.last().copied()
            && matches!(&ty, TaskSlotType::Value { ty: IrType::Nullable(inner), borrowed: false }
                if inner.as_ref() == &IrType::Str)
        {
            // Record projection already owns the active string or represents
            // null. Its fresh slot is the independent snapshot for clone().
            return Ok(source);
        }
        if matches!(
            &ty,
            TaskSlotType::Value {
                ty: IrType::Str,
                ..
            }
        ) {
            let destination = self.slot(value_slot(if name == "clone" {
                IrType::Str
            } else {
                IrType::Int
            }))?;
            self.emit(if name == "clone" {
                TaskOp::StringClone {
                    dst: destination,
                    src: source,
                }
            } else {
                TaskOp::StringLen {
                    dst: destination,
                    src: source,
                    bytes: name == "byte_len",
                }
            })?;
            self.end_nullable_view(source)?;
            // Anonymous receivers have completed their last View use. Clear
            // them here, including in a loop condition reusing the same slots.
            // Named variables retain their existing owner and lexical lifetime.
            if !matches!(&object.kind, ExprKind::Variable(_)) {
                self.emit(TaskOp::Drop { slot: source })?;
            }
            return Ok(destination);
        }
        if name == "clone" && matches!(ty, TaskSlotType::Callable { .. }) {
            let destination = self.slot(ty)?;
            self.emit(TaskOp::CloneCallable {
                dst: destination,
                src: source,
            })?;
            return Ok(destination);
        }
        Err(unsupported(
            "this receiver for a Task string or callable method",
            span,
        ))
    }

    fn is_array_namespace(&self, object: &Expr) -> bool {
        matches!(&object.kind, ExprKind::Variable(module) if module == "array" && self.local_binding(module).is_none())
    }

    #[inline(never)]
    fn string_contains_expression(
        &mut self,
        receiver: &Expr,
        argument: &Expr,
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        if self.in_finally_body {
            return Err(unsupported(
                "string.contains inside a native Task finally body",
                span,
            ));
        }
        let source = self.expression(receiver, depth + 1)?;
        let temporary_haystack = !matches!(&receiver.kind, ExprKind::Variable(_));
        let snapshot = !temporary_haystack && !self.pure_array_index(argument)?;
        let haystack = self.string_search_owner(source, snapshot, receiver.span)?;
        let temporary_haystack = temporary_haystack || haystack != source;
        let source = self.expression(argument, depth + 1)?;
        let needle = self.string_search_owner(source, false, argument.span)?;
        let temporary_needle = !matches!(&argument.kind, ExprKind::Variable(_)) || needle != source;

        let zero = self.constant(TaskConstant::Int(0), IrType::Int)?;
        let offset = self.constant(TaskConstant::Int(0), IrType::Int)?;
        let matched = self.constant(TaskConstant::Int(0), IrType::Int)?;
        // These Copy cursors are mutated in place by the bounded operation.
        self.stable_slots[offset.0] = true;
        self.stable_slots[matched.0] = true;
        let status = self.slot(value_slot(IrType::Int))?;
        let pending = self.slot(value_slot(IrType::Bool))?;
        let found = self.slot(value_slot(IrType::Bool))?;
        let step = self.state(TaskTerminator::Terminate)?;
        let repeat = self.state(TaskTerminator::Terminate)?;
        let complete = self.state(TaskTerminator::Terminate)?;
        let cleanup = self.cleanup_state()?;
        self.terminate(TaskTerminator::Jump { target: step })?;
        self.current = Some(step);
        self.emit(TaskOp::StringContainsStep {
            dst: status,
            haystack,
            needle,
            offset,
            matched,
        })?;
        self.emit(TaskOp::Binary {
            dst: pending,
            op: TaskBinaryOp::Equal,
            left: status,
            right: zero,
        })?;
        self.terminate(TaskTerminator::Branch {
            condition: pending,
            then_state: repeat,
            else_state: complete,
        })?;
        self.function.states[repeat.0].terminator = TaskTerminator::Suspend {
            resume: step,
            cleanup,
        };
        self.current = Some(complete);
        self.emit(TaskOp::Binary {
            dst: found,
            op: TaskBinaryOp::Greater,
            left: status,
            right: zero,
        })?;
        if temporary_haystack {
            self.emit(TaskOp::Drop { slot: haystack })?;
        }
        if temporary_needle {
            self.emit(TaskOp::Drop { slot: needle })?;
        }
        Ok(found)
    }

    fn string_search_owner(
        &mut self,
        source: SlotId,
        snapshot: bool,
        span: Span,
    ) -> KuResult<SlotId> {
        let TaskSlotType::Value {
            ty: IrType::Str,
            borrowed,
        } = self.function.slots[source.0].ty
        else {
            return Err(unsupported(
                "string.contains requires str operands in a native Task",
                span,
            ));
        };
        if !borrowed && !snapshot {
            return Ok(source);
        }
        let destination = self.slot(value_slot(IrType::Str))?;
        self.emit(TaskOp::StringClone {
            dst: destination,
            src: source,
        })?;
        self.end_nullable_view(source)?;
        Ok(destination)
    }

    // Ordinary nested calls do not reserve the field-call branch's type,
    // timer and ownership temporaries on every recursive frame.
    #[inline(never)]
    fn field_call_expression(
        &mut self,
        object: &Expr,
        name: &str,
        callee: &Expr,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        if let Some(value) = self.payload_enum_constructor(object, name, args, span, depth)? {
            return Ok(value);
        }
        if name == "get_or" {
            match args {
                [input, key, default] if matches!(&object.kind,ExprKind::Variable(id) if id=="object" && self.local_binding(id).is_none() && !self.signatures.contains_key(id) && !self.sync_signatures.contains_key(id)) => {
                    return self.object_default(input, key, default, span, depth)
                }
                [key, default] => return self.object_default(object, key, default, span, depth),
                _ => {}
            }
        }
        if let ("map", [mapper]) = (name, args) {
            return self.map_expression(object, mapper, span, depth);
        }
        if self.is_array_namespace(object) && matches!(name, "len" | "is_empty") {
            if let [receiver] = args {
                return self.string_or_callable_method_expression(receiver, name, span, depth);
            }
        }
        if matches!(&object.kind,ExprKind::Variable(id) if id=="math" && self.local_binding(id).is_none() && !self.signatures.contains_key(id) && !self.sync_signatures.contains_key(id))
        {
            return self.math_call(name, args, span, depth);
        }
        if let Some(value) = self.text_call(object, name, args, span, depth)? {
            return Ok(value);
        }
        if let Some(value) = self.array_collection_call(object, name, args, span, depth)? {
            return Ok(value);
        }
        if name == "contains" {
            let [argument] = args else {
                return Err(unsupported(
                    "string.contains argument count in a native Task",
                    span,
                ));
            };
            return self.string_contains_expression(object, argument, span, depth);
        }
        if matches!(&object.kind,ExprKind::Variable(module) if module=="json")
            && matches!(name, "encode" | "stringify")
            && self.std_json
            && !self.sync_signatures.contains_key("json")
            && self.local_binding("json").is_none()
            && !self.signatures.contains_key("json")
        {
            return self.json_encode_literal(args, span, depth);
        }
        if matches!(&object.kind,ExprKind::Variable(module) if module=="json")
            && matches!(name, "decode" | "parse")
            && self.std_json
            && !self.sync_signatures.contains_key("json")
            && self.local_binding("json").is_none()
            && !self.signatures.contains_key("json")
        {
            let [argument] = args else {
                return Err(unsupported("json.decode argument count", span));
            };
            let text = self.expression(argument, depth + 1)?;
            if self.function.slots[text.0].ty != value_slot(IrType::Str) {
                return Err(unsupported("json.decode requires a string", span));
            }
            let dst = self.slot(value_slot(IrType::Result(Box::new(IrType::Named(
                "__ku_value".into(),
            )))))?;
            self.emit(TaskOp::JsonDecode { dst, text })?;
            if !matches!(&argument.kind, ExprKind::Variable(_)) {
                self.emit(TaskOp::Drop { slot: text })?;
            }
            return Ok(dst);
        }
        if let ExprKind::Variable(variable) = &object.kind {
            if let Some(source) = self.local(variable) {
                if matches!(&self.function.slots[source.0].ty, TaskSlotType::Value {ty,borrowed:false} if task::local_pg_type(ty))
                {
                    return self.pg_method(source, name, args, span, depth);
                }
            }
        }
        if matches!(&object.kind,ExprKind::Variable(module) if module=="http")
            && self.std_http
            && self.local_binding("http").is_none()
            && !self.signatures.contains_key("http")
        {
            if matches!(name, "get" | "post" | "request") {
                return self.outbound_http(name, args, span, depth);
            }
            let kind = match name {
                "text" => 0u32,
                "html" => 1,
                "empty" => 2,
                "redirect" => 3,
                _ => {
                    return Err(unsupported(
                        "this HTTP response constructor in a Task",
                        span,
                    ))
                }
            };
            let has_body = kind != 2;
            if (has_body && !(1..=2).contains(&args.len())) || (!has_body && args.len() > 1) {
                return Err(unsupported(
                    "HTTP response constructor argument count",
                    span,
                ));
            }
            let has_status = args.len() > usize::from(has_body);
            let status = if has_status {
                let slot = self.expression(&args[0], depth + 1)?;
                if self.function.slots[slot.0].ty != value_slot(IrType::Int) {
                    return Err(unsupported("HTTP response status type", span));
                }
                Some(slot)
            } else {
                None
            };
            let body = if has_body {
                let slot = self.expression(&args[usize::from(has_status)], depth + 1)?;
                if self.function.slots[slot.0].ty != value_slot(IrType::Str) {
                    return Err(unsupported("HTTP response body type", span));
                }
                // Body is the final argument. No later expression can change
                // its owner before HttpResponse consumes it. Limit this path
                // to functions with an emitted ordinary call; legacy lowering
                // and all protected/borrowed ownership paths stay unchanged.
                let direct = self.has_sync_calls
                    && !self.protected
                    && !self.in_finally_body
                    && self.finalies.is_empty()
                    && self.pending_primaries.is_empty()
                    && !self.nullable_views.contains_key(&slot)
                    && !self.nullable_views.values().any(|owner| *owner == slot);
                Some(if direct {
                    slot
                } else {
                    self.copy_or_move(slot)?
                })
            } else {
                None
            };
            let dst = self.slot(value_slot(IrType::Named("__ku_http_response".into())))?;
            self.emit(TaskOp::HttpResponse {
                dst,
                body,
                status,
                kind,
            })?;
            return Ok(dst);
        }
        if matches!(&object.kind, ExprKind::Variable(module) if module == "net")
            && name == "client"
            && self.std_net
            && self.local_binding("net").is_none()
            && !self.signatures.contains_key("net")
        {
            return self.blocking_net_connect(args, span, depth);
        }
        if matches!(&object.kind, ExprKind::Variable(module) if module == "bytes")
            && matches!(name, "from_str" | "from_array")
            && self.std_bytes
            && self.local_binding("bytes").is_none()
            && !self.signatures.contains_key("bytes")
        {
            if args.len() != 1 {
                return Err(unsupported(
                    "bytes construction with other than one argument",
                    span,
                ));
            }
            let source = self.expression(&args[0], depth + 1)?;
            let operation = if name == "from_str" {
                task::TaskBytesOperation::FromStr
            } else {
                task::TaskBytesOperation::FromArray
            };
            let result = self.bytes_operation(source, operation, None, span)?;
            if !matches!(&args[0].kind, ExprKind::Variable(_))
                && owned_value(&self.function.slots[source.0].ty)
            {
                self.emit(TaskOp::Drop { slot: source })?;
            }
            return Ok(result);
        }
        // Shared value methods dispatch on their materialized receiver type,
        // never on the method name alone. JSON accessors must not intercept
        // bytes.get(). A selected receiver is evaluated exactly once;
        // no fallback below may evaluate it again after this branch begins.
        if matches!(&object.kind, ExprKind::Variable(name) if self.local(name).is_some_and(|slot| matches!(&self.function.slots[slot.0].ty, TaskSlotType::Value {ty, ..} if (task::local_net_type(ty) || task::local_bytes_type(ty) || task::json_value_type(ty)) && !matches!(ty, IrType::Result(_)))))
            || matches!(name, "get" | "take" | "as_int" | "as_str")
        {
            let source = self.expression(object, depth + 1)?;
            let ty = &self.function.slots[source.0].ty;
            if matches!(ty, TaskSlotType::Value {ty, borrowed: false} if task::json_value_type(ty))
            {
                return self.json_method_expression(source, name, args, span, depth);
            }
            if matches!(ty, TaskSlotType::Value {ty, ..} if task::local_net_type(ty) && !matches!(ty, IrType::Result(_)))
            {
                return self.blocking_net_method(source, name, args, span, depth);
            }
            if matches!(ty, TaskSlotType::Value {ty, ..} if task::local_bytes_type(ty) && !matches!(ty, IrType::Result(_)))
            {
                let operation = match name {
                    "len" => task::TaskBytesOperation::Len,
                    "get" => task::TaskBytesOperation::Get,
                    "to_str" => task::TaskBytesOperation::ToStr,
                    "clone" => task::TaskBytesOperation::Clone,
                    _ => return Err(unsupported("this bytes method in a Task", span)),
                };
                let expected = usize::from(name == "get");
                if args.len() != expected {
                    return Err(unsupported("bytes method argument count", span));
                }
                let index = if let Some(argument) = args.first() {
                    Some(self.expression(argument, depth + 1)?)
                } else {
                    None
                };
                let result = self.bytes_operation(source, operation, index, span)?;
                if !matches!(&object.kind, ExprKind::Variable(_)) {
                    self.emit(TaskOp::Drop { slot: source })?;
                }
                return Ok(result);
            }
            return Err(unsupported("this typed method receiver in a Task", span));
        }
        if matches!(&object.kind, ExprKind::Variable(module) if module == "fs")
            && matches!(
                name,
                "write" | "try_write" | "read" | "try_read" | "exists" | "read_dir"
            )
            && self.std_fs
            && self.local_binding("fs").is_none()
            && !self.signatures.contains_key("fs")
        {
            return if name == "exists" {
                self.blocking_exists(args, span, depth)
            } else if matches!(name, "read" | "try_read" | "read_dir") {
                self.blocking_read(args, span, depth, name == "read_dir")
            } else {
                self.blocking_write(args, span, depth)
            };
        }
        if matches!(&object.kind, ExprKind::Variable(module) if module == "time")
            && self.std_time
            && self.local_binding("time").is_none()
            && !self.signatures.contains_key("time")
            && !self.sync_signatures.contains_key("time")
        {
            let method = match name {
                "is_leap" => Some(task::TaskTime::IsLeap),
                "days_in_month" => Some(task::TaskTime::DaysInMonth),
                "steady_millis" => Some(task::TaskTime::SteadyMillis),
                "now" => Some(task::TaskTime::Now),
                "instant" => Some(task::TaskTime::Instant),
                "from_unix" => Some(task::TaskTime::FromUnix),
                "from_millis" => Some(task::TaskTime::FromMillis),
                "unix" if args.is_empty() => Some(task::TaskTime::UnixNow),
                "millis" if args.is_empty() => Some(task::TaskTime::Now),
                "unix" => Some(task::TaskTime::Unix),
                "millis" => Some(task::TaskTime::Millis),
                "elapsed" => Some(task::TaskTime::Elapsed),
                "compare" => Some(task::TaskTime::Compare),
                _ => None,
            };
            if let Some(method) = method {
                return self.time_scalar_call(method, args, span, depth);
            }
        }
        if matches!(&object.kind, ExprKind::Variable(module) if module == "time")
            && name == "sleep"
            && self.std_time
            && self.local_binding("time").is_none()
            && !self.signatures.contains_key("time")
        {
            if self.in_finally_body {
                return Err(unsupported(
                    "time.sleep inside a native Task finally body",
                    span,
                ));
            }
            if args.len() != 1 {
                return Err(unsupported("time.sleep with other than one argument", span));
            }
            let source = self.expression(&args[0], depth + 1)?;
            if self.function.slots[source.0].ty != value_slot(IrType::Int) {
                return Err(unsupported(
                    "time.sleep arguments other than integer milliseconds",
                    args[0].span,
                ));
            }
            let millis = self.copy_or_move(source)?;
            let destination = self.slot(value_slot(IrType::Result(Box::new(IrType::Null))))?;
            let poll = self.state(TaskTerminator::Terminate)?;
            let ready = self.state(TaskTerminator::Terminate)?;
            let cleanup = self.cleanup_state()?;
            self.terminate(TaskTerminator::Jump { target: poll })?;
            self.function.states[poll.0].terminator = TaskTerminator::Timer {
                millis,
                dst: destination,
                ready,
                cleanup,
            };
            self.current = Some(ready);
            return Ok(destination);
        }
        if name == "try_get" {
            return match (self.is_array_namespace(object), args) {
                (true, [array, index]) => self.array_try_get_expression(array, index, span, depth),
                (false, [index]) => self.array_try_get_expression(object, index, span, depth),
                (true, _) => Err(unsupported(
                    "array.try_get without an array and one index",
                    span,
                )),
                (false, _) => Err(unsupported(
                    "try_get with other than one index argument",
                    span,
                )),
            };
        }
        if args.is_empty() && matches!(name, "len" | "byte_len" | "is_empty" | "clone") {
            return self.string_or_callable_method_expression(object, name, span, depth);
        }
        self.indirect_call(callee, args, span, depth)
    }

    fn pg_method(
        &mut self,
        source: SlotId,
        name: &str,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        let capture = matches!(&self.function.slots[source.0].ty, TaskSlotType::Value {ty,..} if task::pg_capture_type(ty));
        if capture {
            let is_typed = name == "query_one_typed";
            if !(name == "query" || is_typed)
                || args.len() != if is_typed { 4 } else { 2 }
                || self.in_finally_body
            {
                return Err(unsupported(
                    "PostgreSQL query/sql/params/schema signature outside finally",
                    span,
                ));
            }
            let sql = self.expression(&args[0], depth + 1)?;
            let params_type = IrType::Array(Box::new(if is_typed {
                IrType::Named("__ku_value".into())
            } else {
                IrType::Str
            }));
            let params = self.direct_argument_expression(
                &args[1],
                &value_slot(params_type.clone()),
                depth + 1,
            )?;
            let typed = if is_typed {
                let strings = value_slot(IrType::Array(Box::new(IrType::Str)));
                let a = self.direct_argument_expression(&args[2], &strings, depth + 1)?;
                let b = self.direct_argument_expression(&args[3], &strings, depth + 1)?;
                if self.function.slots[a.0].ty != strings || self.function.slots[b.0].ty != strings
                {
                    return Err(unsupported(
                        "PostgreSQL typed schema requires string arrays",
                        span,
                    ));
                }
                Some((a, b))
            } else {
                None
            };
            if self.function.slots[sql.0].ty != value_slot(IrType::Str)
                || self.function.slots[params.0].ty != value_slot(params_type)
            {
                return Err(unsupported(
                    "PostgreSQL query requires SQL and matching parameter array",
                    span,
                ));
            }
            let dst = self.slot(value_slot(IrType::Result(Box::new(IrType::Named(
                "__ku_pg_result".into(),
            )))))?;
            let poll = self.state(TaskTerminator::Terminate)?;
            let ready = self.state(TaskTerminator::Terminate)?;
            let cleanup = self.cleanup_state()?;
            self.terminate(TaskTerminator::Jump { target: poll })?;
            self.function.states[poll.0].terminator = TaskTerminator::PgQuery {
                client: source,
                sql,
                params,
                typed,
                dst,
                ready,
                cleanup,
            };
            self.current = Some(ready);
            if !matches!(args[0].kind, ExprKind::Variable(_)) {
                self.emit(TaskOp::Drop { slot: sql })?;
            }
            if !matches!(args[1].kind, ExprKind::Variable(_)) {
                self.emit(TaskOp::Drop { slot: params })?;
            }
            if let Some((a, b)) = typed {
                if !matches!(args[2].kind, ExprKind::Variable(_)) {
                    self.emit(TaskOp::Drop { slot: a })?;
                }
                if !matches!(args[3].kind, ExprKind::Variable(_)) {
                    self.emit(TaskOp::Drop { slot: b })?;
                }
            }
            return Ok(dst);
        }
        let (operation, result) = match name {
            "rows" => (task::TaskPgResultOperation::Rows, IrType::Int),
            "cols" => (task::TaskPgResultOperation::Cols, IrType::Int),
            "value" => (
                task::TaskPgResultOperation::Value,
                IrType::Result(Box::new(IrType::Str)),
            ),
            "value_int" => (
                task::TaskPgResultOperation::ValueInt,
                IrType::Result(Box::new(IrType::Int)),
            ),
            "value_bool" => (
                task::TaskPgResultOperation::ValueBool,
                IrType::Result(Box::new(IrType::Bool)),
            ),
            "is_null" => (
                task::TaskPgResultOperation::IsNull,
                IrType::Result(Box::new(IrType::Bool)),
            ),
            _ => return Err(unsupported("this PostgreSQL result method", span)),
        };
        let indexed = !matches!(
            operation,
            task::TaskPgResultOperation::Rows | task::TaskPgResultOperation::Cols
        );
        if args.len() != if indexed { 2 } else { 0 } {
            return Err(unsupported("PostgreSQL result method argument count", span));
        }
        let row = if indexed {
            Some(self.expression(&args[0], depth + 1)?)
        } else {
            None
        };
        let col = if indexed {
            Some(self.expression(&args[1], depth + 1)?)
        } else {
            None
        };
        let dst = self.slot(value_slot(result))?;
        self.emit(TaskOp::PgResult {
            dst,
            source,
            row,
            col,
            operation,
        })?;
        Ok(dst)
    }

    fn json_materialized_fields(
        &mut self,
        fields: &[(String, Expr)],
        span: Span,
        depth: usize,
    ) -> KuResult<Vec<(String, SlotId)>> {
        if fields.len() > 64 {
            return Err(unsupported("more than 64 JSON object fields", span));
        }
        self.budget.analysis(fields.len(), span)?;
        let mut values = Vec::with_capacity(fields.len());
        for (key, expression) in fields {
            self.budget.text(key.len(), expression.span)?;
            let source = self.expression(expression, depth + 1)?;
            if !matches!(&self.function.slots[source.0].ty,TaskSlotType::Value {ty,borrowed:false}
                if matches!(ty,IrType::Int|IrType::Bool|IrType::Null|IrType::Str) || task::nullable_leaf(ty) || task::json_value_type(ty))
            {
                return Err(unsupported(
                    "Task JSON field other than scalar or JSON value",
                    expression.span,
                ));
            }
            let value = self.copy_or_move(source)?;
            values.push((key.clone(), value));
        }
        Ok(values)
    }

    fn json_object_expression(
        &mut self,
        fields: &[(String, Expr)],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        let fields = self.json_materialized_fields(fields, span, depth)?;
        let dst = self.slot(value_slot(IrType::Named("__ku_value".into())))?;
        self.emit(TaskOp::JsonObject { dst, fields })?;
        Ok(dst)
    }

    fn index_expression(
        &mut self,
        target: &Expr,
        index: &Expr,
        span: Span,
        depth: usize,
        optional: bool,
    ) -> KuResult<SlotId> {
        if let ExprKind::Field {
            target: request,
            name: map,
        } = &target.kind
        {
            if matches!(map.as_str(), "params" | "query" | "headers") {
                let request = self.expression(request, depth + 2)?;
                let key = self.expression(index, depth + 1)?;
                if !matches!(&self.function.slots[request.0].ty,TaskSlotType::Value{ty,..} if task::http_request_type(ty) || task::http_response_type(ty) && map=="headers")
                    || self.function.slots[key.0].ty != value_slot(IrType::Str)
                {
                    return Err(unsupported("this request map index", span));
                }
                let dst = self.slot(value_slot(IrType::Str))?;
                self.emit(TaskOp::HttpMapGet {
                    dst,
                    request,
                    key,
                    map: map.clone(),
                })?;
                if !matches!(&index.kind, ExprKind::Variable(_)) {
                    self.emit(TaskOp::Drop { slot: key })?;
                }
                return Ok(dst);
            }
        }
        if !optional && matches!(target.kind, ExprKind::Index { .. }) {
            if let Some(slot) = self.nested_index_read(target, index, span, depth)? {
                return Ok(slot);
            }
        }
        let source = self.expression(target, depth + 1)?;
        if !optional
            && matches!(&self.function.slots[source.0].ty,TaskSlotType::Value{ty,..}
                if task::flat_array(ty) || (task::local_map_array(ty)
                  && matches!(ty, IrType::Array(item) if matches!(item.as_ref(),IrType::Nullable(_)))))
        {
            return self.array_read_slot(target, source, index, span, depth, false);
        }
        if !optional && matches!(target.kind, ExprKind::Variable(_)) {
            if let Some(slot) = self.map_object_index(source, target, index, span, depth)? {
                return Ok(slot);
            }
        }
        self.json_read_materialized(
            source,
            !matches!(&target.kind, ExprKind::Variable(_)),
            index,
            span,
            depth,
            optional,
        )
    }

    fn json_read_materialized(
        &mut self,
        source: SlotId,
        temporary: bool,
        key: &Expr,
        span: Span,
        depth: usize,
        optional: bool,
    ) -> KuResult<SlotId> {
        if !matches!(&self.function.slots[source.0].ty,TaskSlotType::Value{ty,borrowed:false} if task::json_value_type(ty))
        {
            return Err(unsupported("JSON index requires an owned JSON value", span));
        }
        let key_slot = self.expression(key, depth + 1)?;
        if self.function.slots[key_slot.0].ty != value_slot(IrType::Str) {
            return Err(unsupported("Task JSON object key other than str", span));
        }
        let (ty, operation) = if !optional && self.object_origins.contains_key(&source) {
            (
                self.object_projection_type(source, key, span)?,
                task::TaskJsonOperation::RequiredGet,
            )
        } else {
            (
                IrType::Result(Box::new(IrType::Named("__ku_value".into()))),
                task::TaskJsonOperation::Get,
            )
        };
        let dst = self.slot(value_slot(ty))?;
        self.emit(TaskOp::JsonValue {
            dst,
            source,
            key: Some(key_slot),
            operation,
        })?;
        if !matches!(&key.kind, ExprKind::Variable(_)) {
            self.emit(TaskOp::Drop { slot: key_slot })?;
        }
        if temporary {
            self.emit(TaskOp::Drop { slot: source })?;
        }
        Ok(dst)
    }

    fn json_method_expression(
        &mut self,
        source: SlotId,
        name: &str,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        let expected = usize::from(name == "take");
        if args.len() != expected {
            return Err(unsupported("JSON method argument count", span));
        }
        if !matches!(&self.function.slots[source.0].ty,TaskSlotType::Value{ty,borrowed:false} if task::json_value_type(ty))
        {
            return Err(unsupported(
                "JSON method requires an owned JSON value",
                span,
            ));
        }
        // These existing methods consume the receiver. Freeze it before any
        // argument evaluation, exactly once; no implicit deep clone is added.
        let source = self.copy_or_move(source)?;
        let (operation, result) = match name {
            "take" => (
                task::TaskJsonOperation::Take,
                IrType::Named("__ku_value".into()),
            ),
            "as_int" => (task::TaskJsonOperation::AsInt, IrType::Int),
            "as_str" => (task::TaskJsonOperation::AsStr, IrType::Str),
            _ => return Err(unsupported("this JSON method", span)),
        };
        let key = if let Some(argument) = args.first() {
            let key = self.expression(argument, depth + 1)?;
            if self.function.slots[key.0].ty != value_slot(IrType::Str) {
                return Err(unsupported("JSON take requires a string key", span));
            }
            Some(key)
        } else {
            None
        };
        let dst = self.slot(value_slot(IrType::Result(Box::new(result))))?;
        self.emit(TaskOp::JsonValue {
            dst,
            source,
            key,
            operation,
        })?;
        if let (Some(argument), Some(key)) = (args.first(), key) {
            if !matches!(&argument.kind, ExprKind::Variable(_)) {
                self.emit(TaskOp::Drop { slot: key })?;
            }
        }
        Ok(dst)
    }

    #[inline(never)]
    fn object_default(
        &mut self,
        input: &Expr,
        key: &Expr,
        default: &Expr,
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        let source = self.expression(input, depth + 1)?;
        if !matches!(&self.function.slots[source.0].ty,TaskSlotType::Value{ty,borrowed:false} if task::json_value_type(ty))
        {
            return Err(unsupported(
                "get_or requires an object in a Task",
                input.span,
            ));
        }
        // A mutable receiver could otherwise be replaced between evaluation
        // and lookup. There is no general-purpose implicit object copy.
        if matches!(input.kind, ExprKind::Variable(_))
            && (!self.pure_array_index(key)? || !self.pure_array_index(default)?)
        {
            return Err(unsupported(
                "evaluate key and default before the Task object lookup",
                span,
            ));
        }
        let name = self.expression(key, depth + 1)?;
        if self.function.slots[name.0].ty != value_slot(IrType::Str) {
            return Err(unsupported("get_or requires a string key", key.span));
        }
        let old = self.expression(default, depth + 1)?;
        let fallback = self.copy_or_move(old)?;
        if !matches!(&self.function.slots[fallback.0].ty,TaskSlotType::Value{ty,borrowed:false} if task::json_scalar(ty))
        {
            return Err(unsupported(
                "get_or requires a scalar default in a Task",
                default.span,
            ));
        }
        let dst = self.slot(value_slot(IrType::Named("__ku_value".into())))?;
        self.emit(TaskOp::JsonValue {
            dst,
            source,
            key: Some(name),
            operation: task::TaskJsonOperation::GetOr(fallback),
        })?;
        if owned_value(&self.function.slots[fallback.0].ty) {
            self.emit(TaskOp::Drop { slot: fallback })?;
        }
        if !matches!(key.kind, ExprKind::Variable(_)) {
            self.emit(TaskOp::Drop { slot: name })?;
        }
        if !matches!(input.kind, ExprKind::Variable(_)) {
            self.emit(TaskOp::Drop { slot: source })?;
        }
        Ok(dst)
    }

    fn json_encode_literal(&mut self, args: &[Expr], span: Span, depth: usize) -> KuResult<SlotId> {
        let [argument] = args else {
            return Err(unsupported("json.encode argument count", span));
        };
        if let ExprKind::ObjectLiteral { fields } = &argument.kind {
            let fields = self.json_materialized_fields(fields, span, depth)?;
            if fields.iter().all(|(_,slot)|matches!(&self.function.slots[slot.0].ty,TaskSlotType::Value{ty,..} if !task::json_value_type(ty))) {
                // Keep the existing scalar literal encoder. Sources were
                // evaluated in source order before sorting the output keys.
                let mut canonical=std::collections::BTreeMap::new();
                let mut owners=Vec::new();
                for (key,slot) in fields {
                    if canonical.insert(key,slot).is_some(){return Err(unsupported("duplicate field in a JSON scalar literal",span));}
                    if owned_value(&self.function.slots[slot.0].ty){owners.push(slot);}
                }
                let dst=self.slot(value_slot(IrType::Result(Box::new(IrType::Str))))?;
                self.emit(TaskOp::JsonEncodeObject{dst,fields:canonical.into_iter().collect()})?;
                for slot in owners.into_iter().rev(){self.emit(TaskOp::Drop{slot})?;}
                return Ok(dst);
            }
            let source = self.slot(value_slot(IrType::Named("__ku_value".into())))?;
            self.emit(TaskOp::JsonObject {
                dst: source,
                fields,
            })?;
            let dst = self.slot(value_slot(IrType::Result(Box::new(IrType::Str))))?;
            self.emit(TaskOp::JsonValue {
                dst,
                source,
                key: None,
                operation: task::TaskJsonOperation::Encode,
            })?;
            self.emit(TaskOp::Drop { slot: source })?;
            return Ok(dst);
        }
        let source = self.expression(argument, depth + 1)?;
        if !matches!(&self.function.slots[source.0].ty,TaskSlotType::Value{ty,borrowed:false} if task::json_value_type(ty) || task::json_scalar(ty))
        {
            return Err(unsupported(
                "Task JSON encoding requires a JSON value, scalar or scalar object literal",
                span,
            ));
        }
        let dst = self.slot(value_slot(IrType::Result(Box::new(IrType::Str))))?;
        self.emit(TaskOp::JsonValue {
            dst,
            source,
            key: None,
            operation: task::TaskJsonOperation::Encode,
        })?;
        if !matches!(&argument.kind, ExprKind::Variable(_)) {
            self.emit(TaskOp::Drop { slot: source })?;
        }
        Ok(dst)
    }

    // Calls carry signatures, argument vectors and ownership temporaries. Do
    // not reserve that storage on every recursive Unary/Binary expression.
    #[inline(never)]
    fn call_expression(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        if let ExprKind::Field {
            target: object,
            name,
        } = &callee.kind
        {
            return self.field_call_expression(object, name, callee, args, span, depth);
        }
        let ExprKind::Variable(name) = &callee.kind else {
            if let Some(closure) = self.factory_closure(callee, depth + 1)? {
                return self.call_temporary_closure(closure, args, span, depth);
            }
            return self.indirect_call(callee, args, span, depth);
        };
        if let Some(LocalBinding::Closure(closure)) = self.local_binding(name) {
            let closure = closure.clone();
            return self.call_lexical_closure(closure, args, span, depth);
        }
        if let Some(local) = self.local(name) {
            if matches!(
                self.function.slots[local.0].ty,
                TaskSlotType::Callable { .. }
            ) {
                return self.indirect_call(callee, args, span, depth);
            }
            return Err(unsupported("a call through a local value", span));
        }
        if let Some((declaration, body)) = self.constructors.get(name.as_str()).copied() {
            if matches!(body.kind, ExprKind::Function { .. }) {
                return Err(unsupported(
                    "a Task factory closure escaping its lexical binding",
                    span,
                ));
            }
            return self.call_object_constructor(declaration, body, args, span, depth);
        }
        if !self.signatures.contains_key(name) {
            if let Some(signature) = self.sync_signatures.get(name).cloned() {
                return self.call_synchronous(name, &signature, args, span, depth);
            }
        }
        // The ordinary checker resolves declared functions before
        // builtin fallback. Native lowering must preserve that choice.
        let declared_function = self.signatures.contains_key(name);
        if !declared_function && name == "ok" {
            return self.ok_expression(args, span, depth);
        }
        if !declared_function && name == "str" {
            return self.primitive_string_expression(args, span, depth);
        }
        if !declared_function && (name == "println" || name == "print") {
            if args.len() != 1 {
                return Err(unsupported("print with other than one argument", span));
            }
            let value = self.expression(&args[0], depth + 1)?;
            self.emit(TaskOp::Print {
                value,
                newline: name == "println",
            })?;
            self.end_nullable_view(value)?;
            if !matches!(&args[0].kind, ExprKind::Variable(_))
                && owned_value(&self.function.slots[value.0].ty)
            {
                self.emit(TaskOp::Drop { slot: value })?;
            }
            return self.constant(TaskConstant::Null, IrType::Null);
        }
        if self.in_finally_body {
            return Err(unsupported(
                "starting a Task inside a native Task finally body",
                span,
            ));
        }
        let signature = self.signatures.get(name).ok_or_else(|| {
            unsupported("a call other than a known top-level async function", span)
        })?;
        let work = signature
            .parameters
            .iter()
            .try_fold(1usize, |work, parameter| {
                work.checked_add(match parameter {
                    TaskSlotType::Callable { parameters, .. } => parameters.len() + 1,
                    _ => 1,
                })
            })
            .ok_or_else(|| unsupported("signature work beyond the Task analysis budget", span))?;
        self.budget.analysis(work, span)?;
        let signature = signature.clone();
        if args.len() != signature.parameters.len() || args.len() > 64 {
            return Err(unsupported("mismatched async call arguments", span));
        }
        let mut arguments = Vec::new();
        for (argument, expected) in args.iter().zip(&signature.parameters) {
            let source = self.direct_argument_expression(argument, expected, depth + 1)?;
            if !self.nullable_argument_matches(source, expected) {
                return Err(unsupported(
                    "mismatched async argument types",
                    argument.span,
                ));
            }
            // Snapshot each argument before evaluating the next one,
            // including when that later expression itself awaits.
            arguments.push(self.copy_or_move(source)?);
        }
        let destination = self.slot(TaskSlotType::Task {
            result: signature.result,
        })?;
        self.emit(TaskOp::Start {
            dst: destination,
            function: signature.id,
            arguments,
        })?;
        Ok(destination)
    }

    #[inline(never)]
    fn call_synchronous(
        &mut self,
        name: &str,
        signature: &SyncSignature,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        if signature.parameters.len() > 64
            || signature.parameters.len() != args.len()
            || signature.parameters.len() != signature.modes.len()
            || !signature
                .parameters
                .iter()
                .zip(&signature.modes)
                .all(|(ty, mode)| {
                    task::sync_call_mode(ty, *mode)
                        || (*ty == IrType::Str && *mode == ParamMode::View)
                })
            || !signature.parameters.iter().all(task::sync_call_value_type)
            || !task::sync_call_result_type(&signature.result)
        {
            return Err(unsupported(&format!("synchronous helper `{name}` with this signature; native Task calls require owned scalars or read-only scalar views and scalar/Result output"), span));
        }
        self.budget.analysis(args.len() + 1, span)?;
        self.budget.text(name.len(), span)?;
        let mut arguments = Vec::with_capacity(args.len());
        // Argument expressions run exactly once, left to right, before the C
        // call. A list of plain reads/literals cannot replace an earlier
        // operand, so SyncCall can consume its actual owned slots directly.
        // Other lists keep snapshots before evaluating later side effects.
        self.budget.analysis(args.len(), span)?;
        let direct_arguments = args.iter().all(|argument| {
            matches!(
                &argument.kind,
                ExprKind::Variable(_)
                    | ExprKind::Literal(
                        Literal::Int(_) | Literal::Bool(_) | Literal::Null | Literal::String(_)
                    )
            )
        });
        let mut string_views = 0u64;
        for (i, (argument, expected)) in args.iter().zip(&signature.parameters).enumerate() {
            let string_view = *expected == IrType::Str && signature.modes[i] == ParamMode::View;
            let expected = value_slot(expected.clone());
            let value = self.direct_argument_expression(argument, &expected, depth + 1)?;
            if !self.nullable_argument_matches(value, &expected) {
                return Err(unsupported(
                    &format!("argument type for synchronous helper `{name}`"),
                    argument.span,
                ));
            }
            let direct = direct_arguments
                && self.function.slots[value.0].ty == expected
                && !self.nullable_views.contains_key(&value)
                && !self.nullable_views.values().any(|owner| *owner == value);
            if string_view {
                // The pointer is created only at the call instruction. Reject
                // an unstable place rather than taking a hidden deep copy or
                // retaining a pointer through evaluation of another argument.
                if !direct {
                    return Err(unsupported("store arguments in local variables before borrowing a string in a synchronous Task helper", argument.span));
                }
                string_views |= 1u64 << i;
            }
            arguments.push(if direct {
                value
            } else {
                self.copy_or_move(value)?
            });
        }
        let dst = self.slot(value_slot(if signature.result == IrType::Void {
            IrType::Null
        } else {
            signature.result.clone()
        }))?;
        self.emit(TaskOp::SyncCall {
            dst,
            callsite: span,
            function: signature.function,
            name: name.to_owned(),
            parameters: signature.parameters.clone(),
            result: signature.result.clone(),
            arguments,
            string_views,
        })?;
        self.has_sync_calls = true;
        Ok(dst)
    }

    #[inline(never)]
    fn constructor_inputs(
        &mut self,
        declaration: &FnDecl,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<LocalScope<'a>> {
        if self.in_finally_body || declaration.params.len() != args.len() {
            return Err(unsupported("this call to a Task constructor", span));
        }
        let mut locals = LocalScope::default();
        // Snapshot each argument before evaluating the next one, including
        // arguments with await. Do not resolve parameter names in the caller.
        for (parameter, argument) in declaration.params.iter().zip(args) {
            let expected = value_slot(value_type(
                parameter
                    .ty
                    .as_ref()
                    .expect("checked constructor parameter"),
                parameter.span,
                self.layouts,
            )?);
            let value = self.direct_argument_expression(argument, &expected, depth + 1)?;
            if !self.nullable_argument_matches(value, &expected) {
                return Err(unsupported(
                    "this Task constructor argument type",
                    argument.span,
                ));
            }
            let snapshot = self.copy_or_move(value)?;
            self.stable_slots[snapshot.0] = true;
            if locals.insert(parameter.name.clone(), snapshot).is_some() {
                return Err(unsupported(
                    "duplicate Task constructor parameter",
                    parameter.span,
                ));
            }
        }
        Ok(locals)
    }

    #[inline(never)]
    fn call_object_constructor(
        &mut self,
        declaration: &FnDecl,
        body: &Expr,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        let locals = self.constructor_inputs(declaration, args, span, depth)?;
        // The admitted body refers only to its own parameters and literals.
        // The existing object operation takes field owners and cleans up on
        // allocation refusal. Any unused owned argument still belongs here.
        self.locals.push(locals);
        let result = self.expression(body, depth + 1);
        let locals = self.locals.pop().expect("object constructor scope");
        let result = result?;
        for parameter in declaration.params.iter().rev() {
            let Some(LocalBinding::Slot(slot)) = locals.get(&parameter.name) else {
                unreachable!("object constructor parameter slot");
            };
            if owned_value(&self.function.slots[slot.0].ty) {
                self.emit(TaskOp::DropIfInit { slot: *slot })?;
            }
        }
        Ok(result)
    }

    // Existing builtin dispatch only, after normal checker/name resolution.
    // Keep this construction out of the recursive expression stack frame.
    #[inline(never)]
    fn primitive_string_expression(
        &mut self,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        if args.len() != 1 {
            return Err(unsupported("str with other than one argument", span));
        }
        let source = self.expression(&args[0], depth + 1)?;
        if !matches!(
            &self.function.slots[source.0].ty,
            TaskSlotType::Value {
                ty: IrType::Int | IrType::Bool | IrType::Null | IrType::Str,
                borrowed: _
            }
        ) {
            return Err(unsupported("str on this native Task value", args[0].span));
        }
        let dst = self.slot(value_slot(IrType::Str))?;
        self.emit(TaskOp::PrimitiveString { dst, src: source })?;
        self.end_nullable_view(source)?;
        if !matches!(&args[0].kind, ExprKind::Variable(_))
            && owned_value(&self.function.slots[source.0].ty)
        {
            self.emit(TaskOp::Drop { slot: source })?;
        }
        Ok(dst)
    }

    // Result payload type construction stays outside recursive ordinary-call
    // frames, including when the payload is a flat array.
    #[inline(never)]
    fn ok_expression(&mut self, args: &[Expr], span: Span, depth: usize) -> KuResult<SlotId> {
        if args.len() != 1 {
            return Err(unsupported("ok with other than one argument", span));
        }
        let expected = match &self.function.result {
            IrType::Result(inner) => Some(value_slot(*inner.clone())),
            _ => None,
        };
        let mut source = match &expected {
            Some(slot @ TaskSlotType::Value { ty, .. })
                if task::array_layers(ty) >= 2 && matches!(&args[0].kind, ExprKind::Array(_)) =>
            {
                self.direct_argument_expression(&args[0], slot, depth + 1)?
            }
            _ => self.expression(&args[0], depth + 1)?,
        };
        if let Some(expected) = expected {
            source = self.nullable_coerce(source, &expected)?;
        }
        if self.nullable_views.contains_key(&source) {
            source = self.copy_or_move(source)?;
        }
        let TaskSlotType::Value { ty, .. } = &self.function.slots[source.0].ty else {
            return Err(unsupported("Task payloads inside Result", span));
        };
        if !matches!(
            ty,
            IrType::Float | IrType::Int | IrType::Bool | IrType::Null | IrType::Str
        ) && !task::nullable_leaf(ty)
            && !task::frame_array(ty)
            && !task::http_response_type(ty)
            && !task::record_type(ty)
            && task::enum_name(ty).is_none()
        {
            return Err(unsupported(&format!("Result payload {ty}"), span));
        }
        let destination = self.slot(value_slot(IrType::Result(Box::new(ty.clone()))))?;
        self.emit(TaskOp::WrapOk {
            dst: destination,
            src: source,
        })?;
        Ok(destination)
    }

    // Expected array element construction stays outside recursive ordinary
    // call frames. Match the ordinary expression entrance's budget exactly.
    #[inline(never)]
    fn direct_argument_expression(
        &mut self,
        argument: &Expr,
        expected: &TaskSlotType,
        depth: usize,
    ) -> KuResult<SlotId> {
        if let (
            ExprKind::Array(elements),
            TaskSlotType::Value {
                ty: IrType::Array(inner),
                borrowed: false,
            },
        ) = (&argument.kind, expected)
        {
            self.budget.expression(depth, argument.span)?;
            return self.array_expression(
                elements,
                Some(inner.as_ref().clone()),
                argument.span,
                depth,
            );
        }
        let value = self.expression(argument, depth)?;
        self.nullable_coerce(value, expected)
    }

    fn bytes_operation(
        &mut self,
        src: SlotId,
        operation: task::TaskBytesOperation,
        index: Option<SlotId>,
        span: Span,
    ) -> KuResult<SlotId> {
        use task::TaskBytesOperation as B;
        let bytes = IrType::Named("__ku_bytes".into());
        let (source, destination) = match operation {
            B::FromStr => (IrType::Str, IrType::Result(Box::new(bytes))),
            B::FromArray => (
                IrType::Array(Box::new(IrType::Int)),
                IrType::Result(Box::new(bytes)),
            ),
            B::Clone => (bytes.clone(), bytes),
            B::Len => (bytes, IrType::Int),
            B::Get => (bytes, IrType::Result(Box::new(IrType::Int))),
            B::ToStr => (bytes, IrType::Result(Box::new(IrType::Str))),
        };
        if self.function.slots[src.0].ty != value_slot(source)
            || index.is_some_and(|slot| self.function.slots[slot.0].ty != value_slot(IrType::Int))
        {
            return Err(unsupported("invalid Task bytes argument", span));
        }
        let dst = self.slot(value_slot(destination))?;
        self.emit(TaskOp::Bytes {
            operation,
            dst,
            src,
            index,
        })?;
        Ok(dst)
    }

    fn blocking_net_connect(
        &mut self,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        if self.in_finally_body {
            return Err(unsupported("net.client in a Task finally body", span));
        }
        let [argument] = args else {
            return Err(unsupported("net.client argument count", span));
        };
        self.budget.expression(depth + 1, argument.span)?;
        let ExprKind::ObjectLiteral { fields } = &argument.kind else {
            return Err(unsupported(
                "net.client without an inline configuration object",
                span,
            ));
        };
        if fields.len() > 9 {
            return Err(unsupported("net.client configuration field count", span));
        }
        const FIELDS: [&str; 9] = [
            "host",
            "port",
            "connect_timeout_ms",
            "read_timeout_ms",
            "write_timeout_ms",
            "max_read_bytes",
            "tls",
            "tls_server_name",
            "tls_ca_pem",
        ];
        let mut inputs = [None; 9];
        let mut seen = 0u16;
        for (name, value) in fields {
            let Some(index) = FIELDS.iter().position(|field| field == name) else {
                return Err(unsupported("unknown net.client config field", value.span));
            };
            if seen & (1u16 << index) != 0 {
                return Err(unsupported("duplicate net.client config field", value.span));
            }
            seen |= 1u16 << index;
            // The default is false; preserve the existing plain-TCP artifact
            // without pulling in the optional native TLS pack for a literal false.
            if index == 6 && matches!(&value.kind, ExprKind::Literal(Literal::Bool(false))) {
                continue;
            }
            let source = self.expression(value, depth + 2)?;
            let expected = match index {
                0 | 7 | 8 => IrType::Str,
                6 => IrType::Bool,
                _ => IrType::Int,
            };
            if self.function.slots[source.0].ty != value_slot(expected) {
                return Err(unsupported("net.client config field type", value.span));
            }
            inputs[index] = Some(self.copy_or_move(source)?);
        }
        if inputs[0].is_none() || inputs[1].is_none() {
            return Err(unsupported("net.client without host or port", span));
        }
        let dst = self.net_terminator(
            task::TaskNetOperation::Connect,
            inputs,
            IrType::Result(Box::new(IrType::Named("__ku_net_client".into()))),
        )?;
        for source in inputs.into_iter().flatten() {
            self.emit(TaskOp::Drop { slot: source })?;
        }
        Ok(dst)
    }

    fn blocking_net_method(
        &mut self,
        client: SlotId,
        name: &str,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        if self.in_finally_body {
            return Err(unsupported("network wait in a Task finally body", span));
        }
        let mut inputs = [None; 9];
        inputs[0] = Some(client);
        let operation = match name {
            "read" => task::TaskNetOperation::Read,
            "write" => task::TaskNetOperation::Write,
            "close" => task::TaskNetOperation::Close,
            _ => return Err(unsupported("this net method in a Task", span)),
        };
        let count = usize::from(!matches!(operation, task::TaskNetOperation::Close));
        if args.len() != count {
            return Err(unsupported("net method argument count", span));
        }
        if let Some(argument) = args.first() {
            let source = self.expression(argument, depth + 1)?;
            let expected = if name == "read" {
                IrType::Int
            } else {
                IrType::Named("__ku_bytes".into())
            };
            if self.function.slots[source.0].ty != value_slot(expected) {
                return Err(unsupported("net method argument type", span));
            }
            inputs[1] = Some(source);
        }
        let ty = match operation {
            task::TaskNetOperation::Read => {
                IrType::Result(Box::new(IrType::Named("__ku_bytes".into())))
            }
            task::TaskNetOperation::Write => IrType::Result(Box::new(IrType::Null)),
            _ => IrType::Null,
        };
        let dst = self.net_terminator(operation, inputs, ty)?;
        if let Some(source) = inputs[1] {
            if !matches!(&args[0].kind, ExprKind::Variable(_))
                && owned_value(&self.function.slots[source.0].ty)
            {
                self.emit(TaskOp::Drop { slot: source })?;
            }
        }
        Ok(dst)
    }

    fn outbound_http(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        if self.in_finally_body {
            return Err(unsupported("HTTP wait in a Task finally body", span));
        }
        let mut inputs = [None; 9];
        let operation = match name {
            "get" => task::TaskNetOperation::HttpGet,
            "post" => task::TaskNetOperation::HttpPost,
            _ => task::TaskNetOperation::HttpRequest,
        };
        if name != "request" {
            if args.len() != if name == "post" { 2 } else { 1 } {
                return Err(unsupported("HTTP client argument count", span));
            }
            for (i, arg) in args.iter().enumerate() {
                let value = self.expression(arg, depth + 1)?;
                if self.function.slots[value.0].ty != value_slot(IrType::Str) {
                    return Err(unsupported("HTTP client requires str arguments", arg.span));
                }
                inputs[i] = Some(self.copy_or_move(value)?);
            }
        } else {
            let [argument] = args else {
                return Err(unsupported("http.request argument count", span));
            };
            let inline_fields = match &argument.kind {
                ExprKind::ObjectLiteral { fields }
                    if fields.iter().all(|(name, value)| {
                        if name == "headers" {
                            return matches!(
                                value.kind,
                                ExprKind::ObjectLiteral { .. } | ExprKind::Literal(Literal::Null)
                            );
                        }
                        // Nullable locals use the tagged object representation.
                        !matches!(&value.kind, ExprKind::Variable(name)
                            if self.local(name).is_some_and(|slot|
                                matches!(&self.function.slots[slot.0].ty,
                                    TaskSlotType::Value { ty: IrType::Nullable(_), .. })))
                    }) =>
                {
                    fields
                }
                _ => return self.outbound_http_object(argument, depth),
            };
            // Decide before lowering any fields so they are still evaluated
            // once, in source order. The object form retains projected nulls
            // for the existing runtime default and validation rules.
            for (name, value) in inline_fields {
                if matches!(
                    name.as_str(),
                    "method" | "body" | "timeout_ms" | "max_body_bytes"
                ) && self.is_nullable_local_record_field(value)
                {
                    return self.outbound_http_object(argument, depth);
                }
            }
            let names = [
                "url",
                "body",
                "method",
                "timeout_ms",
                "max_body_bytes",
                "headers",
            ];
            let mut seen = 0u16;
            for (name, value) in inline_fields {
                let Some(index) = names.iter().position(|n| n == name) else {
                    return Err(unsupported("unknown HTTP request field", value.span));
                };
                if seen & (1 << index) != 0 {
                    return Err(unsupported("duplicate HTTP request field", value.span));
                }
                seen |= 1 << index;
                if index != 0
                    && index != 5
                    && matches!(&value.kind, ExprKind::Literal(Literal::Null))
                {
                    continue;
                }
                if index == 5 {
                    if matches!(&value.kind, ExprKind::Literal(Literal::Null)) {
                        let fault = self.slot(value_slot(IrType::Int))?;
                        self.emit(TaskOp::Init {
                            dst: fault,
                            value: TaskConstant::Int(1),
                        })?;
                        inputs[8] = Some(fault);
                        continue;
                    }
                    let ExprKind::ObjectLiteral { fields } = &value.kind else {
                        return Err(unsupported(
                            "Task HTTP headers require an inline string map",
                            value.span,
                        ));
                    };
                    let mut keys = Vec::new();
                    let mut values = Vec::new();
                    for (key, value) in fields {
                        let k = self.slot(value_slot(IrType::Str))?;
                        self.emit(TaskOp::Init {
                            dst: k,
                            value: TaskConstant::Str(key.clone()),
                        })?;
                        keys.push(k);
                        let v = self.expression(value, depth + 2)?;
                        if self.function.slots[v.0].ty != value_slot(IrType::Str) {
                            return Err(unsupported("HTTP header values must be str", value.span));
                        }
                        values.push(self.copy_or_move(v)?);
                    }
                    for (i, elements) in [(5, keys), (6, values)] {
                        let dst = self.slot(value_slot(IrType::Array(Box::new(IrType::Str))))?;
                        self.emit(TaskOp::ArrayMake { dst, elements })?;
                        inputs[i] = Some(dst);
                    }
                } else {
                    let expected = if index < 3 { IrType::Str } else { IrType::Int };
                    let v = self.expression(value, depth + 1)?;
                    if self.function.slots[v.0].ty != value_slot(expected) {
                        return Err(unsupported("HTTP request field type", value.span));
                    }
                    inputs[index] = Some(self.copy_or_move(v)?);
                }
            }
            if inputs[0].is_none() {
                return Err(unsupported("http.request missing url", argument.span));
            }
        }
        let dst = self.net_terminator(
            operation,
            inputs,
            IrType::Result(Box::new(IrType::Named("__ku_http_response".into()))),
        )?;
        for source in inputs.into_iter().flatten() {
            self.emit(TaskOp::Drop { slot: source })?;
        }
        Ok(dst)
    }

    fn outbound_http_object(&mut self, config: &Expr, depth: usize) -> KuResult<SlotId> {
        let owner = self.expression(config, depth + 1)?;
        if self.function.slots[owner.0].ty != value_slot(IrType::Named("__ku_value".into())) {
            return Err(unsupported(
                "this Task HTTP configuration type",
                config.span,
            ));
        }
        let mut inputs = [None; 9];
        inputs[0] = Some(owner);
        let dst = self.net_terminator(
            task::TaskNetOperation::HttpRequestObject,
            inputs,
            IrType::Result(Box::new(IrType::Named("__ku_http_response".into()))),
        )?;
        // http.request reads the configuration. A binding stays owned by
        // its frame; only a temporary is retired at this call's ready edge.
        if !matches!(config.kind, ExprKind::Variable(_)) {
            self.emit(TaskOp::Drop { slot: owner })?;
        }
        Ok(dst)
    }

    fn net_terminator(
        &mut self,
        operation: task::TaskNetOperation,
        inputs: [Option<SlotId>; 9],
        ty: IrType,
    ) -> KuResult<SlotId> {
        let dst = self.slot(value_slot(ty))?;
        let poll = self.state(TaskTerminator::Terminate)?;
        let ready = self.state(TaskTerminator::Terminate)?;
        let cleanup = self.cleanup_state()?;
        self.terminate(TaskTerminator::Jump { target: poll })?;
        self.function.states[poll.0].terminator = TaskTerminator::BlockingNet {
            operation,
            inputs,
            dst,
            ready,
            cleanup,
        };
        self.current = Some(ready);
        Ok(dst)
    }

    #[inline(never)]
    fn blocking_write(&mut self, args: &[Expr], span: Span, depth: usize) -> KuResult<SlotId> {
        if self.in_finally_body {
            return Err(unsupported(
                "fs.write inside a native Task finally body",
                span,
            ));
        }
        if args.len() != 2 {
            return Err(unsupported("fs.write with other than two arguments", span));
        }
        // The ordinary checker rejects conflicting mutation/moves across View
        // arguments. Neither source is consumed; the pool owns independent data.
        let path = self.expression(&args[0], depth + 1)?;
        let content = self.expression(&args[1], depth + 1)?;
        if self.function.slots[path.0].ty != value_slot(IrType::Str)
            || self.function.slots[content.0].ty != value_slot(IrType::Str)
        {
            return Err(unsupported("fs.write arguments other than strings", span));
        }
        let dst = self.slot(value_slot(IrType::Result(Box::new(IrType::Null))))?;
        let poll = self.state(TaskTerminator::Terminate)?;
        let ready = self.state(TaskTerminator::Terminate)?;
        let cleanup = self.cleanup_state()?;
        self.terminate(TaskTerminator::Jump { target: poll })?;
        self.function.states[poll.0].terminator = TaskTerminator::BlockingWrite {
            path,
            content,
            dst,
            ready,
            cleanup,
        };
        self.current = Some(ready);
        for (argument, source) in args.iter().zip([path, content]) {
            if !matches!(argument.kind, ExprKind::Variable(_)) {
                self.emit(TaskOp::Drop { slot: source })?;
            }
        }
        Ok(dst)
    }

    fn blocking_read(
        &mut self,
        args: &[Expr],
        span: Span,
        depth: usize,
        directory: bool,
    ) -> KuResult<SlotId> {
        if self.in_finally_body {
            return Err(unsupported(
                "fs.read inside a native Task finally body",
                span,
            ));
        }
        let [argument] = args else {
            return Err(unsupported("fs.read with other than one argument", span));
        };
        let refined_path = match (directory, &argument.kind) {
            (false, ExprKind::Variable(name)) => self.local(name).filter(|slot| {
                self.nullable_facts.get(slot) == Some(&true)
                    && matches!(&self.function.slots[slot.0].ty,
                        TaskSlotType::Value { ty: IrType::Nullable(inner), borrowed: false }
                            if inner.as_ref() == &IrType::Str)
            }),
            _ => None,
        };
        let path = if let Some(owner) = refined_path {
            // Keep the full owner through the wait. The host copies its path
            // on submission, so no borrowed slot or extra string is needed.
            self.budget.expression(depth + 1, argument.span)?;
            owner
        } else {
            let path = self.expression(argument, depth + 1)?;
            if self.function.slots[path.0].ty != value_slot(IrType::Str) {
                return Err(unsupported("fs.read argument other than string", span));
            }
            path
        };
        let payload = if directory {
            IrType::Array(Box::new(IrType::Str))
        } else {
            IrType::Str
        };
        let dst = self.slot(value_slot(IrType::Result(Box::new(payload))))?;
        let poll = self.state(TaskTerminator::Terminate)?;
        let ready = self.state(TaskTerminator::Terminate)?;
        let cleanup = self.cleanup_state()?;
        self.terminate(TaskTerminator::Jump { target: poll })?;
        self.function.states[poll.0].terminator = if directory {
            TaskTerminator::BlockingReadDir {
                path,
                dst,
                ready,
                cleanup,
            }
        } else {
            TaskTerminator::BlockingRead {
                path,
                dst,
                ready,
                cleanup,
            }
        };
        self.current = Some(ready);
        if !matches!(argument.kind, ExprKind::Variable(_)) {
            self.emit(TaskOp::Drop { slot: path })?;
        }
        Ok(dst)
    }

    #[inline(never)]
    fn blocking_exists(&mut self, args: &[Expr], span: Span, depth: usize) -> KuResult<SlotId> {
        if self.in_finally_body {
            return Err(unsupported(
                "fs.exists inside a native Task finally body",
                span,
            ));
        }
        if args.len() != 1 {
            return Err(unsupported("fs.exists with other than one argument", span));
        }
        let path = self.expression(&args[0], depth + 1)?;
        if self.function.slots[path.0].ty != value_slot(IrType::Str) {
            return Err(unsupported("fs.exists argument other than string", span));
        }
        let dst = self.slot(value_slot(IrType::Bool))?;
        let poll = self.state(TaskTerminator::Terminate)?;
        let ready = self.state(TaskTerminator::Terminate)?;
        let cleanup = self.cleanup_state()?;
        self.terminate(TaskTerminator::Jump { target: poll })?;
        self.function.states[poll.0].terminator = TaskTerminator::BlockingExists {
            path,
            dst,
            ready,
            cleanup,
        };
        self.current = Some(ready);
        if !matches!(args[0].kind, ExprKind::Variable(_)) {
            self.emit(TaskOp::Drop { slot: path })?;
        }
        Ok(dst)
    }

    fn indirect_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        if self.in_finally_body {
            return Err(unsupported(
                "starting a Task inside a native Task finally body",
                span,
            ));
        }
        // Retain the chosen identity before the first argument can suspend.
        // Calls read the binding; assigning the same value still moves it.
        let source = self.expression(callee, depth + 1)?;
        let ty = self.function.slots[source.0].ty.clone();
        let TaskSlotType::Callable { parameters, result } = &ty else {
            return Err(unsupported(
                "indirect or method calls through a non-callable",
                span,
            ));
        };
        if args.len() != parameters.len() || args.len() > 64 {
            return Err(unsupported("mismatched async call arguments", span));
        }
        let frozen = self.slot(ty.clone())?;
        self.emit(TaskOp::CloneCallable {
            dst: frozen,
            src: source,
        })?;
        if !matches!(callee.kind, ExprKind::Variable(_)) {
            self.emit(TaskOp::Drop { slot: source })?;
        }
        let mut arguments = Vec::new();
        for (argument, expected) in args.iter().zip(parameters) {
            let expected = value_slot(expected.clone());
            let value = self.direct_argument_expression(argument, &expected, depth + 1)?;
            if !self.nullable_argument_matches(value, &expected) {
                return Err(unsupported(
                    "mismatched async argument types",
                    argument.span,
                ));
            }
            arguments.push(self.copy_or_move(value)?);
        }
        let destination = self.slot(TaskSlotType::Task {
            result: result.clone(),
        })?;
        self.emit(TaskOp::StartIndirect {
            dst: destination,
            callee: frozen,
            arguments,
        })?;
        self.emit(TaskOp::Drop { slot: frozen })?;
        Ok(destination)
    }

    fn logical_expression(
        &mut self,
        left: &Expr,
        op: BinaryOp,
        right: &Expr,
        depth: usize,
        span: Span,
    ) -> KuResult<SlotId> {
        let condition = self.expression(left, depth + 1)?;
        let before_facts = self.nullable_facts.clone();
        if self.function.slots[condition.0].ty != value_slot(IrType::Bool) {
            return Err(unsupported("non-bool logical operands", left.span));
        }
        // Dominates both paths. The skipped path owns no RHS Task/header.
        let destination = self.constant(TaskConstant::Bool(op == BinaryOp::Or), IrType::Bool)?;
        let right_state = self.state(TaskTerminator::Terminate)?;
        let join = self.state(TaskTerminator::Terminate)?;
        let (then_state, else_state) = match op {
            BinaryOp::And => (right_state, join),
            BinaryOp::Or => (join, right_state),
            _ => return Err(unsupported("a non-logical short-circuit operation", span)),
        };
        self.terminate(TaskTerminator::Branch {
            condition,
            then_state,
            else_state,
        })?;
        self.current = Some(right_state);
        self.nullable_condition(left, op == BinaryOp::And);
        // Always lower/validate the RHS, even for a constant deciding LHS.
        // Nested Await/TryResult/logical expressions may replace current state.
        let right = self.expression(right, depth + 1)?;
        if self.function.slots[right.0].ty != value_slot(IrType::Bool) {
            return Err(unsupported("non-bool logical operands", span));
        }
        self.emit(TaskOp::Copy {
            dst: destination,
            src: right,
        })?;
        self.terminate(TaskTerminator::Jump { target: join })?;
        self.current = Some(join);
        self.nullable_facts = before_facts
            .into_iter()
            .filter(|(slot, fact)| self.nullable_facts.get(slot) == Some(fact))
            .collect();
        Ok(destination)
    }

    fn local(&self, name: &str) -> Option<SlotId> {
        match self.local_binding(name) {
            Some(LocalBinding::Slot(slot)) => Some(*slot),
            Some(LocalBinding::Closure(_)) | None => None,
        }
    }

    fn local_binding(&self, name: &str) -> Option<&LocalBinding<'a>> {
        self.locals.iter().rev().find_map(|scope| scope.get(name))
    }

    // An existing flat array binding supplies the missing element type for
    // `items = []`. Keep expected-type materialization out of recursive
    // expression frames and do not extend inference to Result constructors.
    #[inline(never)]
    fn reassignment_expression(
        &mut self,
        value: &Expr,
        expected: &TaskSlotType,
        depth: usize,
    ) -> KuResult<SlotId> {
        if let (
            ExprKind::Array(elements),
            TaskSlotType::Value {
                ty: IrType::Array(element),
                borrowed: false,
            },
        ) = (&value.kind, expected)
        {
            if (elements.is_empty()
                && matches!(
                    element.as_ref(),
                    IrType::Int | IrType::Bool | IrType::Str | IrType::Float
                ))
                || task::frame_array(element)
            {
                self.budget.expression(depth, value.span)?;
                return self.array_expression(
                    elements,
                    Some(element.as_ref().clone()),
                    value.span,
                    depth,
                );
            }
        }
        let source = self.expression(value, depth)?;
        self.nullable_coerce(source, expected)
    }

    fn bind(
        &mut self,
        name: &str,
        annotation: Option<&TypeName>,
        value: &'a Expr,
        span: Span,
        declaration: bool,
        depth: usize,
    ) -> KuResult<()> {
        if !declaration {
            if matches!(self.local_binding(name), Some(LocalBinding::Closure(_))) {
                return Err(unsupported("reassignment of a Task lexical closure", span));
            }
            if let Some(destination) = self.local(name) {
                if self.iterated_results.contains(&destination) {
                    return Err(unsupported(
                        "replacing a Result array during Task iteration",
                        span,
                    ));
                }
                let expected = self.function.slots[destination.0].ty.clone();
                let copy = copy_value(&expected);
                let owned = matches!(
                    expected,
                    TaskSlotType::Value {
                        borrowed: false,
                        ..
                    }
                ) && owned_value(&expected);
                if !copy && !owned {
                    return Err(unsupported(
                        "reassignment of Task or Callable values in the native Task subset",
                        span,
                    ));
                }
                self.budget.text(name.len(), span)?;
                if self.sync_reassignment_candidate
                    && expected == value_slot(IrType::Str)
                    && !self.protected
                    && !self.in_finally_body
                    && self.finalies.is_empty()
                    && !self.nullable_views.contains_key(&destination)
                    && !self
                        .nullable_views
                        .values()
                        .any(|owner| *owner == destination)
                {
                    if let ExprKind::Literal(Literal::String(text)) = &value.kind {
                        // C Init uses immutable static storage: unlike a
                        // general RHS, this cannot fail or observe the old
                        // owner. Retain ordinary expression/text accounting.
                        self.budget.expression(depth, value.span)?;
                        self.budget.text(text.len(), value.span)?;
                        self.nullable_facts.remove(&destination);
                        self.emit(TaskOp::DropIfInit { slot: destination })?;
                        return self.emit(TaskOp::Init {
                            dst: destination,
                            value: TaskConstant::Str(text.clone()),
                        });
                    }
                }
                // Resolve and finish the RHS in the original lexical environment.
                // Await, ? and short circuit may change the current state; only
                // their successful endpoint may replace the existing binding.
                // An explicit RHS move still consumes its source as usual.
                let source = self.reassignment_expression(value, &expected, depth)?;
                self.nullable_facts.remove(&destination);
                if !self.nullable_argument_matches(source, &expected) {
                    return Err(unsupported(
                        if copy {
                            "a mismatched Copy reassignment"
                        } else {
                            "a mismatched Owned reassignment"
                        },
                        span,
                    ));
                }
                if source == destination {
                    // The raw Move/Copy ABI still requires distinct slots. A
                    // self-assignment proves initialization without destroying
                    // or consuming the binding's current owner.
                    return self.emit(TaskOp::Read { slot: source });
                }
                if copy {
                    return self.emit(TaskOp::Copy {
                        dst: destination,
                        src: source,
                    });
                }
                // The successful RHS now owns a distinct initialized slot.
                // DropIfInit also permits reinitializing a moved or MAY-live
                // destination. Neither operation suspends or can fail at runtime;
                // keep both at this same endpoint and preserve slot provenance.
                self.emit(TaskOp::DropIfInit { slot: destination })?;
                return self.emit(TaskOp::Move {
                    dst: destination,
                    src: source,
                });
            }
        }
        let already_bound = if declaration {
            self.locals
                .last()
                .expect("ROOT scope exists")
                .contains_key(name)
        } else {
            self.local(name).is_some()
        };
        if already_bound {
            return Err(unsupported(
                "reassignment or duplicate local declarations in the native Task subset",
                span,
            ));
        }
        if matches!(value.kind, ExprKind::Function { .. }) {
            return self.bind_lexical_closure(name, annotation, value);
        }
        if let Some(closure) = self.factory_closure(value, depth)? {
            return self.bind_lexical_closure_alias(name, annotation, closure, value.span, depth);
        }
        // A clone of a lexical function shares its captured cells. Static
        // aliases cannot outlive their scope, so no runtime refcount is needed.
        let alias = match &value.kind {
            ExprKind::Call { callee, args } if args.is_empty() => match &callee.kind {
                ExprKind::Field { target, name } if name == "clone" => target.as_ref(),
                _ => value,
            },
            _ => value,
        };
        if let ExprKind::Variable(source) = &alias.kind {
            if let Some(LocalBinding::Closure(closure)) = self.local_binding(source).cloned() {
                if matches!(value.kind, ExprKind::Call { .. }) {
                    self.budget.expression(depth + 1, alias.span)?;
                }
                return self
                    .bind_lexical_closure_alias(name, annotation, closure, value.span, depth);
            }
        }
        self.budget.text(name.len(), span)?;
        let source = if let (ExprKind::Array(elements), Some(TypeName::Array(inner))) =
            (&value.kind, annotation)
        {
            // The annotated empty-array entry still consumes the ordinary
            // expression depth/work budget before using its expected type.
            self.budget.expression(depth, value.span)?;
            let expected = result_payload(inner).or_else(|| {
                value_type(inner, span, self.layouts)
                    .ok()
                    .filter(task::local_map_element)
            });
            self.array_expression(elements, expected, span, depth)?
        } else {
            self.expression(value, depth)?
        };
        let source = if let Some(annotation) = annotation {
            self.nullable_coerce(source, &binding_type(annotation, span, self.layouts)?)?
        } else {
            source
        };
        if let Some(annotation) = annotation {
            if !self
                .nullable_argument_matches(source, &binding_type(annotation, span, self.layouts)?)
            {
                return Err(unsupported("a mismatched local annotation", span));
            }
        }
        let destination = self.copy_or_move(source)?;
        self.stable_slots[destination.0] = true;
        self.locals
            .last_mut()
            .expect("ROOT scope exists")
            .insert(name.to_owned(), destination);
        Ok(())
    }

    fn lower_block(&mut self, body: &'a [Stmt], depth: usize) -> KuResult<()> {
        let previous_depth = self.statement_depth;
        self.statement_depth = depth;
        // Charge before traversal; width is not recursion depth. No new AST is
        // cloned; structured statements check before each recursive descent.
        if body.len() > TaskLimits::default().max_operations {
            return Err(unsupported("statements beyond the Task budget", self.span));
        }
        self.budget.analysis(body.len(), self.span)?;
        for statement in body {
            if self.current.is_none() {
                return Err(unsupported(
                    "statements after unconditional exit",
                    self.span,
                ));
            }
            match statement {
                Stmt::If {
                    condition,
                    then_branch,
                    else_branch,
                    span,
                } => {
                    self.lower_if(condition, then_branch, else_branch, *span, depth)?;
                }
                Stmt::While {
                    condition,
                    body,
                    span,
                } => {
                    if self.in_finally_body {
                        return Err(unsupported(
                            "loops inside a native Task finally body",
                            *span,
                        ));
                    }
                    self.lower_while(condition, body, *span, depth)?;
                }
                Stmt::For {
                    name,
                    iterable,
                    body,
                    span,
                } => {
                    if self.in_finally_body {
                        return Err(unsupported(
                            "loops inside a native Task finally body",
                            *span,
                        ));
                    }
                    self.lower_for(name, iterable, body, *span, depth)?;
                }
                Stmt::Break { span } => self.lower_loop_exit(false, *span)?,
                Stmt::Continue { span } => self.lower_loop_exit(true, *span)?,
                Stmt::Try {
                    body,
                    catch_name,
                    catch_body,
                    finally_body,
                    span,
                } => {
                    self.lower_try(
                        body,
                        catch_name.as_deref(),
                        catch_body,
                        finally_body,
                        *span,
                        depth,
                    )?;
                    if self.current.is_none() {
                        // The checker requires a direct Result exit even when
                        // both Try routes already exit. Its validated tail is
                        // unreachable; do not invent a second native exit.
                        break;
                    }
                }
                Stmt::AssignTarget {
                    target: crate::ast::AssignTarget::Index { target, index },
                    value,
                    span,
                } => {
                    let ExprKind::Field {
                        target: response,
                        name,
                    } = &target.kind
                    else {
                        return Err(unsupported("this Task indexed assignment", *span));
                    };
                    let response = self.expression(response, depth + 1)?;
                    if name != "headers"
                        || !matches!(&self.function.slots[response.0].ty,TaskSlotType::Value{ty,borrowed:false} if task::http_response_type(ty))
                    {
                        return Err(unsupported("this Task header assignment", *span));
                    }
                    // Receiver, key and value are evaluated once in source order.
                    let key = self.expression(index, depth + 1)?;
                    let data = self.expression(value, depth + 1)?;
                    if self.function.slots[key.0].ty != value_slot(IrType::Str)
                        || self.function.slots[data.0].ty != value_slot(IrType::Str)
                    {
                        return Err(unsupported("non-string Task HTTP header assignment", *span));
                    }
                    self.emit(TaskOp::HttpHeaderSet {
                        response,
                        key,
                        value: data,
                    })?;
                    for (expression, slot) in [(index, key), (value, data)] {
                        if !matches!(&expression.kind, ExprKind::Variable(_)) {
                            self.emit(TaskOp::Drop { slot })?;
                        }
                    }
                }
                Stmt::ObjectDestructureAssign {
                    bindings,
                    rest,
                    value,
                    span,
                } => {
                    self.record_pattern(bindings, rest.as_ref(), value, *span, depth)?;
                }
                Stmt::CompoundAssign {
                    target: crate::ast::AssignTarget::Variable(name),
                    op,
                    value,
                    span,
                } => {
                    self.compound_binding(name, *op, value, *span, depth)?;
                }
                Stmt::Assign { name, value, span } => {
                    self.bind(name, None, value, *span, false, depth)?
                }
                Stmt::VarDecl {
                    name,
                    ty,
                    value,
                    span,
                    ..
                } => self.bind(name, ty.as_ref(), value, *span, true, depth)?,
                Stmt::Return {
                    value: Some(value), ..
                } => {
                    let result = self.expression(value, depth)?;
                    self.exit_result(result)?;
                }
                Stmt::Fail { value, span } => {
                    if self.handlers.is_empty() {
                        if let ExprKind::Literal(Literal::String(message)) = &value.kind {
                            self.budget.text(message.len(), *span)?;
                            let result = self.constant(
                                TaskConstant::Err {
                                    result: self.function.result.clone(),
                                    domain: "ku".into(),
                                    code: "fail".into(),
                                    message: message.clone(),
                                },
                                self.function.result.clone(),
                            )?;
                            self.exit_result(result)?;
                            continue;
                        }
                    }
                    let error = self.fail_payload(value, *span, depth)?;
                    self.raise_error(error)?;
                }
                Stmt::Print { value, .. } => {
                    let temporary = !matches!(&value.kind, ExprKind::Variable(_));
                    let slot = self.expression(value, depth)?;
                    self.emit(TaskOp::Print {
                        value: slot,
                        newline: false,
                    })?;
                    self.end_nullable_view(slot)?;
                    if temporary && owned_value(&self.function.slots[slot.0].ty) {
                        self.emit(TaskOp::Drop { slot })?;
                    }
                }
                Stmt::Expr { expr, .. } => {
                    let value = self.expression(expr, depth)?;
                    if matches!(&self.function.slots[value.0].ty, TaskSlotType::Task { .. }) {
                        return Err(unsupported("discarding a Task temporary before function-scope cleanup; bind it to a local", expr.span));
                    } else if owned_value(&self.function.slots[value.0].ty)
                        && !matches!(&expr.kind, ExprKind::Variable(_))
                    {
                        self.emit(TaskOp::Drop { slot: value })?;
                    } else {
                        self.emit(TaskOp::Read { slot: value })?;
                        self.end_nullable_view(value)?;
                    }
                }
                _ => return Err(unsupported("this statement in a native Task", self.span)),
            }
        }
        self.statement_depth = previous_depth;
        Ok(())
    }

    fn drain_scope(&mut self, scope: TaskScopeId) -> KuResult<()> {
        let ready = self.state(TaskTerminator::Terminate)?;
        let cleanup = self.cleanup_state()?;
        self.terminate(TaskTerminator::ScopeDrain {
            scope,
            ready,
            cleanup,
        })?;
        self.budget.analysis(1, self.span)?;
        self.scope_drop_states.push((ready, scope));
        self.current = Some(ready);
        Ok(())
    }

    fn lower_loop_exit(&mut self, is_continue: bool, span: Span) -> KuResult<()> {
        if self.in_finally_body && !self.protected {
            self.discard_finally_primaries()?;
        }
        if self.protected {
            self.terminate(TaskTerminator::Jump {
                target: self
                    .protected_finish
                    .expect("protected finally continuation"),
            })?;
            return Ok(());
        }
        let context = self
            .loops
            .last_mut()
            .ok_or_else(|| unsupported("break or continue outside a loop", span))?;
        context.has_continue |= is_continue;
        let retained_depth = context.retained_depth;
        let finally_depth = context.finally_depth;
        let target = if is_continue {
            context.continue_target
        } else {
            context.break_target
        };
        if self.finalies.len() > finally_depth || self.unwinding {
            self.lower_finally_exit(
                FinallyExit::Jump(target),
                finally_depth,
                retained_depth,
                self.statement_depth,
            )
        } else {
            self.lower_scoped_jump(target, retained_depth)
        }
    }

    fn lower_scoped_jump(&mut self, target: StateId, retained_depth: usize) -> KuResult<()> {
        if retained_depth == self.scopes.len() {
            self.terminate(TaskTerminator::Jump { target })?;
            return Ok(());
        }
        let exit = TaskScopeExitId(self.next_scope_exit);
        self.next_scope_exit += 1; // Each ID consumes two bounded states.
        let begin = self.state(TaskTerminator::Terminate)?;
        self.terminate(TaskTerminator::Jump { target: begin })?;
        self.current = Some(begin);
        self.emit(TaskOp::ScopeExitBegin {
            exit,
            retain: retained_depth.checked_sub(1).map(|i| self.scopes[i]),
        })?;
        let first_drain = self.state(TaskTerminator::Terminate)?;
        self.terminate(TaskTerminator::Jump {
            target: first_drain,
        })?;
        self.current = Some(first_drain);
        for index in (retained_depth..self.scopes.len()).rev() {
            self.drain_scope(self.scopes[index])?;
        }
        let end = self.state(TaskTerminator::Jump { target })?;
        self.terminate(TaskTerminator::Jump { target: end })?;
        self.emit_at(end, TaskOp::ScopeExitEnd { exit })?;
        // The compiler's lexical stack remains active for the other branch;
        // this generated path alone has drained down to the loop's parent.
        Ok(())
    }

    fn lower_finally_exit(
        &mut self,
        action: FinallyExit,
        retain_finally: usize,
        retain_scopes: usize,
        depth: usize,
    ) -> KuResult<()> {
        let saved_finalies = self.finalies.clone();
        let saved_scopes = self.scopes.clone();
        let names: usize = self.locals.iter().map(|scope| scope.len()).sum();
        let name_bytes = self
            .locals
            .iter()
            .flat_map(|scope| scope.keys())
            .try_fold(0usize, |sum, name| sum.checked_add(name.len()))
            .ok_or_else(|| unsupported("local name clone budget overflow", self.span))?;
        self.budget.analysis(
            names + self.finalies.len() + self.scopes.len() + self.handlers.len(),
            self.span,
        )?;
        self.budget.text(name_bytes, self.span)?;
        let saved_locals = self.locals.clone();
        let saved_handlers = self.handlers.clone();
        let saved_unwinding = self.unwinding;
        let saved_body = self.in_finally_body;
        let saved_handler_depth = self.finally_body_handler_depth;
        let saved_facts = self.save_nullable_facts_during_catch_lowering()?;
        if !self.unwinding {
            self.marker(TaskOp::FinallyUnwindBegin)?;
        }
        self.unwinding = true;
        while self.finalies.len() > retain_finally && self.current.is_some() {
            let context = *self.finalies.last().expect("active finally");
            let ready = self.state(TaskTerminator::Terminate)?;
            self.lower_scoped_jump(ready, context.scope_depth)?;
            self.current = Some(ready);
            self.finalies.pop().expect("drained current finally");
            self.scopes.truncate(context.scope_depth);
            self.locals.truncate(context.locals_depth);
            self.handlers.truncate(context.handlers_depth);
            self.marker(TaskOp::FinallyLeave {
                cleanup: context.cleanup,
            })?;
            self.in_finally_body = true;
            self.finally_body_handler_depth = self.handlers.len();
            let entry = self.current.take().expect("finally entry");
            self.current = self.lower_arm(context.body, entry, depth + 1)?;
            self.in_finally_body = saved_body;
        }
        if self.current.is_some() {
            let ready = self.state(TaskTerminator::Terminate)?;
            self.lower_scoped_jump(ready, retain_scopes)?;
            self.current = Some(ready);
            match action {
                FinallyExit::Return(value) => {
                    self.terminate(TaskTerminator::Exit { value })?;
                }
                FinallyExit::Jump(target) => {
                    if let Some(handler) = self
                        .handlers
                        .iter_mut()
                        .find(|handler| handler.target == target)
                    {
                        handler.used = true;
                    }
                    self.marker(TaskOp::FinallyUnwindEnd)?;
                    self.record_catch_nullable_facts(target)?;
                    self.terminate(TaskTerminator::Jump { target })?;
                }
            }
        }
        let used: Vec<_> = self.handlers.iter().map(|handler| handler.used).collect();
        self.handlers = saved_handlers;
        for (handler, used) in self.handlers.iter_mut().zip(used) {
            handler.used |= used;
        }
        self.finalies = saved_finalies;
        self.scopes = saved_scopes;
        self.locals = saved_locals;
        self.unwinding = saved_unwinding;
        self.in_finally_body = saved_body;
        self.finally_body_handler_depth = saved_handler_depth;
        if let Some(facts) = saved_facts {
            self.nullable_facts = facts;
        }
        Ok(())
    }

    fn lower_try(
        &mut self,
        body: &'a [Stmt],
        catch_name: Option<&str>,
        catch_body: &'a [Stmt],
        finally_body: &'a [Stmt],
        span: Span,
        depth: usize,
    ) -> KuResult<()> {
        if depth >= 32 {
            return Err(unsupported("statement nesting beyond 32 Task levels", span));
        }
        if self.in_finally_body && !finally_body.is_empty() {
            return Err(unsupported(
                "a nested finally inside a native Task finally body",
                span,
            ));
        }
        let has_catch = catch_name.is_some() || !catch_body.is_empty();
        let track_catch_facts = has_catch
            && self.finalies.is_empty()
            && !self.in_finally_body
            && !self.protected
            && !self.unwinding;
        if track_catch_facts && !finally_body.is_empty() {
            self.budget.analysis(self.nullable_facts.len(), span)?;
            debug_assert!(self.protected_nullable_facts.is_none());
            self.protected_nullable_facts = Some(self.nullable_facts.clone());
        }
        let finally = if finally_body.is_empty() {
            None
        } else {
            let cleanup = self.state(TaskTerminator::Terminate)?;
            let context = FinallyContext {
                body: finally_body,
                cleanup,
                locals_depth: self.locals.len(),
                scope_depth: self.scopes.len(),
                handlers_depth: self.handlers.len(),
            };
            self.marker(TaskOp::FinallyEnter { cleanup })?;
            self.finalies.push(context);
            Some(context)
        };
        let body_entry = self.state(TaskTerminator::Terminate)?;
        let catch_entry = self.state(TaskTerminator::Terminate)?;
        let after = self.state(TaskTerminator::Terminate)?;
        self.terminate(TaskTerminator::Jump { target: body_entry })?;
        if track_catch_facts {
            // A catch starts at the join of its actual error edges.
            self.catch_nullable_facts.insert(catch_entry, None);
        }
        let error = if has_catch {
            let error = self.slot(value_slot(super::error_ir_type()))?;
            self.handlers.push(ErrorHandler {
                target: catch_entry,
                error,
                retained_depth: self.scopes.len(),
                used: false,
                finally_depth: self.finalies.len(),
            });
            Some(error)
        } else {
            None
        };
        let body_end = self.lower_arm(body, body_entry, depth + 1)?;
        let used = if has_catch {
            self.handlers
                .pop()
                .expect("active recoverable handler")
                .used
        } else {
            false
        };
        if let Some(end) = body_end {
            self.function.states[end.0].terminator = TaskTerminator::Jump { target: after };
        }
        let body_facts = if track_catch_facts && used && body_end.is_some() {
            self.budget.analysis(self.nullable_facts.len(), span)?;
            Some(self.nullable_facts.clone())
        } else {
            None
        };
        if track_catch_facts && used {
            self.nullable_facts = self
                .catch_nullable_facts
                .get_mut(&catch_entry)
                .and_then(Option::take)
                .unwrap_or_default();
        }
        let catch_end = if used {
            self.lower_bound_arm(catch_body, catch_entry, depth + 1, catch_name.zip(error))?
        } else {
            None
        };
        if let Some(end) = catch_end {
            self.function.states[end.0].terminator = TaskTerminator::Jump { target: after };
        }
        if let Some(mut facts) = body_facts {
            if catch_end.is_some() {
                self.budget.analysis(facts.len(), span)?;
                facts.retain(|slot, present| self.nullable_facts.get(slot) == Some(present));
            }
            self.nullable_facts = facts;
        }
        if used && catch_name.is_none() {
            if let Some(error) = error {
                self.emit_at(catch_entry, TaskOp::DropIfInit { slot: error })?;
            }
        }
        self.current = (body_end.is_some() || catch_end.is_some()).then_some(after);
        if let Some(context) = finally {
            self.finalies.pop().expect("current finally");
            if self.current.is_some() {
                self.marker(TaskOp::FinallyLeave {
                    cleanup: context.cleanup,
                })?;
                let entry = self.current.take().expect("ordinary finally entry");
                let saved_body = self.in_finally_body;
                let saved_handler_depth = self.finally_body_handler_depth;
                self.in_finally_body = true;
                self.finally_body_handler_depth = self.handlers.len();
                self.current = self.lower_arm(context.body, entry, depth + 1)?;
                self.in_finally_body = saved_body;
                self.finally_body_handler_depth = saved_handler_depth;
            }
            if let Some(facts) = track_catch_facts
                .then(|| self.protected_nullable_facts.take())
                .flatten()
            {
                // Cancellation can enter before either ordinary arm finishes.
                // Do not import a proof learned on an ordinary handler edge.
                let normal = std::mem::replace(&mut self.nullable_facts, facts);
                self.lower_protected_finally(context, depth + 1)?;
                self.nullable_facts = normal;
            } else {
                self.lower_protected_finally(context, depth + 1)?;
            }
        }
        if track_catch_facts {
            self.catch_nullable_facts.remove(&catch_entry);
        }
        Ok(())
    }

    fn lower_protected_finally(
        &mut self,
        context: FinallyContext<'a>,
        depth: usize,
    ) -> KuResult<()> {
        let saved_current = self.current;
        let saved_protected = self.protected;
        let saved_finish = self.protected_finish;
        let saved_body = self.in_finally_body;
        let saved_facts = self.save_nullable_facts_during_catch_lowering()?;
        let saved_handlers = std::mem::take(&mut self.handlers);
        let finish = self.state(TaskTerminator::Terminate)?;
        self.protected = true;
        self.in_finally_body = true;
        self.protected_finish = Some(finish);
        let first_slot = self.function.slots.len();
        self.current = Some(context.cleanup);
        let end = self.lower_arm(context.body, context.cleanup, depth)?;
        if let Some(end) = end {
            self.function.states[end.0].terminator = TaskTerminator::Jump { target: finish };
        }
        self.current = Some(finish);
        let outer = self.finalies.last().map(|context| context.cleanup);
        if outer.is_some() {
            for index in (first_slot..self.function.slots.len()).rev() {
                if owned_value(&self.function.slots[index].ty) {
                    self.emit(TaskOp::DropIfInit {
                        slot: SlotId(index),
                    })?;
                }
            }
        } else {
            self.cleanup_exits.push(finish);
        }
        if let Some(outer) = outer {
            self.marker(TaskOp::FinallyLeave { cleanup: outer })?;
            self.terminate(TaskTerminator::Jump { target: outer })?;
        } else {
            self.terminate(TaskTerminator::Terminate)?;
        }
        self.handlers = saved_handlers;
        self.current = saved_current;
        self.protected = saved_protected;
        self.protected_finish = saved_finish;
        self.in_finally_body = saved_body;
        if let Some(facts) = saved_facts {
            self.nullable_facts = facts;
        }
        Ok(())
    }

    fn lower_for(
        &mut self,
        name: &str,
        iterable: &Expr,
        body: &'a [Stmt],
        span: Span,
        depth: usize,
    ) -> KuResult<()> {
        if depth >= 32 {
            return Err(unsupported("statement nesting beyond 32 Task levels", span));
        }
        // Evaluate once in the outer lexical environment. Keep a distinct
        // snapshot even when the expression is an existing mutable local.
        let source = self.expression(iterable, depth + 1)?;
        if matches!(&self.function.slots[source.0].ty,TaskSlotType::Value {ty,..}
            if task::flat_array(ty)
                || (task::local_map_array(ty) && matches!(ty,IrType::Array(item) if matches!(item.as_ref(),IrType::Result(_))))
                || task::local_map_array(ty) && matches!(&iterable.kind, ExprKind::Call {callee,..}
                    if matches!(&callee.kind, ExprKind::Field { name,.. } if name == "map"))
                || task::array_layers(ty) >= 2 && (matches!(&iterable.kind,
                    ExprKind::Array(_) | ExprKind::TryUnwrap { .. })
                    || matches!(&iterable.kind, ExprKind::Call {callee,..}
                        if matches!(&callee.kind, ExprKind::Field { name,.. } if name == "clone"))))
        {
            return self.lower_array_for(name, iterable, source, body, span, depth);
        }
        if self.function.slots[source.0].ty != value_slot(IrType::Int) {
            return Err(unsupported(
                "for iterables other than int, flat array or owned temporary rows",
                span,
            ));
        }
        let limit = self.copy_or_move(source)?;
        self.emit(TaskOp::CheckForLimit { slot: limit })?;
        let counter = self.constant(TaskConstant::Int(0), IrType::Int)?;
        let one = self.constant(TaskConstant::Int(1), IrType::Int)?;
        let header = self.state(TaskTerminator::Terminate)?;
        self.terminate(TaskTerminator::Jump { target: header })?;
        self.current = Some(header);
        let condition = self.slot(value_slot(IrType::Bool))?;
        self.emit(TaskOp::Binary {
            dst: condition,
            op: TaskBinaryOp::Less,
            left: counter,
            right: limit,
        })?;
        let body_entry = self.state(TaskTerminator::Terminate)?;
        let after = self.state(TaskTerminator::Terminate)?;
        let latch = self.state(TaskTerminator::Terminate)?;
        self.terminate(TaskTerminator::Branch {
            condition,
            then_state: body_entry,
            else_state: after,
        })?;
        self.loops.push(LoopContext {
            break_target: after,
            continue_target: latch,
            retained_depth: self.scopes.len(),
            has_continue: false,
            finally_depth: self.finalies.len(),
        });
        let end = self.lower_bound_arm(body, body_entry, depth + 1, Some((name, counter)))?;
        let context = self.loops.pop().expect("loop context exists");
        if let Some(end) = end {
            self.function.states[end.0].terminator = TaskTerminator::Jump { target: latch };
        }
        if end.is_some() || context.has_continue {
            self.current = Some(latch);
            // The lexical body has already drained its Tasks and dropped its
            // owned locals. Reassigning its visible variable never changes
            // this hidden counter or the captured bound. Since counter < limit
            // and limit <= INT64_MAX, this increment cannot overflow.
            let next = self.slot(value_slot(IrType::Int))?;
            self.emit(TaskOp::Binary {
                dst: next,
                op: TaskBinaryOp::Add,
                left: counter,
                right: one,
            })?;
            self.emit(TaskOp::Copy {
                dst: counter,
                src: next,
            })?;
            let cleanup = self.cleanup_state()?;
            self.budget.analysis(1, span)?;
            self.terminate(TaskTerminator::Suspend {
                resume: header,
                cleanup,
            })?;
        }
        self.current = Some(after);
        Ok(())
    }

    fn lower_array_for(
        &mut self,
        name: &str,
        iterable: &Expr,
        source: SlotId,
        body: &'a [Stmt],
        span: Span,
        depth: usize,
    ) -> KuResult<()> {
        let TaskSlotType::Value {
            ty: IrType::Array(element),
            ..
        } = &self.function.slots[source.0].ty
        else {
            unreachable!("validated array");
        };
        let element = element.as_ref().clone();
        self.budget.analysis(1, span)?;
        let scope = TaskScopeId(self.next_scope);
        self.next_scope += 1;
        self.scopes.push(scope);
        self.locals.push(LocalScope::default());
        self.emit(TaskOp::ScopeEnter {
            scope,
            tasks: Vec::new(),
        })?;
        let named_result =
            matches!(&element, IrType::Result(_)) && matches!(iterable.kind, ExprKind::Variable(_));
        let snapshot = if named_result {
            source
        } else {
            self.slot(self.function.slots[source.0].ty.clone())?
        };
        if named_result {
            // Read one active payload at a time, preserving both the source
            // and any subsequent iteration. Never snapshot the entire vector.
            self.iterated_results.push(source);
        } else if task::frame_array(&element) || task::local_map_element(&element) {
            // Array literals, successful Result extraction and explicit clone
            // all produce a fresh owner. Never consume a named row set here.
            self.emit(TaskOp::Move {
                dst: snapshot,
                src: source,
            })?;
        } else {
            self.emit(TaskOp::ArrayClone {
                dst: snapshot,
                src: source,
            })?;
            if !matches!(iterable.kind, ExprKind::Variable(_)) {
                self.emit(TaskOp::Drop { slot: source })?;
            }
        }
        let limit = self.slot(value_slot(IrType::Int))?;
        self.emit(TaskOp::ArrayLen {
            dst: limit,
            src: snapshot,
        })?;
        let counter = self.constant(TaskConstant::Int(0), IrType::Int)?;
        let one = self.constant(TaskConstant::Int(1), IrType::Int)?;
        let header = self.state(TaskTerminator::Terminate)?;
        self.terminate(TaskTerminator::Jump { target: header })?;
        self.current = Some(header);
        let condition = self.slot(value_slot(IrType::Bool))?;
        self.emit(TaskOp::Binary {
            dst: condition,
            op: TaskBinaryOp::Less,
            left: counter,
            right: limit,
        })?;
        let body_entry = self.state(TaskTerminator::Terminate)?;
        let after = self.state(TaskTerminator::Terminate)?;
        let latch = self.state(TaskTerminator::Terminate)?;
        self.terminate(TaskTerminator::Branch {
            condition,
            then_state: body_entry,
            else_state: after,
        })?;
        self.current = Some(body_entry);
        let item = self.slot(value_slot(element))?;
        self.emit(if named_result {
            TaskOp::ArrayRead {
                dst: item,
                array: snapshot,
                index: counter,
            }
        } else {
            TaskOp::ArrayTake {
                dst: item,
                array: snapshot,
                index: counter,
            }
        })?;
        self.loops.push(LoopContext {
            break_target: after,
            continue_target: latch,
            retained_depth: self.scopes.len(),
            has_continue: false,
            finally_depth: self.finalies.len(),
        });
        let end = self.lower_bound_arm(body, body_entry, depth + 1, Some((name, item)))?;
        if named_result {
            self.iterated_results.pop();
        }
        let context = self.loops.pop().expect("loop context exists");
        if let Some(end) = end {
            self.function.states[end.0].terminator = TaskTerminator::Jump { target: latch };
        }
        if end.is_some() || context.has_continue {
            self.current = Some(latch);
            let next = self.slot(value_slot(IrType::Int))?;
            self.emit(TaskOp::Binary {
                dst: next,
                op: TaskBinaryOp::Add,
                left: counter,
                right: one,
            })?;
            self.emit(TaskOp::Copy {
                dst: counter,
                src: next,
            })?;
            let cleanup = self.cleanup_state()?;
            self.budget.analysis(1, span)?;
            self.terminate(TaskTerminator::Suspend {
                resume: header,
                cleanup,
            })?;
        }
        self.current = Some(after);
        self.drain_scope(scope)?;
        self.locals.pop();
        self.scopes.pop();
        Ok(())
    }

    fn lower_while(
        &mut self,
        condition: &Expr,
        body: &'a [Stmt],
        span: Span,
        depth: usize,
    ) -> KuResult<()> {
        if depth >= 32 {
            return Err(unsupported("statement nesting beyond 32 Task levels", span));
        }
        // Reenter before evaluating any condition operand, not at an Await
        // ready edge or the final bool Branch. The preheader runs only once.
        let header = self.state(TaskTerminator::Terminate)?;
        self.terminate(TaskTerminator::Jump { target: header })?;
        self.current = Some(header);
        let condition_expr = condition;
        let condition = self.expression(condition_expr, depth + 1)?;
        let before_facts = self.nullable_facts.clone();
        if self.function.slots[condition.0].ty != value_slot(IrType::Bool) {
            return Err(unsupported("non-bool while conditions", span));
        }
        let body_entry = self.state(TaskTerminator::Terminate)?;
        let after = self.state(TaskTerminator::Terminate)?;
        let latch = self.state(TaskTerminator::Terminate)?;
        // Await, ? and short circuit may have replaced current. Only their
        // actual successful endpoint decides whether this iteration enters.
        self.terminate(TaskTerminator::Branch {
            condition,
            then_state: body_entry,
            else_state: after,
        })?;
        self.loops.push(LoopContext {
            break_target: after,
            continue_target: latch,
            retained_depth: self.scopes.len(),
            has_continue: false,
            finally_depth: self.finalies.len(),
        });
        self.nullable_condition(condition_expr, true);
        let end = self.lower_arm(body, body_entry, depth + 1)?;
        let context = self.loops.pop().expect("loop context exists");
        if let Some(end) = end {
            self.function.states[end.0].terminator = TaskTerminator::Jump { target: latch };
        }
        if end.is_some() || context.has_continue {
            // A nonempty body's endpoint follows its real ScopeDrain and
            // local Value drops. An empty body still needs this forced yield.
            let cleanup = self.cleanup_state()?;
            self.budget.analysis(1, span)?;
            self.function.states[latch.0].terminator = TaskTerminator::Suspend {
                resume: header,
                cleanup,
            };
        }
        self.current = Some(after);
        self.nullable_facts = before_facts
            .into_iter()
            .filter(|(slot, fact)| self.nullable_facts.get(slot) == Some(fact))
            .collect();
        Ok(())
    }

    fn lower_if(
        &mut self,
        condition: &Expr,
        then_branch: &'a [Stmt],
        else_branch: &'a [Stmt],
        span: Span,
        depth: usize,
    ) -> KuResult<()> {
        if depth >= 32 {
            return Err(unsupported("statement nesting beyond 32 Task levels", span));
        }
        let condition_expr = condition;
        let condition = self.expression(condition_expr, depth + 1)?;
        let before_facts = self.nullable_facts.clone();
        if self.function.slots[condition.0].ty != value_slot(IrType::Bool) {
            return Err(unsupported("non-bool if conditions", span));
        }
        let then_state = self.state(TaskTerminator::Terminate)?;
        let else_state = self.state(TaskTerminator::Terminate)?;
        // Condition lowering may have changed current through Await, ? or
        // short circuit. Only its actual endpoint owns this Branch.
        self.terminate(TaskTerminator::Branch {
            condition,
            then_state,
            else_state,
        })?;
        self.nullable_condition(condition_expr, true);
        let then_end = self.lower_arm(then_branch, then_state, depth + 1)?;
        let then_facts = self.nullable_facts.clone();
        self.nullable_facts = before_facts.clone();
        self.nullable_condition(condition_expr, false);
        let else_end = self.lower_arm(else_branch, else_state, depth + 1)?;
        let else_facts = self.nullable_facts.clone();
        self.nullable_facts = match (then_end.is_some(), else_end.is_some()) {
            (true, true) => then_facts
                .into_iter()
                .filter(|(slot, fact)| else_facts.get(slot) == Some(fact))
                .collect(),
            (true, false) => then_facts,
            (false, true) => else_facts,
            _ => before_facts,
        };
        if then_end.is_none() && else_end.is_none() {
            self.current = None;
            return Ok(());
        }
        let join = self.state(TaskTerminator::Terminate)?;
        for end in [then_end, else_end].into_iter().flatten() {
            self.function.states[end.0].terminator = TaskTerminator::Jump { target: join };
        }
        self.current = Some(join);
        Ok(())
    }

    fn lower_arm(
        &mut self,
        body: &'a [Stmt],
        entry: StateId,
        depth: usize,
    ) -> KuResult<Option<StateId>> {
        self.lower_bound_arm(body, entry, depth, None)
    }

    fn lower_bound_arm(
        &mut self,
        body: &'a [Stmt],
        entry: StateId,
        depth: usize,
        binding: Option<(&str, SlotId)>,
    ) -> KuResult<Option<StateId>> {
        self.current = Some(entry);
        if body.is_empty() && binding.is_none() {
            return Ok(self.current.take());
        }
        if self.protected {
            self.locals.push(LocalScope::default());
            if let Some((name, source)) = binding {
                let destination = self.copy_or_move(source)?;
                self.locals
                    .last_mut()
                    .expect("protected body scope")
                    .insert(name.to_owned(), destination);
            }
            self.lower_block(body, depth)?;
            self.locals.pop();
            return Ok(self.current.take());
        }
        // IDs are dense declaration order, not the slot interval of an arm:
        // descendants have their own disjoint ownership mask.
        self.budget.analysis(1, self.span)?;
        let scope = TaskScopeId(self.next_scope);
        self.next_scope += 1; // Bounded by generated states/operations.
        self.scopes.push(scope);
        self.locals.push(LocalScope::default());
        let enter_op = self.function.states[entry.0].operations.len();
        self.emit(TaskOp::ScopeEnter {
            scope,
            tasks: Vec::new(),
        })?;
        if let Some((name, source)) = binding {
            self.budget.text(name.len(), self.span)?;
            let destination = self.copy_or_move(source)?;
            self.stable_slots[destination.0] = true;
            self.locals
                .last_mut()
                .expect("body scope exists")
                .insert(name.to_owned(), destination);
        }
        self.lower_block(body, depth)?;
        // Finish membership from already-lowered slot provenance. Reserve work
        // before every possible push; never evaluate a statement a second time.
        let mut tasks = Vec::new();
        self.budget.analysis(self.function.slots.len(), self.span)?;
        for (index, slot) in self.function.slots.iter().enumerate() {
            if self.slot_owners[index] == Some(scope)
                && matches!(slot.ty, TaskSlotType::Task { .. })
            {
                self.budget.analysis(1, self.span)?;
                tasks.push(SlotId(index));
            }
        }
        self.function.states[entry.0].operations[enter_op] = TaskOp::ScopeEnter { scope, tasks };
        if self.current.is_some() {
            self.drain_scope(scope)?;
        }
        self.locals.pop();
        self.scopes.pop();
        Ok(self.current.take())
    }

    fn lower(mut self, declaration: &'a FnDecl) -> KuResult<TaskFunction> {
        self.lower_block(&declaration.body, 0)?;
        if self.current.is_some() {
            return Err(unsupported(
                "an async body without an explicit Result return or fail",
                declaration.span,
            ));
        }
        // A nonlocal exit may precede another arm's local declarations. Finish
        // each lexical drop mask only after all slots and birth scopes exist.
        for (state, scope) in std::mem::take(&mut self.scope_drop_states) {
            let following = std::mem::take(&mut self.function.states[state.0].operations);
            self.budget.analysis(self.function.slots.len(), self.span)?;
            for index in (0..self.function.slots.len()).rev() {
                if self.slot_owners[index] == Some(scope)
                    && owned_value(&self.function.slots[index].ty)
                {
                    self.emit_at(
                        state,
                        TaskOp::DropIfInit {
                            slot: SlotId(index),
                        },
                    )?;
                }
            }
            self.function.states[state.0].operations.extend(following);
        }
        for state in std::mem::take(&mut self.cleanup_exits) {
            for index in (0..self.function.slots.len()).rev() {
                let slot = SlotId(index);
                if owned_value(&self.function.slots[index].ty) {
                    self.emit_at(state, TaskOp::DropIfInit { slot })?;
                }
            }
        }
        let span = self.span;
        task::compact_source_scalar_slots(&mut self.function, &self.stable_slots, &mut |units| {
            self.budget.analysis(units, span)
        })?;
        Ok(self.function)
    }
}

impl FunctionLowerer<'_> {
    #[inline(never)]
    fn time_scalar_call(
        &mut self,
        method: task::TaskTime,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        let (count, input, output) = method.signature();
        if args.len() != count {
            return Err(unsupported(
                "incorrect argument count for a scalar time operation",
                span,
            ));
        }
        let mut values = [None; 2];
        for (arg, slot) in args.iter().zip(&mut values) {
            let value = self.expression(arg, depth + 1)?;
            if self.function.slots[value.0].ty != value_slot(input.clone()) {
                let message = if task::local_time_type(&input) {
                    "expected a native Time value"
                } else {
                    "expected an integer time argument"
                };
                return Err(unsupported(message, arg.span));
            }
            // Evaluate left-to-right and keep the first argument across any
            // await in the second. Never store a pointer into a suspended frame.
            *slot = Some(self.copy_or_move(value)?);
        }
        let dst = self.slot(value_slot(output))?;
        self.emit(TaskOp::Collection {
            dst,
            source: values[0],
            other: values[1],
            operation: TaskCollectionOperation::Time(method),
        })?;
        Ok(dst)
    }

    #[inline(never)]
    fn math_call(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        let index = crate::stdlib::math::OPERATIONS
            .iter()
            .position(|&(op, n)| op == name && args.len() == n)
            .and_then(|i| u8::try_from(i).ok())
            .ok_or_else(|| unsupported("unknown math method or incorrect arity", span))?;
        let source = args
            .first()
            .map(|e| self.expression(e, depth + 1))
            .transpose()?;
        let other = args
            .get(1)
            .map(|e| self.expression(e, depth + 1))
            .transpose()?;
        let output = if matches!(name, "is_nan" | "is_finite") {
            IrType::Bool
        } else {
            IrType::Float
        };
        let dst = self.slot(value_slot(output))?;
        self.emit(TaskOp::Collection {
            dst,
            source,
            other,
            operation: TaskCollectionOperation::Math(index),
        })?;
        Ok(dst)
    }
}
