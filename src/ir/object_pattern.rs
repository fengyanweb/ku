use super::*;

mod module_projection;
use crate::ast::{ObjectDestructureBinding, ObjectDestructureRest};

fn tagged_type() -> IrType {
    IrType::Named("__ku_value".into())
}

impl FunctionLowerer<'_> {
    pub(super) fn native_optional_type(&self, expr: &Expr) -> Option<IrType> {
        self.native_fields
            .optional
            .get(&(std::ptr::from_ref(expr) as usize))
            .map(|ty| lower_type(ty, self.layouts))
    }

    pub(super) fn convert_native_object_value(
        &mut self,
        value: IrExpr,
        ty: IrType,
    ) -> KuResult<IrExpr> {
        if ty == tagged_type() {
            return Ok(value);
        }
        self.emit_temp(intrinsic_expr(
            "__ku_object_pattern_convert",
            vec![value],
            ty,
        ))
    }

    pub(super) fn lower_object_pattern(
        &mut self,
        bindings: &[ObjectDestructureBinding],
        rest: Option<&ObjectDestructureRest>,
        value: &Expr,
        span: Span,
    ) -> KuResult<()> {
        if rest.is_none()
            && self.is_http_module_root(value)
            && bindings
                .iter()
                .all(|b| matches!(b.field.as_str(), "code" | "status"))
        {
            return self.lower_module_projection(bindings);
        }
        let layouts = self.layouts;
        let value = if matches!(self.static_place_type(value), Some(IrType::Named(ref name))
            if layouts.structs.iter().any(|layout| layout.name == *name))
        {
            // This is a consuming pattern, so a nested named field can move
            // from its place instead of cloning as a value-position read.
            self.lower_field_target(value)?
        } else {
            self.lower_expr(value)?
        };
        let named_layout = match &value.ty {
            IrType::Named(name) if !ir_expr_is_borrowed(&value) => {
                layouts.structs.iter().find(|layout| layout.name == *name)
            }
            _ => None,
        };
        if let Some(layout) = named_layout {
            return self.lower_named_object_pattern(bindings, rest, value, &layout.fields);
        }
        if !matches!(&value.ty, IrType::Named(name)
            if matches!(name.as_str(), "__ku_object" | "__ku_http_client_config" | "__ku_http_headers")
                || http_constant_object_table(name).is_some())
            || ir_expr_is_borrowed(&value)
        {
            return Err(KuError::runtime(
                "native object destructuring requires an owned object",
                span,
            ));
        }
        let source = self.emit_temp(value)?;
        let pending_start = self.pending_borrow_temporaries.len();
        self.pending_borrow_temporaries
            .push(PendingBorrowTemporary {
                owner: source.clone(),
                error_block: self.try_handlers.last().map(|handler| handler.error_block),
            });

        for binding in bindings {
            let key = IrExpr {
                kind: IrExprKind::Literal(format!("{:?}", binding.field)),
                ty: IrType::Str,
            };
            let take = intrinsic_expr(
                "__ku_object_take_required",
                vec![source.clone(), key.clone()],
                tagged_type(),
            );
            let ty = self
                .native_fields
                .destructured
                .get(&(std::ptr::from_ref(binding) as usize))
                .map_or_else(tagged_type, |ty| lower_type(ty, self.layouts));
            let field = if let Some(default) = &binding.default {
                self.object_pattern_default(&source, key, take, default)?
            } else {
                self.emit_temp(take)?
            };
            if let Some(local) = &binding.local {
                let value = self.convert_native_object_value(field, ty)?;
                self.store_or_define_name(
                    local,
                    value,
                    binding.span,
                    self.binding_is_boxed(local, binding.span),
                )?;
            } else {
                self.emit_borrow_temporary_drop(field)?;
            }
        }
        self.pending_borrow_temporaries.truncate(pending_start);
        if let Some((rest, local)) =
            rest.and_then(|rest| rest.local.as_ref().map(|name| (rest, name)))
        {
            // Drop/move operations for object pointers are identical for the
            // specialized object markers and the ordinary map type.
            let source = IrExpr {
                ty: IrType::Named("__ku_object".into()),
                ..source
            };
            self.store_or_define_name(
                local,
                source,
                rest.span,
                self.binding_is_boxed(local, rest.span),
            )
        } else {
            self.emit_borrow_temporary_drop(source)
        }
    }

    fn lower_named_object_pattern(
        &mut self,
        bindings: &[ObjectDestructureBinding],
        rest: Option<&ObjectDestructureRest>,
        value: IrExpr,
        fields: &[IrFieldLayout],
    ) -> KuResult<()> {
        let source = self.emit_temp(value)?;
        let pending_start = self.pending_borrow_temporaries.len();
        self.pending_borrow_temporaries
            .push(PendingBorrowTemporary {
                owner: source.clone(),
                error_block: self.try_handlers.last().map(|handler| handler.error_block),
            });
        // The pattern consumes the record. Project fields from the owned
        // temporary so the backend moves owned payloads and clears their slots.
        let projection = |field: &IrFieldLayout| IrExpr {
            ty: field.ty.clone(),
            kind: IrExprKind::Field {
                target: Box::new(source.clone()),
                name: field.name.clone(),
            },
        };
        let mut remaining = fields
            .iter()
            .map(|field| (field.name.as_str(), field))
            .collect::<HashMap<_, _>>();
        for binding in bindings {
            let value = if let Some(field) = remaining.remove(binding.field.as_str()) {
                projection(field)
            } else if let Some(default) = &binding.default {
                self.lower_expr(default)?
            } else {
                return Err(KuError::runtime(
                    format!("object has no field '{}'", binding.field),
                    binding.span,
                ));
            };
            if let Some(local) = &binding.local {
                self.store_or_define_name(
                    local,
                    value,
                    binding.span,
                    self.binding_is_boxed(local, binding.span),
                )?;
            } else if ir_type_is_owned(&value.ty) {
                let temporary = self.emit_temp(value)?;
                self.emit_borrow_temporary_drop(temporary)?;
            } else if value.ty == IrType::Void {
                emit_ir_instruction!(self, IrInst::Expr(value));
            }
        }
        if let Some((rest, local)) =
            rest.and_then(|rest| rest.local.as_ref().map(|name| (rest, name)))
        {
            let mut args = Vec::new();
            for field in fields
                .iter()
                .filter(|field| remaining.contains_key(field.name.as_str()))
            {
                args.push(IrExpr {
                    kind: IrExprKind::Literal(format!("{:?}", field.name)),
                    ty: IrType::Str,
                });
                args.push(projection(field));
            }
            let rest_value = self.emit_temp(intrinsic_expr(
                "__ku_object",
                args,
                IrType::Named("__ku_object".into()),
            ))?;
            self.store_or_define_name(
                local,
                rest_value,
                rest.span,
                self.binding_is_boxed(local, rest.span),
            )?;
        }
        self.pending_borrow_temporaries.truncate(pending_start);
        self.emit_borrow_temporary_drop(source)
    }

    fn object_pattern_default(
        &mut self,
        source: &IrExpr,
        key: IrExpr,
        take: IrExpr,
        default: &Expr,
    ) -> KuResult<IrExpr> {
        let name = format!("__ku_object_pattern_{}", self.next_temp_id);
        self.next_temp_id += 1;
        let ty = tagged_type();
        self.locals.insert(name.clone(), ty.clone());
        emit_ir_instruction!(
            self,
            IrInst::Let {
                name: name.clone(),
                ty: ty.clone(),
                value: intrinsic_expr(
                    "__ku_object_pattern_box",
                    vec![IrExpr {
                        kind: IrExprKind::Literal("null".into()),
                        ty: IrType::Null,
                    }],
                    ty.clone()
                ),
            }
        );
        let present = self.next_block("object_key_present")?;
        let missing = self.next_block("object_key_missing")?;
        let join = self.next_block("object_key_ready")?;
        self.current.terminator = IrTerminator::Branch {
            condition: intrinsic_expr(
                "__ku_object_has_key",
                vec![source.clone(), key],
                IrType::Bool,
            ),
            then_block: present,
            else_block: missing,
        };
        self.finish_current()?;

        self.start_block(present, "object_key_present");
        let value = self.emit_temp(take)?;
        emit_ir_instruction!(
            self,
            IrInst::Store {
                target: IrLValue::Local(name.clone()),
                value
            }
        );
        self.current.terminator = IrTerminator::Jump(join);
        self.finish_current()?;

        self.start_block(missing, "object_key_missing");
        let value = self.lower_expr(default)?;
        let value = self.emit_temp(intrinsic_expr(
            "__ku_object_pattern_box",
            vec![value],
            ty.clone(),
        ))?;
        emit_ir_instruction!(
            self,
            IrInst::Store {
                target: IrLValue::Local(name.clone()),
                value
            }
        );
        self.current.terminator = IrTerminator::Jump(join);
        self.finish_current()?;

        self.start_block(join, "object_key_ready");
        Ok(IrExpr {
            kind: IrExprKind::Local(name),
            ty,
        })
    }
}

