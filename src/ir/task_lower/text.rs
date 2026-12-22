//! Text methods and their standard-module spelling share one checked operation.
//! The verifier rechecks operand and result types even for hand-written IR.
use super::*;
use task::{TaskSpan, TaskText};

impl FunctionLowerer<'_> {
    #[inline(never)]
    pub(super) fn text_call(
        &mut self,
        object: &Expr,
        name: &str,
        args: &[Expr],
        span: Span,
        depth: usize,
    ) -> KuResult<Option<SlotId>> {
        use TaskText::*;
        if matches!(&object.kind,ExprKind::Variable(id) if id=="string" && self.local_binding(id).is_none() && !self.signatures.contains_key(id))
        {
            match (name, args) {
                ("contains", [src, arg]) => {
                    return self
                        .string_contains_expression(src, arg, span, depth)
                        .map(Some)
                }
                ("len" | "byte_len", [src]) => {
                    return self
                        .string_or_callable_method_expression(src, name, span, depth)
                        .map(Some)
                }
                _ => {}
            }
        }
        let op = match name {
            "slice" => Slice,
            "replace" => Replace,
            "trim" => Trim,
            "lower" => Lower,
            "upper" => Upper,
            "split" => Split,
            "lines" => Lines,
            "chars" => Chars,
            "join" => Join,
            "index_of" => IndexOf,
            "starts_with" => StartsWith,
            "ends_with" => EndsWith,
            "parse_int" => ParseInt,
            "parse_float" => ParseFloat,
            _ => return Ok(None),
        };
        let module = if op == Join { "array" } else { "string" };
        let (receiver, tail) = match &object.kind {
            ExprKind::Variable(id)
                if id == module
                    && self.local_binding(id).is_none()
                    && !self.signatures.contains_key(id) =>
            {
                args.split_first()
                    .ok_or_else(|| unsupported("missing text operand", span))?
            }
            _ => (object, args),
        };
        let (input, binary, output) = op.signature();
        if tail.len()
            != if matches!(op, Slice | Replace) {
                2
            } else {
                usize::from(binary)
            }
        {
            return Ok(None);
        }
        if let ExprKind::Variable(id) = &receiver.kind {
            if let Some(s) = self.local(id) {
                if !matches!(&self.function.slots[s.0].ty, TaskSlotType::Value{ty,..} if *ty==input || matches!(ty,IrType::Nullable(n) if **n==input))
                {
                    return Ok(None);
                }
            }
        }
        let first = self.expression(receiver, depth + 1)?;
        if !matches!(&self.function.slots[first.0].ty,TaskSlotType::Value{ty,..} if *ty==input) {
            return Err(unsupported("text operation receiver type", receiver.span));
        }
        // A later call can replace an earlier owner. Reuse the existing
        // evaluation-order rules for read views, including nullable projections.
        if op == Trim
            && !self.in_finally_body
            && self.function.slots[first.0].ty == value_slot(IrType::Str)
        {
            let dst = self.trim_steps(first)?;
            if !matches!(receiver.kind, ExprKind::Variable(_)) {
                self.emit(TaskOp::Drop { slot: first })?;
            }
            return Ok(Some(dst));
        }
        let mut source = first;
        if let Some(argument) = tail.first() {
            if matches!(receiver.kind, ExprKind::Variable(_))
                && (!self.pure_array_index(argument)?
                    || (tail.len() == 2 && !self.pure_array_index(&tail[1])?))
            {
                if input == IrType::Str {
                    source = self.string_search_owner(first, true, receiver.span)?;
                } else {
                    source = self.slot(value_slot(input))?;
                    self.emit(TaskOp::ArrayClone {
                        dst: source,
                        src: first,
                    })?;
                }
            }
        }
        let mut other = tail
            .first()
            .map(|arg| self.expression(arg, depth + 1))
            .transpose()?;
        let dst = self.slot(value_slot(output))?;
        if let [a, b] = tail {
            let mut left = other.ok_or_else(|| unsupported("missing text operand", span))?;
            let mut snapshot = false;
            if op == Replace
                && matches!(a.kind, ExprKind::Variable(_))
                && !self.pure_array_index(b)?
            {
                left = self.string_search_owner(left, true, a.span)?;
                snapshot = true;
            }
            let right = self.expression(b, depth + 1)?;
            self.emit(TaskOp::TextSpan {
                dst,
                source,
                left,
                right,
                kind: if op == Slice {
                    TaskSpan::Slice
                } else {
                    TaskSpan::Replace
                },
            })?;
            if snapshot {
                self.emit(TaskOp::Drop { slot: left })?;
                other = None;
            }
            self.end_nullable_view(right)?;
            if !matches!(b.kind, ExprKind::Variable(_)) {
                self.emit(TaskOp::Drop { slot: right })?;
            }
        } else {
            self.emit(TaskOp::Collection {
                dst,
                source: Some(source),
                other,
                operation: TaskCollectionOperation::Text(op),
            })?;
        }
        for (s, expr) in
            std::iter::once((source, receiver)).chain(other.into_iter().zip(tail.iter()))
        {
            self.end_nullable_view(s)?;
            if (s == source && first != source) || !matches!(expr.kind, ExprKind::Variable(_)) {
                self.emit(TaskOp::Drop { slot: s })?;
            }
        }
        Ok(Some(dst))
    }
}

