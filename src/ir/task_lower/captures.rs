//! Calls of a statically known lexical closure can use the Task's own bindings.

use std::collections::HashMap;
use std::rc::Rc;

use crate::ast::{Expr, ExprKind, Literal, ParamMode, Stmt, TypeName};
use crate::error::KuResult;
use crate::span::Span;

use super::{
    copy_value, task, unsupported, value_slot, value_type, FunctionLowerer, SlotId, TaskSlotType,
};

#[derive(Clone)]
pub(super) enum LocalBinding<'a> {
    Slot(SlotId),
    Closure(Rc<LexicalClosure<'a>>),
}

#[derive(Clone, Default)]
pub(super) struct LocalScope<'a> {
    bindings: HashMap<String, LocalBinding<'a>>,
}

impl<'a> LocalScope<'a> {
    pub(super) fn insert(&mut self, name: String, slot: SlotId) -> Option<LocalBinding<'a>> {
        self.bindings.insert(name, LocalBinding::Slot(slot))
    }

    pub(super) fn get(&self, name: &str) -> Option<&LocalBinding<'a>> {
        self.bindings.get(name)
    }

    pub(super) fn contains_key(&self, name: &str) -> bool {
        self.bindings.contains_key(name)
    }

    pub(super) fn len(&self) -> usize {
        self.bindings.len()
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &String> {
        self.bindings.keys()
    }
}

pub(super) struct LexicalClosure<'a> {
    body: &'a Expr,
    updates: &'a [Stmt],
    parameters: Vec<(&'a str, ParamMode, TaskSlotType)>,
    captures: LocalScope<'a>,
    result: Option<TaskSlotType>,
    nesting: usize,
}

type ClosureSignature<'a> = (&'a [TypeName], &'a [ParamMode], &'a TypeName);

// An immediate call may move an owned string or vector into a frame slot.
// Views of those types need their caller's lifetime and cannot be snapshotted.
fn closure_value(slot: &TaskSlotType) -> bool {
    copy_value(slot)
        || matches!(slot, TaskSlotType::Value { ty, borrowed:false }
        if *ty == crate::ir::IrType::Str || task::frame_array(ty))
}

fn annotation_signature(
    annotation: Option<&TypeName>,
    span: Span,
) -> KuResult<Option<ClosureSignature<'_>>> {
    match annotation {
        None => Ok(None),
        Some(TypeName::Function {
            params,
            param_modes,
            return_type,
            is_async: false,
        }) if params.len() == param_modes.len() && params.len() <= 64 => {
            Ok(Some((params, param_modes, return_type)))
        }
        _ => Err(unsupported("this Task lexical closure signature", span)),
    }
}

impl<'a> FunctionLowerer<'a> {
    pub(super) fn bind_lexical_closure(
        &mut self,
        name: &str,
        annotation: Option<&TypeName>,
        value: &'a Expr,
    ) -> KuResult<()> {
        self.budget.text(name.len(), value.span)?;
        let closure = self.lexical_closure(annotation, value, false)?;
        self.locals
            .last_mut()
            .expect("active closure scope")
            .bindings
            .insert(name.to_owned(), LocalBinding::Closure(closure));
        Ok(())
    }