/// Unproven structural fields may have changed tag through a dynamic key or
/// through a captured cell. Never cast those using the literal's old proof.
/// Walk through live dictionary entries in one operation: intermediate values
/// stay borrowed within the helper. Only the final rvalue can be an owner.
impl FunctionLowerer<'_> {
    fn object_context(&self, source: &Expr) -> Option<&TypeName> {
        self.native_fields
            .object_fields
            .get(&(std::ptr::from_ref(source) as usize))
    }

    fn object_path(&mut self, expr: &Expr) -> KuResult<Option<Vec<IrExpr>>> {
        let mut fields = Vec::new();
        let mut cursor = expr;
        // A string index erases the checker type. Keep walking through pure
        // selectors, so o[key].n can inspect the live child without taking a
        // snapshot of the entire subtree. Never reorder effectful selectors.
        let mut selectors = Vec::new();
        loop {
            let next = match &cursor.kind {
                ExprKind::Field { target, .. } if self.object_context(cursor).is_some() => target,
                ExprKind::Index { target, index }
                    if matches!(index.kind, ExprKind::Literal(_) | ExprKind::Variable(_))
                        && self.static_place_type(index) == Some(IrType::Str) =>
                {
                    target
                }
                _ => break,
            };
            self.budget.borrow_mut().spend(1, cursor.span)?;
            selectors.push(&cursor.kind);
            cursor = next;
        }
        if selectors.is_empty() {
            return Ok(None);
        }
        // Keep nominal runtime records (e.g. HTTP headers, Time) and user
        // structs on their own lowering paths, even if the checker exposes an
        // object-shaped API. Do not traverse cells with an unchecked C load.
        if !matches!(self.borrow_projection_type(cursor), Some(IrType::Named(n)) if n == "__ku_object")
            && !matches!(cursor.kind, ExprKind::ObjectLiteral { .. })
        {
            return Ok(None);
        }
        let base = self.lower_field_target(cursor)?;
        if !matches!(&base.ty, IrType::Named(n) if n == "__ku_object") {
            return Err(KuError::runtime(
                "invalid object path receiver",
                cursor.span,
            ));
        }
        fields.push(base);
        for part in selectors.into_iter().rev() {
            fields.push(match part {
                ExprKind::Field { name, .. } => object_key(name),
                ExprKind::Index { index, .. } => self.lower_expr(index)?,
                _ => unreachable!(),
            });
        }
        Ok(Some(fields))
    }

    pub(super) fn lower_checked_object_path(&mut self, expr: &Expr) -> KuResult<Option<IrExpr>> {
        if self.native_fields.ordinary_object_type(expr).is_some() {
            return Ok(None);
        }
        let Some(args) = self.object_path(expr)? else {
            return Ok(None);
        };
        let value = self.emit_temp(intrinsic_expr("__ku_object_path_read", args, tagged_type()))?;
        Ok(Some(value))
    }

    pub(super) fn is_owned_projection(&self, expr: &Expr, receiver: &IrExpr) -> bool {
        matches!(receiver.kind, IrExprKind::Temp(_))
            && self.native_fields.ordinary_object_type(expr).is_none()
            && self.object_context(expr).is_some()
            && !ir_expr_is_borrowed(receiver)
            && ir_type_is_owned(&receiver.ty)
    }

    pub(super) fn project_object_operand(
        &mut self,
        expr: &Expr,
        value: IrExpr,
    ) -> KuResult<IrExpr> {
        if matches!(&value.ty, IrType::Named(tag) if tag == "__ku_value") {
            if let Some(ty) = self.object_context(expr) {
                return self.convert_native_object_value(value, lower_type(ty, self.layouts));
            }
        }
        Ok(value)
    }

    pub(super) fn project_object_argument(
        &mut self,
        expr: &Expr,
        value: IrExpr,
        expected: Option<&IrType>,
    ) -> KuResult<IrExpr> {
        if !matches!(&value.ty, IrType::Named(tag) if tag == "__ku_value") {
            return Ok(value);
        }
        if expected.is_none()
            && self
                .native_fields
                .typed_projections
                .contains(&(std::ptr::from_ref(expr) as usize))
        {
            return self.project_object_operand(expr, value);
        }
        // Index reads intentionally have no static tag. Consume their owned
        // KuValue only when a concrete primitive is required. In particular
        // leave unconstrained displays and primitive sums tagged.
        if let Some(
            ty @ (IrType::Int | IrType::Float | IrType::Bool | IrType::Str | IrType::Null),
        ) = expected
        {
            if matches!(expr.kind, ExprKind::Index { .. })
                || matches!(self.object_context(expr), Some(TypeName::Custom(n)) if n == "__ku_value")
            {
                return self.convert_native_object_value(value, ty.clone());
            }
        }
        let (Some(expected), Some(checked)) = (expected, self.object_context(expr)) else {
            return Ok(value);
        };
        let checked = lower_type(checked, self.layouts);
        if expected == &checked || matches!(expected, IrType::Nullable(inner) if **inner == checked)
        {
            return self.convert_native_object_value(value, checked);
        }
        Ok(value)
    }

    pub(super) fn lower_nested_object_write(
        &mut self,
        place: &AssignTarget,
        rhs: &IrExpr,
    ) -> KuResult<bool> {
        let receiver = match place {
            AssignTarget::Field { target, .. } | AssignTarget::Index { target, .. } => target,
            AssignTarget::Variable(_) => return Ok(false),
        };
        if !matches!(receiver.kind, ExprKind::Index { .. })
            && !matches!(self.object_context(receiver), Some(TypeName::Custom(n)) if n=="__ku_object" || n=="__ku_value")
        {
            return Ok(false);
        }
        let Some(mut args) = self.object_path(receiver)? else {
            return Ok(false);
        };
        let key = match place {
            AssignTarget::Field { name, .. } => object_key(name),
            AssignTarget::Index { index, .. } => {
                // A bad ancestor must fail before an effectful key expression.
                // Do not keep a raw pointer into any table across that code.
                if !is_pure_append_argument(index, "") {
                    self.emit_temp(intrinsic_expr(
                        "__ku_object_path_validate",
                        args.clone(),
                        IrType::Null,
                    ))?;
                }
                self.lower_expr(index)?
            }
            AssignTarget::Variable(_) => unreachable!(),
        };
        args.push(key);
        self.emit_object_write(args, rhs)?;
        Ok(true)
    }

    pub(super) fn lower_object_compound(
        &mut self,
        place: &AssignTarget,
        op: BinaryOp,
        rhs: &IrExpr,
    ) -> KuResult<bool> {
        let AssignTarget::Field { target, name } = place else {
            return Ok(false);
        };
        let Some(checked) = self
            .native_fields
            .compound_fields
            .get(&(std::ptr::from_ref(place) as usize))
        else {
            return Ok(false);
        };
        let checked = lower_type(checked, self.layouts);
        let mut args = if let Some(args) = self.object_path(target)? {
            args
        } else if matches!(self.static_place_type(target), Some(IrType::Named(n)) if n == "__ku_object")
        {
            vec![self.lower_field_target(target)?]
        } else {
            return Ok(false);
        };
        args.push(object_key(name));
        let raw = self.emit_temp(intrinsic_expr(
            "__ku_object_path_read",
            args.clone(),
            tagged_type(),
        ))?;
        let left = self.convert_native_object_value(raw, checked)?;
        let value = self.emit_temp(IrExpr {
            ty: binary_type(op, &left.ty, &rhs.ty),
            kind: IrExprKind::Binary {
                left: Box::new(left),
                op,
                right: Box::new(rhs.clone()),
            },
        })?;
        self.emit_object_write(args, &value)?;
        Ok(true)
    }

    fn emit_object_write(&mut self, mut args: Vec<IrExpr>, rhs: &IrExpr) -> KuResult<()> {
        let value = self.emit_temp(intrinsic_expr(
            "__ku_object_pattern_box",
            vec![rhs.clone()],
            tagged_type(),
        ))?;
        args.push(value);
        self.emit_temp(intrinsic_expr("__ku_object_path_write", args, IrType::Null))?;
        Ok(())
    }
}

fn object_key(name: &str) -> IrExpr {
    IrExpr {
        kind: IrExprKind::Literal(format!("{name:?}")),
        ty: IrType::Str,
    }
}
