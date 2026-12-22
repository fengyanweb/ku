//! Non-escaping maps. Callback locals live in the existing Task, never in a
//! heap environment. Managed result vectors expose only their initialized
//! prefix, including on cancellation between iterations.
use super::*;

impl FunctionLowerer<'_> {
    /// Scalar object literals in an array have a statically checked layout.
    /// Materialize fields once in source order, then arrange the owned slots
    /// in canonical order. A Task record gives them a typed move, drop and
    /// budget traversal without allocating a dynamic object per element.
    #[inline(never)]
    pub(super) fn map_element_expression(&mut self, expr: &Expr, depth: usize) -> KuResult<SlotId> {
        use crate::ir::{IrFieldLayout, IrStructLayout};
        let ExprKind::ObjectLiteral { fields } = &expr.kind else {
            return self.expression(expr, depth);
        };
        self.budget.expression(depth, expr.span)?;
        if fields.is_empty() || fields.len() > 64 {
            return Err(unsupported(
                "an array object needs 1 to 64 fields",
                expr.span,
            ));
        }
        self.budget.analysis(fields.len(), expr.span)?;
        let mut values = std::collections::BTreeMap::new();
        for (key, field) in fields {
            self.budget.text(key.len(), field.span)?;
            if key.is_empty()
                || !key.bytes().enumerate().all(|(i, c)| {
                    c == b'_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit())
                })
            {
                return Err(unsupported(
                    "anonymous array object keys must be identifiers in a Task",
                    field.span,
                ));
            }
            let input = self.map_element_expression(field, depth + 1)?;
            let TaskSlotType::Value {
                ty,
                borrowed: false,
            } = &self.function.slots[input.0].ty
            else {
                return Err(unsupported(
                    "an object array field must be an owned value",
                    field.span,
                ));
            };
            let ty = ty.clone();
            if values
                .insert(key, (ty, self.copy_or_move(input)?))
                .is_some()
            {
                return Err(unsupported("duplicate array object field", field.span));
            }
        }
        let mut shape = Vec::with_capacity(values.len());
        let mut elements = Vec::with_capacity(values.len());
        for (offset, (key, (ty, slot))) in values.into_iter().enumerate() {
            shape.push(IrFieldLayout {
                name: key.clone(),
                ty,
                offset,
                is_async_callable: false,
            });
            elements.push(slot);
        }
        self.budget.analysis(
            shape.len().saturating_mul(self.map_layouts.len()),
            expr.span,
        )?;
        let name = if let Some(index) = self
            .map_layouts
            .iter()
            .find(|&&i| self.layouts.structs[i].fields == shape)
        {
            self.layouts.structs[*index].name.clone()
        } else {
            // Structural layouts must never alias a user's nominal type.
            let names = &self.layouts.structs;
            self.budget.analysis(names.len(), expr.span)?;
            let mut ordinal = names.len();
            let name = loop {
                self.budget.analysis(names.len() + 1, expr.span)?;
                let candidate = records::record_name(&format!("__anon_{ordinal}"));
                if !names.iter().any(|l| l.name == candidate) {
                    break candidate;
                }
                ordinal += 1;
            };
            self.map_layouts.push(names.len());
            self.layouts.structs.push(IrStructLayout {
                name: name.clone(),
                fields: shape,
            });
            if !task::record_layout_supported(self.layouts, &name) {
                return Err(unsupported(
                    "unsupported anonymous array object layout",
                    expr.span,
                ));
            }
            name
        };
        let dst = self.slot(value_slot(IrType::Named(name)))?;
        self.emit(TaskOp::RecordMake { dst, elements })?;
        Ok(dst)
    }

    #[inline(never)]
    pub(super) fn map_object_index(
        &mut self,
        source: SlotId,
        target: &Expr,
        key: &Expr,
        span: Span,
        depth: usize,
    ) -> KuResult<Option<SlotId>> {
        let TaskSlotType::Value {
            ty: IrType::Named(name),
            ..
        } = &self.function.slots[source.0].ty
        else {
            return Ok(None);
        };
        let Some(layout) = self
            .map_layouts
            .iter()
            .map(|i| &self.layouts.structs[*i])
            .find(|l| l.name == *name)
        else {
            return Ok(None);
        };
        self.budget.analysis(layout.fields.len(), span)?;
        if let ExprKind::Literal(Literal::String(k)) = &key.kind {
            if layout.fields.iter().any(|field| field.name == *k) {
                self.budget.expression(depth + 1, key.span)?;
                self.budget.text(k.len(), key.span)?;
                return self.record_field_expression(target, k, false, span, depth);
            }
        }
        let ty = layout.fields[0].ty.clone();
        if !matches!(ty, IrType::Int | IrType::Str | IrType::Bool | IrType::Null)
            || layout.fields.iter().any(|f| f.ty != ty)
        {
            return Err(unsupported(
                "a dynamic key on an array of mixed-field objects",
                span,
            ));
        }
        let other = self.expression(key, depth + 1)?;
        if self.function.slots[other.0].ty != value_slot(IrType::Str) {
            return Err(unsupported("object key other than str", span));
        }
        let dst = self.slot(value_slot(ty))?;
        self.emit(TaskOp::Collection {
            dst,
            source: Some(source),
            other: Some(other),
            operation: TaskCollectionOperation::MapField,
        })?;
        if !matches!(key.kind, ExprKind::Variable(_)) {
            self.emit(TaskOp::Drop { slot: other })?;
        }
        Ok(Some(dst))
    }

    /// Project through checked indices in source order. Each intermediate
    /// row is a view within one state. The leaf is an independent scalar.
    #[inline(never)]
    pub(super) fn nested_index_read(
        &mut self,
        mut root: &Expr,
        index: &Expr,
        span: Span,
        depth: usize,
    ) -> KuResult<Option<SlotId>> {
        let mut components = Vec::new();
        while let ExprKind::Index { target, index } = &root.kind {
            if components.len() >= task::MAX_ARRAY_LAYERS {
                return Ok(None);
            }
            components.push((index.as_ref(), root.span));
            root = target;
        }
        let ExprKind::Variable(binding) = &root.kind else {
            return Ok(None);
        };
        let Some(mut array) = self.local(binding) else {
            return Ok(None);
        };
        let TaskSlotType::Value { ty, .. } = &self.function.slots[array.0].ty else {
            return Ok(None);
        };
        if task::array_layers(ty) != components.len() + 1 {
            return Ok(None);
        }
        let mut rows = Vec::with_capacity(components.len());
        self.budget
            .expression(depth + components.len() + 1, root.span)?;
        for (i, (component, at)) in components.into_iter().enumerate().rev() {
            self.budget.expression(depth + i + 1, at)?;
            if !self.pure_array_index(component)? {
                return Err(unsupported(
                    "evaluate the index before projecting an array row",
                    component.span,
                ));
            }
            let key = self.expression(component, depth + i + 2)?;
            if self.function.slots[key.0].ty != value_slot(IrType::Int) {
                return Err(unsupported("non-int array row index", component.span));
            }
            let TaskSlotType::Value {
                ty: IrType::Array(item),
                ..
            } = &self.function.slots[array.0].ty
            else {
                return Err(unsupported("invalid array row projection", at));
            };
            let dst = self.slot(TaskSlotType::Value {
                ty: (**item).clone(),
                borrowed: true,
            })?;
            self.emit(TaskOp::ArrayRead {
                dst,
                array,
                index: key,
            })?;
            rows.push((dst, array, key));
            array = dst;
        }
        let dst = self.array_read_slot(root, array, index, span, depth, false)?;
        self.close_map_rows(&rows)?;
        Ok(Some(dst))
    }

    // Only borrow for a non-suspending read. In particular trim can yield,
    // so its owned argument must remain in the normal Task cleanup plan.
    fn string_map_view(&self, mapper: &Expr) -> bool {
        match &mapper.kind {
            ExprKind::Variable(name) if self.local_binding(name).is_none() => self
                .sync_signatures
                .get(name)
                .is_some_and(|f| f.modes == [ParamMode::View] && f.parameters == [IrType::Str]),
            ExprKind::Function { params, body, .. } => {
                let (
                    [param],
                    [Stmt::Return {
                        value: Some(expr), ..
                    }],
                ) = (params.as_slice(), body.as_slice())
                else {
                    return false;
                };
                let ExprKind::Call { callee, args } = &expr.kind else {
                    return false;
                };
                matches!(&callee.kind, ExprKind::Field {target,name}
                    if matches!(&target.kind,ExprKind::Variable(s) if s==&param.name)
                      && matches!(name.as_str(), "len"|"byte_len"|"clone"|"starts_with"|"ends_with"|"index_of"|"split"|"lines"|"chars"|"upper"|"lower")
                      && args.len() <= 1 && args.iter().all(|arg| matches!(arg.kind,ExprKind::Literal(_))))
            }
            _ => false,
        }
    }

    // Row headers are valid in their creating state only. Preserve the
    // immutable root and integer index slots across a nested map's backedge,
    // then project again at the point of use. No child owns the parent buffer.
    fn open_map_rows(&mut self, path: &[(SlotId, SlotId, SlotId)]) -> KuResult<()> {
        for &(dst, array, index) in path {
            self.emit(TaskOp::ArrayRead { dst, array, index })?;
        }
        Ok(())
    }

    fn close_map_rows(&mut self, path: &[(SlotId, SlotId, SlotId)]) -> KuResult<()> {
        for &(dst, _, _) in path.iter().rev() {
            self.emit(TaskOp::Collection {
                dst,
                source: Some(dst),
                other: None,
                operation: TaskCollectionOperation::NullableViewEnd,
            })?;
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn map_expression(
        &mut self,
        object: &Expr,
        mapper: &Expr,
        span: Span,
        depth: usize,
    ) -> KuResult<SlotId> {
        if self.in_finally_body {
            return Err(unsupported("array.map in Task cleanup", span));
        }
        let temporary = !matches!(object.kind, ExprKind::Variable(_));
        let source = self.expression(object, depth + 1)?;
        let TaskSlotType::Value {
            ty: IrType::Array(item),
            borrowed,
        } = &self.function.slots[source.0].ty
        else {
            return Err(unsupported("map requires an array", span));
        };
        let mut path = Vec::new();
        if *borrowed {
            let mut root = source;
            for &(dst, array, index) in self.map_rows.iter().rev() {
                if dst == root {
                    path.push((dst, array, index));
                    root = array;
                }
            }
            if temporary
                || path.is_empty()
                || !matches!(
                    self.function.slots[root.0].ty,
                    TaskSlotType::Value {
                        borrowed: false,
                        ..
                    }
                )
            {
                return Err(unsupported(
                    "map on a borrowed array without an owned root",
                    span,
                ));
            }
            self.budget.analysis(path.len(), span)?;
            path.reverse();
        }
        // Never take an owner out of a named collection. A row view cannot
        // leave the callback or live across a scheduler boundary. An owned
        // string argument uses the same single-element read as xs[i].
        let view = !temporary && (task::frame_array(item) || task::record_type(item))
            || **item == IrType::Str && self.string_map_view(mapper);
        let ty = TaskSlotType::Value {
            ty: (**item).clone(),
            borrowed: view,
        };
        let row_view = view && task::frame_array(item);
        let take = !view && path.is_empty() && (temporary || copy_value(&ty));
        let limit = self.slot(value_slot(IrType::Int))?;
        self.emit(TaskOp::ArrayLen {
            dst: limit,
            src: source,
        })?;
        let counter = self.constant(TaskConstant::Int(0), IrType::Int)?;
        let one = self.constant(TaskConstant::Int(1), IrType::Int)?;
        self.stable_slots[counter.0] = true;
        let start = self.current.take();
        let header = self.state(TaskTerminator::Terminate)?;
        let step = self.state(TaskTerminator::Terminate)?;
        let after = self.state(TaskTerminator::Terminate)?;
        self.current = Some(header);
        let condition = self.slot(value_slot(IrType::Bool))?;
        self.emit(TaskOp::Binary {
            dst: condition,
            op: TaskBinaryOp::Less,
            left: counter,
            right: limit,
        })?;
        self.terminate(TaskTerminator::Branch {
            condition,
            then_state: step,
            else_state: after,
        })?;
        self.current = Some(step);
        let iteration = self.function.slots.len();
        let item = self.slot(ty)?;
        self.open_map_rows(&path)?;
        self.emit(if take {
            TaskOp::ArrayTake {
                dst: item,
                array: source,
                index: counter,
            }
        } else {
            TaskOp::ArrayRead {
                dst: item,
                array: source,
                index: counter,
            }
        })?;
        if !view {
            self.close_map_rows(&path)?;
        }
        if row_view {
            self.map_rows.push((item, source, counter));
        }
        let value = match &mapper.kind {
            ExprKind::Function {
                params,
                body,
                return_type,
            } => {
                let (
                    [p],
                    [updates @ .., Stmt::Return {
                        value: Some(expr), ..
                    }],
                ) = (params.as_slice(), body.as_slice())
                else {
                    return Err(unsupported(
                        "Task map needs a single expression callback or a named function",
                        mapper.span,
                    ));
                };
                // The callback runs immediately in its lexical scope. Use
                // ordinary Task lowering, including text, math, aggregate
                // constructors and checked calls. Never replace an owner
                // captured by the loop, especially its input collection.
                if updates.len() > 16 {
                    return Err(unsupported("more than 16 Task map updates", mapper.span));
                }
                self.budget.text(p.name.len(), p.span)?;
                let mut bindings = LocalScope::default();
                bindings.insert(p.name.clone(), item);
                self.locals.push(bindings);
                // A callback's ? propagates to *that element's* Result. Keep
                // the surrounding Task and any outer catch handler untouched.
                let fallible = matches!(return_type, Some(TypeName::Result(_)));
                if fallible {
                    let error = self.slot(value_slot(super::super::error_ir_type()))?;
                    let target = self.state(TaskTerminator::Terminate)?;
                    self.handlers.push(ErrorHandler {
                        target,
                        error,
                        retained_depth: self.scopes.len(),
                        used: false,
                        finally_depth: self.finalies.len(),
                    });
                }
                for update in updates {
                    let Stmt::Assign { name, value, span } = update else {
                        return Err(unsupported("Task map callback statement", mapper.span));
                    };
                    self.budget.text(name.len(), *span)?;
                    let Some(dst) = self
                        .local(name)
                        .filter(|dst| copy_value(&self.function.slots[dst.0].ty))
                    else {
                        return Err(unsupported("Task map update of a non-Copy capture", *span));
                    };
                    let src = self.expression(value, depth + 1)?;
                    if self.function.slots[src.0].ty != self.function.slots[dst.0].ty {
                        return Err(unsupported("Task map capture assignment type", *span));
                    }
                    self.nullable_facts.remove(&dst);
                    if src != dst {
                        self.emit(TaskOp::Copy { dst, src })?;
                    }
                }
                let mut result = self.map_element_expression(expr, depth + 1)?;
                self.locals.pop();
                if let Some(ty @ TypeName::Union(_)) = return_type {
                    let ty = value_type(ty, mapper.span, self.layouts)?;
                    result = self.nullable_coerce(result, &value_slot(ty))?;
                }
                if fallible {
                    let handler = self.handlers.pop().expect("Task map callback boundary");
                    if handler.used {
                        let ty = self.function.slots[result.0].ty.clone();
                        if !matches!(
                            ty,
                            TaskSlotType::Value {
                                ty: IrType::Result(_),
                                borrowed: false
                            }
                        ) {
                            return Err(unsupported(
                                "Task map error propagation requires a Result element",
                                mapper.span,
                            ));
                        }
                        let output = self.slot(ty)?;
                        let join = self.state(TaskTerminator::Terminate)?;
                        self.emit(TaskOp::Move {
                            dst: output,
                            src: result,
                        })?;
                        self.terminate(TaskTerminator::Jump { target: join })?;
                        self.current = Some(handler.target);
                        self.emit(TaskOp::WrapError {
                            dst: output,
                            src: handler.error,
                        })?;
                        self.terminate(TaskTerminator::Jump { target: join })?;
                        self.current = Some(join);
                        result = output;
                    }
                }
                result
            }
            ExprKind::Variable(name) if view && self.local_binding(name).is_none() => {
                let Some(signature) = self.sync_signatures.get(name).cloned() else {
                    return Err(unsupported(
                        "borrowed Task map callback signature",
                        mapper.span,
                    ));
                };
                if signature.modes != [ParamMode::View]
                    || signature.parameters != [IrType::Str]
                    || !task::sync_call_result_type(&signature.result)
                {
                    return Err(unsupported(
                        "borrowed Task map callback signature",
                        mapper.span,
                    ));
                }
                self.budget.text(name.len(), mapper.span)?;
                let dst = self.slot(value_slot(signature.result.clone()))?;
                self.emit(TaskOp::SyncCall {
                    dst,
                    callsite: mapper.span,
                    function: signature.function,
                    name: name.clone(),
                    parameters: signature.parameters,
                    result: signature.result,
                    arguments: vec![item],
                    string_views: 1,
                })?;
                dst
            }
            ExprKind::Variable(_) => {
                // The NUL sentinel cannot shadow a source identifier.
                let hidden = "\0map-element";
                let mut locals = LocalScope::default();
                locals.insert(hidden.into(), item);
                self.locals.push(locals);
                let arg = Expr::new(ExprKind::Variable(hidden.into()), span);
                let r = self.call_expression(mapper, &[arg], span, depth + 1);
                self.locals.pop();
                r?
            }
            _ => {
                return Err(unsupported(
                    "use a named or lexical callback in a Task map",
                    mapper.span,
                ))
            }
        };
        let TaskSlotType::Value {
            ty: element,
            borrowed: false,
        } = &self.function.slots[value.0].ty
        else {
            return Err(unsupported(
                "Task map result must be a value owned by the callback",
                mapper.span,
            ));
        };
        if row_view {
            self.map_rows.pop();
        }
        let output = IrType::Array(Box::new(element.clone()));
        if !task::stored_array(&output) {
            return Err(unsupported(
                &format!("Task map result element {element:?}"),
                mapper.span,
            ));
        }
        if value.0 < iteration && owned_value(&self.function.slots[value.0].ty) {
            return Err(unsupported(
                "Task map cannot consume a captured owner repeatedly",
                mapper.span,
            ));
        }
        let dst = self.slot(value_slot(output))?;
        let tail = self.current.take();
        self.current = start;
        self.emit(TaskOp::Collection {
            dst,
            source: Some(source),
            other: None,
            operation: TaskCollectionOperation::MapBuffer,
        })?;
        self.close_map_rows(&path)?;
        self.terminate(TaskTerminator::Jump { target: header })?;
        self.current = tail;
        self.emit(TaskOp::ArrayStore {
            array: dst,
            index: counter,
            value,
        })?;
        // In reverse creation order, release only callback temporaries.
        // Moved results have already relinquished their initialization bit.
        for index in (iteration..dst.0).rev() {
            if index != value.0 && owned_value(&self.function.slots[index].ty) {
                self.emit(TaskOp::DropIfInit {
                    slot: SlotId(index),
                })?;
            }
        }
        if view {
            self.emit(TaskOp::Collection {
                dst: item,
                source: Some(item),
                other: None,
                operation: TaskCollectionOperation::NullableViewEnd,
            })?;
            self.close_map_rows(&path)?;
        }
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
        self.terminate(TaskTerminator::Suspend {
            resume: header,
            cleanup,
        })?;
        self.current = Some(after);
        self.open_map_rows(&path)?;
        if temporary {
            self.emit(TaskOp::Drop { slot: source })?;
        }
        Ok(dst)
    }
}