    /// Static environment conversion for a direct closure-producing function.
    /// Evaluate actuals in caller order, then restrict capture resolution to
    /// the factory's own bindings. Snapshot slots retain their original Task
    /// ownership, so suspension, failure and cancellation use the same live
    /// bits and scope-exit drops as an ordinary local. No escaping C pointer.
    #[inline(never)]
    pub(super) fn factory_closure(
        &mut self,
        value: &Expr,
        depth: usize,
    ) -> KuResult<Option<Rc<LexicalClosure<'a>>>> {
        let ExprKind::Call { callee, args } = &value.kind else {
            return Ok(None);
        };
        let ExprKind::Variable(name) = &callee.kind else {
            return Ok(None);
        };
        let Some((factory, body)) = self.constructors.get(name.as_str()).copied() else {
            return Ok(None);
        };
        if !matches!(body.kind, ExprKind::Function { .. }) || self.local_binding(name).is_some() {
            return Ok(None);
        }
        self.budget.expression(depth, value.span)?;
        self.budget.analysis(factory.params.len() + 1, value.span)?;
        for parameter in &factory.params {
            self.budget.text(parameter.name.len(), parameter.span)?;
        }
        let inputs = self.constructor_inputs(factory, args, value.span, depth)?;
        let caller = std::mem::replace(&mut self.locals, vec![inputs]);
        let closure = self.factory_environment(factory, body, depth);
        let mut factory_scope = std::mem::replace(&mut self.locals, caller);
        let closure = closure?;
        let inputs = factory_scope.pop().expect("factory input scope");
        // An owned argument not captured by the returned function is consumed
        // by the call and must be dropped at return, before a later await.
        for param in factory.params.iter().rev() {
            if !closure.captures.contains_key(&param.name) {
                let Some(LocalBinding::Slot(slot)) = inputs.get(&param.name) else {
                    unreachable!("factory input slot");
                };
                if super::owned_value(&self.function.slots[slot.0].ty) {
                    self.emit(super::TaskOp::DropIfInit { slot: *slot })?;
                }
            }
        }
        Ok(Some(closure))
    }

    /// The environment can also contain scalar locals computed once by a
    /// straight-line factory. Reject branches, borrowed owners and effects.
    fn factory_environment(
        &mut self,
        factory: &'a super::FnDecl,
        body: &'a Expr,
        depth: usize,
    ) -> KuResult<Rc<LexicalClosure<'a>>> {
        self.budget.analysis(factory.body.len(), factory.span)?;
        for stmt in &factory.body[..factory.body.len() - 1] {
            let (name, annotation, value) = match stmt {
                Stmt::VarDecl {
                    name, ty, value, ..
                } => (name, ty.as_ref(), value),
                Stmt::Assign { name, value, .. } => (name, None, value),
                _ => unreachable!("bounded constructor prefix"),
            };
            // Validate each initializer against the bounded closure expression
            // grammar before emitting it. No recursion into another factory.
            self.capture_slots(value, &[])?;
            self.bind(name, annotation, value, value.span, true, depth + 1)?;
            let slot = self.local(name).expect("fresh scalar initializer");
            if !copy_value(&self.function.slots[slot.0].ty) {
                return Err(unsupported("an owning factory local", value.span));
            }
        }
        self.lexical_closure(factory.return_type.as_ref(), body, true)
    }

    fn lexical_closure(
        &mut self,
        annotation: Option<&TypeName>,
        value: &'a Expr,
        factory: bool,
    ) -> KuResult<Rc<LexicalClosure<'a>>> {
        let span = value.span;
        let ExprKind::Function {
            params,
            return_type,
            body,
        } = &value.kind
        else {
            unreachable!("closure literal dispatch")
        };
        let [updates @ .., Stmt::Return {
            value: Some(body), ..
        }] = body.as_slice()
        else {
            return Err(unsupported(
                "a Task lexical closure body other than a single return expression",
                span,
            ));
        };
        let annotated = annotation_signature(annotation, span)?;
        if params.len() > 64 || annotated.is_some_and(|(types, _, _)| types.len() != params.len()) {
            return Err(unsupported("arity of a Task lexical closure", span));
        }
        self.budget.analysis(params.len(), span)?;
        let mut parameters = Vec::with_capacity(params.len());
        for (i, param) in params.iter().enumerate() {
            self.budget.text(param.name.len(), param.span)?;
            let ty = param
                .ty
                .as_ref()
                .or_else(|| annotated.map(|(types, _, _)| &types[i]))
                .ok_or_else(|| unsupported("an untyped Task closure parameter", param.span))?;
            let slot = value_slot(value_type(ty, param.span, self.layouts)?);
            if !closure_value(&slot)
                || (!copy_value(&slot) && param.mode != ParamMode::Owned)
                || annotated
                    .is_some_and(|(types, modes, _)| modes[i] != param.mode || &types[i] != ty)
            {
                return Err(unsupported(
                    "an unsupported or mismatched Task closure parameter",
                    param.span,
                ));
            }
            parameters.push((param.name.as_str(), param.mode, slot));
        }
        let result = annotated
            .map(|(_, _, ret)| ret)
            .or(return_type.as_ref())
            .map(|ty| value_type(ty, span, self.layouts).map(value_slot))
            .transpose()?;
        if result.as_ref().is_some_and(|ty| !closure_value(ty)) {
            return Err(unsupported("this Task lexical closure result type", span));
        }
        let mut captures = self.capture_slots(body, &parameters)?;
        if !updates.is_empty() {
            if !factory || updates.len() > 16 {
                return Err(unsupported(
                    "this sequence of Task closure statements",
                    span,
                ));
            }
            for stmt in updates {
                let Stmt::Assign { name, value, span } = stmt else {
                    return Err(unsupported("this Task closure statement", span));
                };
                self.budget.text(name.len(), *span)?;
                self.budget.analysis(parameters.len() + 1, *span)?;
                let Some(slot) = self.local(name) else {
                    return Err(unsupported("an unknown factory capture", *span));
                };
                // Only private scalar cells, never a caller's variable or a
                // nullable loan. Closure clones reference the very same slot.
                if parameters.iter().any(|(n, _, _)| n == name)
                    || !matches!(
                        self.function.slots[slot.0].ty,
                        TaskSlotType::Value {
                            ty: crate::ir::IrType::Int | crate::ir::IrType::Bool,
                            borrowed: false
                        }
                    )
                {
                    return Err(unsupported("a non-scalar factory capture update", *span));
                }
                captures.insert(name.clone(), slot);
                captures
                    .bindings
                    .extend(self.capture_slots(value, &parameters)?.bindings);
            }
        }
        // Capture only previously bound, immutable lexical call targets.
        // Bound both expansion depth and the depth of the Rc drop chain.
        let nesting = 1 + captures
            .bindings
            .values()
            .filter_map(|binding| match binding {
                LocalBinding::Closure(c) => Some(c.nesting),
                LocalBinding::Slot(_) => None,
            })
            .max()
            .unwrap_or_default();
        if nesting > 16 {
            return Err(unsupported("Task closure chain beyond 16 levels", span));
        }
        Ok(Rc::new(LexicalClosure {
            body,
            updates,
            parameters,
            captures,
            result,
            nesting,
        }))
    }

    pub(super) fn bind_lexical_closure_alias(
        &mut self,
        name: &str,
        annotation: Option<&TypeName>,
        closure: Rc<LexicalClosure<'a>>,
        span: Span,
        depth: usize,
    ) -> KuResult<()> {
        self.budget.expression(depth, span)?;
        if let Some((types, modes, result)) = annotation_signature(annotation, span)? {
            let annotated = value_slot(value_type(result, span, self.layouts)?);
            self.budget.analysis(types.len(), span)?;
            for ((ty, mode), (_, expected_mode, expected)) in
                types.iter().zip(modes).zip(&closure.parameters)
            {
                if mode != expected_mode
                    || &value_slot(value_type(ty, span, self.layouts)?) != expected
                {
                    return Err(unsupported(
                        "a mismatched Task lexical closure parameter",
                        span,
                    ));
                }
            }
            if !closure_value(&annotated)
                || closure.result.as_ref().is_some_and(|ty| ty != &annotated)
                || types.len() != closure.parameters.len()
            {
                return Err(unsupported(
                    "a mismatched Task lexical closure signature",
                    span,
                ));
            }
        }
        self.budget.text(name.len(), span)?;
        // A fresh lexical name refers to the original capture slots. It has
        // no runtime representation and cannot outlive the enclosing scopes.
        self.locals
            .last_mut()
            .expect("active closure scope")
            .bindings
            .insert(name.to_owned(), LocalBinding::Closure(closure));
        Ok(())
    }

    pub(super) fn capture_slots(
        &mut self,
        body: &Expr,
        parameters: &[(&str, ParamMode, TaskSlotType)],
    ) -> KuResult<LocalScope<'a>> {
        let mut captured = LocalScope::default();
        // Bounded source analysis even for an uncalled closure. Pure body
        // expressions use the same checked operations as their Task caller.
        let mut pending = vec![(body, 0usize, false)];
        let mut visited = 0usize;
        while let Some((expression, depth, string_receiver)) = pending.pop() {
            visited += 1;
            if depth > 16 || visited + pending.len() > 64 {
                return Err(unsupported(
                    "Task lexical closure body beyond 16 levels or 64 expressions",
                    expression.span,
                ));
            }
            self.budget.analysis(1, expression.span)?;
            match &expression.kind {
                ExprKind::Literal(
                    Literal::Int(_)
                    | Literal::Float(_)
                    | Literal::Bool(_)
                    | Literal::Null
                    | Literal::String(_),
                ) => {}
                ExprKind::Variable(name) => {
                    self.budget.analysis(parameters.len(), expression.span)?;
                    if parameters.iter().any(|(n, _, _)| n == name) {
                        continue;
                    }
                    let slot = self.local(name).ok_or_else(|| unsupported(&format!("Task lexical closure capture of {name} without an ordinary local binding"), expression.span))?;
                    let ty = &self.function.slots[slot.0].ty;
                    if !matches!(ty, TaskSlotType::Value { ty: inner, borrowed: false }
                        if copy_value(ty)
                            || (string_receiver && inner == &crate::ir::IrType::Str)
                            || task::flat_array(inner)
                            || task::local_rows(inner)
                            || task::record_type(inner)
                            || task::nullable_record(inner)
                            || task::error_type(inner))
                    {
                        return Err(unsupported(
                            &format!("Task lexical closure capture of {name} with this type"),
                            expression.span,
                        ));
                    }
                    self.budget.text(name.len(), expression.span)?;
                    captured.insert(name.clone(), slot);
                }
                ExprKind::Unary { expr, .. }
                | ExprKind::Field { target: expr, .. }
                | ExprKind::OptionalField { target: expr, .. } => {
                    pending.push((expr, depth + 1, false))
                }
                ExprKind::Binary { left, right, .. } => {
                    // Binary string comparisons and concatenation are reads.
                    pending.push((right, depth + 1, true));
                    pending.push((left, depth + 1, true));
                }
                ExprKind::Call { callee, args } if matches!(callee.kind, ExprKind::Variable(_)) => {
                    let ExprKind::Variable(name) = &callee.kind else {
                        unreachable!()
                    };
                    self.budget
                        .analysis(parameters.len() + 1, expression.span)?;
                    let Some(LocalBinding::Closure(closure)) = self.local_binding(name) else {
                        return Err(unsupported(
                            "a non-lexical call inside a Task closure",
                            expression.span,
                        ));
                    };
                    if parameters.iter().any(|(n, _, _)| n == name)
                        || args.len() != closure.parameters.len()
                        || pending.len() + visited + args.len() > 64
                    {
                        return Err(unsupported(
                            "this nested Task closure call",
                            expression.span,
                        ));
                    }
                    let closure = closure.clone();
                    self.budget.text(name.len(), expression.span)?;
                    captured
                        .bindings
                        .insert(name.clone(), LocalBinding::Closure(closure));
                    pending.extend(args.iter().map(|arg| (arg, depth + 1, false)));
                }
                ExprKind::Call { callee, args }
                    if args.len() <= 1
                        && matches!(&callee.kind, ExprKind::Field { name, .. }
                            if matches!(name.as_str(), "len" | "byte_len" | "is_empty")
                                || (!parameters.is_empty() && matches!(name.as_str(),
                                    "trim" | "lower" | "upper" | "split" | "lines" | "chars" |
                                    "starts_with" | "ends_with" | "index_of" | "join"))) =>
                {
                    // Operands are only read. Keep captures in their original
                    // slots; temporaries/results have independent owners.
                    let ExprKind::Field { target, name } = &callee.kind else {
                        unreachable!()
                    };
                    visited += 1;
                    self.budget.analysis(1, callee.span)?;
                    pending.push((target, depth + 2, name != "is_empty"));
                    pending.extend(args.iter().map(|arg| (arg, depth + 1, true)));
                }
                _ => {
                    return Err(unsupported(
                        "calls, suspension or construction inside a Task lexical closure body",
                        expression.span,
                    ))
                }
            }
        }
        Ok(captured)
    }

    /// Temporary function values in make(...)(...) cannot be used again.
    /// Release their private owners now, even in a repeated loop condition.
    #[inline(never)]
    pub(super) fn call_temporary_closure(
        &mut self,
        closure: Rc<LexicalClosure<'a>>,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        let result = self.call_lexical_closure(closure.clone(), args, span, depth)?;
        let mut owners = closure
            .captures
            .bindings
            .values()
            .filter_map(|binding| match binding {
                LocalBinding::Slot(slot) if super::owned_value(&self.function.slots[slot.0].ty) => {
                    Some(*slot)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        owners.sort_unstable_by_key(|slot| slot.0);
        for slot in owners.into_iter().rev() {
            self.emit(super::TaskOp::DropIfInit { slot })?;
        }
        Ok(result)
    }

    #[inline(never)]
    pub(super) fn call_lexical_closure(
        &mut self,
        closure: Rc<LexicalClosure<'a>>,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        if args.len() != closure.parameters.len() {
            return Err(unsupported(
                "mismatched Task lexical closure arguments",
                span,
            ));
        }
        self.budget
            .analysis(closure.captures.len() + args.len(), span)?;
        for name in closure.captures.keys() {
            self.budget.text(name.len(), span)?;
        }
        // Each capture denotes its declaration's exact binding, never the
        // caller's shadow of the name. A field read after Await marks that
        // same owner live in the existing Task liveness plan.
        let mut bindings = closure.captures.clone();
        let mut owners = Vec::new();
        for (arg, (name, _, expected)) in args.iter().zip(&closure.parameters) {
            // Evaluate in the caller's lexical environment and snapshot each
            // scalar now. A later argument may suspend or shadow the name.
            self.budget.text(name.len(), span)?;
            let src = self.direct_argument_expression(arg, expected, depth + 1)?;
            if !self.nullable_argument_matches(src, expected) {
                return Err(unsupported(
                    "a Task lexical closure argument type",
                    arg.span,
                ));
            }
            let input = self.copy_or_move(src)?;
            if super::owned_value(expected) {
                owners.push(input);
            }
            if bindings.insert((*name).to_owned(), input).is_some() {
                return Err(unsupported("duplicate Task closure parameters", arg.span));
            }
        }
        self.locals.push(bindings);
        for stmt in closure.updates {
            let Stmt::Assign { name, value, span } = stmt else {
                unreachable!("checked captured scalar update");
            };
            self.bind(name, None, value, *span, false, depth + 1)?;
        }
        let value = self.expression(closure.body, depth + 1);
        self.locals.pop();
        let mut value = value?;
        if let Some(result) = &closure.result {
            value = self.nullable_coerce(value, result)?;
            if !self.nullable_argument_matches(value, result) {
                return Err(unsupported(
                    "this Task lexical closure return value",
                    closure.body.span,
                ));
            }
        } else if !closure_value(&self.function.slots[value.0].ty) {
            return Err(unsupported(
                "this inferred Task closure return value",
                closure.body.span,
            ));
        }
        if super::owned_value(&self.function.slots[value.0].ty)
            && closure
                .captures
                .bindings
                .values()
                .any(|binding| matches!(binding, LocalBinding::Slot(slot) if *slot == value))
        {
            return Err(unsupported(
                "Task closure cannot move out of a capture",
                closure.body.span,
            ));
        }
        let result = self.copy_or_move(value)?;
        for slot in owners.into_iter().rev() {
            if slot != result {
                self.emit(super::TaskOp::DropIfInit { slot })?;
            }
        }
        Ok(result)
    }
}