impl FunctionLowerer<'_> {
    // Persist only one owner and two integer byte counts across a yield.
    // C never retains an interior pointer into a movable frame.
    #[inline(never)]
    fn trim_steps(&mut self, source: SlotId) -> KuResult<SlotId> {
        let left = self.constant(TaskConstant::Int(0), IrType::Int)?;
        let right = self.constant(TaskConstant::Int(0), IrType::Int)?;
        self.stable_slots[left.0] = true;
        self.stable_slots[right.0] = true;
        let done = self.slot(value_slot(IrType::Bool))?;
        let dst = self.slot(value_slot(IrType::Str))?;
        let step = self.state(TaskTerminator::Terminate)?;
        let repeat = self.state(TaskTerminator::Terminate)?;
        let complete = self.state(TaskTerminator::Terminate)?;
        let cleanup = self.cleanup_state()?;
        self.terminate(TaskTerminator::Jump { target: step })?;
        self.current = Some(step);
        self.emit(TaskOp::TextSpan {
            dst: done,
            source,
            left,
            right,
            kind: TaskSpan::TrimStep,
        })?;
        self.terminate(TaskTerminator::Branch {
            condition: done,
            then_state: complete,
            else_state: repeat,
        })?;
        self.function.states[repeat.0].terminator = TaskTerminator::Suspend {
            resume: step,
            cleanup,
        };
        self.current = Some(complete);
        self.emit(TaskOp::TextSpan {
            dst,
            source,
            left,
            right,
            kind: TaskSpan::TrimCopy,
        })?;
        Ok(dst)
    }

    // As in ordinary IR, finish RHS evaluation (including await or error)
    // before reading and committing the current destination.
    #[inline(never)]
    pub(super) fn compound_binding(
        &mut self,
        name: &str,
        op: BinaryOp,
        value: &Expr,
        span: Span,
        depth: usize,
    ) -> KuResult<()> {
        let right = self.expression(value, depth + 1)?;
        let dst = self
            .local(name)
            .ok_or_else(|| unsupported("compound assignment destination", span))?;
        let ty = self.function.slots[dst.0].ty.clone();
        let result = self.slot(ty.clone())?;
        if ty == value_slot(IrType::Str) && op == BinaryOp::Add {
            self.emit(TaskOp::StringConcat {
                dst: result,
                left: dst,
                right,
            })?;
            self.end_nullable_view(right)?;
            if !matches!(value.kind, ExprKind::Variable(_)) {
                self.emit(TaskOp::Drop { slot: right })?;
            }
            self.emit(TaskOp::Drop { slot: dst })?;
            self.emit(TaskOp::Move { dst, src: result })
        } else {
            if !matches!(
                ty,
                TaskSlotType::Value {
                    ty: IrType::Int | IrType::Float,
                    borrowed: false
                }
            ) {
                return Err(unsupported(
                    "compound assignment requires a writable numeric or string local",
                    span,
                ));
            }
            let op = match op {
                BinaryOp::Add => TaskBinaryOp::Add,
                BinaryOp::Subtract => TaskBinaryOp::Subtract,
                BinaryOp::Multiply => TaskBinaryOp::Multiply,
                BinaryOp::Divide => TaskBinaryOp::Divide,
                BinaryOp::Remainder => TaskBinaryOp::Remainder,
                _ => return Err(unsupported("compound operator", span)),
            };
            self.emit(TaskOp::Binary {
                dst: result,
                left: dst,
                right,
                op,
            })?;
            self.emit(TaskOp::Copy { dst, src: result })
        }
    }
}
