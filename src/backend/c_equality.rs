//! Read-only equality for synchronous typed values. Never compare padding,
//! pointer identity, spare array capacity, or an inactive enum/Result arm.
use super::{
    c_expr, c_ident, c_object_type_name, c_time_prefix, c_time_scalar_name, c_type, c_type_suffix,
    enum_type_name, unsupported, BinaryOp, COutput, IrExpr, IrFieldLayout, IrProgram, IrType,
    KuResult,
};

fn needs_helper(ty: &IrType) -> bool {
    if crate::ir::union::copy_sum(ty) {
        return false;
    }
    match ty {
        IrType::Array(_) | IrType::Result(_) => true,
        IrType::Named(name) => {
            enum_type_name(name).is_some()
                || name == "__ku_error_type"
                || !name.starts_with("__ku_")
                || name.starts_with("__ku_import")
                || name.starts_with("__ku_ns")
        }
        _ => false,
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct Comparison(IrType, IrType);

fn paired_helper(left: &IrType, right: &IrType) -> bool {
    crate::ir::union::tag(left, right).is_some()
        || crate::ir::union::repack(right, left)
        || matches!(
            (left, right),
            (IrType::Array(_), IrType::Array(_))
                | (IrType::Result(_), IrType::Result(_))
                | (IrType::Nullable(_), _)
        )
}

pub(super) fn record(left: &IrType, right: &IrType, types: &mut Vec<Comparison>) {
    if crate::ir::union::name(right).is_some() && crate::ir::union::name(left).is_none() {
        return record(right, left, types);
    }
    if left == right {
        if let IrType::Nullable(inner) = left {
            record(inner, inner, types);
            return;
        }
        if !needs_helper(left) {
            return;
        }
    } else if !paired_helper(left, right) {
        return;
    }
    let pair = Comparison(left.clone(), right.clone());
    if !types.contains(&pair) {
        types.push(pair);
    }
}

fn helper(left: &IrType, right: &IrType) -> KuResult<String> {
    let suffix = c_type_suffix(left)?;
    if left == right {
        Ok(format!("__ku_equal_{suffix}"))
    } else {
        Ok(format!(
            "__ku_equal_pair_{}_{suffix}_{}",
            suffix.len(),
            c_type_suffix(right)?
        ))
    }
}

fn compare_pair(ty: &IrType, peer: &IrType, left: &str, right: &str) -> KuResult<String> {
    if ty == peer {
        compare(ty, left, right)
    } else if paired_helper(ty, peer) {
        Ok(format!("{}({left}, {right})", helper(ty, peer)?))
    } else {
        Err(unsupported(format!(
            "native C equality requires compatible layouts, got {ty} and {peer}"
        )))
    }
}

pub(super) fn expression(left: &IrExpr, op: BinaryOp, right: &IrExpr) -> KuResult<Option<String>> {
    if crate::ir::union::name(&right.ty).is_some() && crate::ir::union::name(&left.ty).is_none() {
        return expression(right, op, left);
    }
    if !matches!(op, BinaryOp::Equal | BinaryOp::NotEqual)
        || !(needs_helper(&left.ty)
            || matches!(left.ty, IrType::Nullable(_))
            || matches!(left.ty, IrType::Closure { .. })
            || matches!(&left.ty, IrType::Named(name) if name == "__ku_object"))
    {
        return Ok(None);
    }
    let test = if right.ty == IrType::Null && crate::ir::union::name(&left.ty).is_some() {
        let tag = crate::ir::union::tag(&left.ty, &right.ty)
            .ok_or_else(|| unsupported("missing null arm"))?;
        format!("({}).tag == {tag}", c_expr(left)?)
    } else {
        compare_pair(&left.ty, &right.ty, &c_expr(left)?, &c_expr(right)?)?
    };
    Ok(Some(if op == BinaryOp::Equal {
        test
    } else {
        format!("(!({test}))")
    }))
}

pub(super) fn compare(ty: &IrType, left: &str, right: &str) -> KuResult<String> {
    Ok(match ty {
        IrType::Int | IrType::Float | IrType::Bool => format!("{left} == {right}"),
        IrType::Null => "true".into(),
        IrType::Str => format!("ku_string_equal({left}, {right})"),
        // Value::Function is unequal to every function, including a clone.
        IrType::Closure { .. } => format!("((void)({left}), (void)({right}), false)"),
        IrType::Named(name) if c_object_type_name(name) => {
            format!("ku_object_equal({left}, {right})")
        }
        IrType::Named(name) if crate::ir::union::tagged_name(name) => {
            format!("ku_value_equal({left}, {right})")
        }
        IrType::Named(name) if c_time_scalar_name(name) => {
            format!("{}_equal({left}, {right})", c_time_prefix(name))
        }
        IrType::Nullable(inner) => {
            // Both operands here are already stable, addressable members.
            let null = format!("__ku_nullable_is_null_{}", c_type_suffix(inner)?);
            let test = compare(inner, &format!("{left}.value"), &format!("{right}.value"))?;
            format!("({null}({left}) ? {null}({right}) : (!{null}({right}) && ({test})))")
        }
        _ if needs_helper(ty) => format!("{}({left}, {right})", helper(ty, ty)?),
        _ => {
            return Err(unsupported(format!(
                "native C structural equality does not support {ty}"
            )))
        }
    })
}

fn signature(ty: &IrType, peer: &IrType) -> KuResult<String> {
    Ok(format!(
        "static bool {}({} left, {} right)",
        helper(ty, peer)?,
        c_type(ty)?,
        c_type(peer)?
    ))
}

fn emit_fields(out: &mut COutput, fields: &[IrFieldLayout], prefix: &str) -> KuResult<()> {
    for field in fields {
        let member = format!("{prefix}{}", c_ident(&field.name));
        let test = compare(
            &field.ty,
            &format!("left.{member}"),
            &format!("right.{member}"),
        )?;
        out.push_str(&format!("    if (!({test})) return false;\n"));
        out.check()?;
    }
    out.push_str("    return true;\n");
    Ok(())
}

fn struct_fields<'a>(program: &'a IrProgram, name: &str) -> KuResult<&'a [IrFieldLayout]> {
    program
        .layouts
        .structs
        .iter()
        .find(|layout| layout.name == name)
        .map(|layout| layout.fields.as_slice())
        .ok_or_else(|| unsupported(format!("unknown equality struct {name}")))
}

fn enum_variants<'a>(
    program: &'a IrProgram,
    name: &str,
) -> KuResult<&'a [crate::ir::IrVariantLayout]> {
    program
        .layouts
        .enums
        .iter()
        .find(|layout| layout.name == name)
        .map(|layout| layout.variants.as_slice())
        .ok_or_else(|| unsupported(format!("unknown equality enum {name}")))
}

pub(super) fn emit(
    out: &mut COutput,
    program: &IrProgram,
    mut types: Vec<Comparison>,
) -> KuResult<()> {
    // Expand only reachable field types, once, in deterministic discovery
    // order. Forward declarations avoid recursively inlining shared layouts.
    let mut next = 0;
    while next < types.len() {
        let Comparison(ty, peer) = types[next].clone();
        next += 1;
        out.push_str(&format!("{};\n", signature(&ty, &peer)?));
        out.check()?;
        match (&ty, &peer) {
            (IrType::Array(inner), IrType::Array(other))
            | (IrType::Result(inner), IrType::Result(other))
            | (IrType::Nullable(inner), IrType::Nullable(other)) => {
                record(inner, other, &mut types)
            }
            (IrType::Nullable(_), IrType::Null) => {}
            (IrType::Nullable(inner), other) => record(inner, other, &mut types),
            (IrType::Named(name), _) if name == "__ku_error_type" => {}
            (IrType::Named(name), _) => {
                if let Some(name) = enum_type_name(name) {
                    for variant in enum_variants(program, name)? {
                        for field in &variant.fields {
                            record(&field.ty, &field.ty, &mut types);
                        }
                    }
                } else {
                    for field in struct_fields(program, name)? {
                        record(&field.ty, &field.ty, &mut types);
                    }
                }
            }
            _ => return Err(unsupported(format!("unsupported equality helper for {ty}"))),
        }
    }

    for Comparison(ty, peer) in &types {
        out.push_str(&format!("{} {{\n", signature(ty, peer)?));
        match (ty, peer) {
            (IrType::Array(inner), IrType::Array(other)) => {
                let test = compare_pair(inner, other, "left.data[i]", "right.data[i]")?;
                out.push_str(&format!(
                    "  if (left.len != right.len) return false;\n  for (size_t i = 0; i < left.len; ++i) {{\n    if (!({test})) return false;\n  }}\n  return true;\n"
                ));
            }
            (IrType::Result(inner), IrType::Result(other)) => {
                let test = compare_pair(inner, other, "left.value", "right.value")?;
                out.push_str(&format!(
                    "  if (left.ok != right.ok) return false;\n  if (left.ok) return {test};\n  return ku_string_equal(left.error.domain, right.error.domain)\n      && ku_string_equal(left.error.code, right.error.code)\n      && ku_string_equal(left.error.message, right.error.message);\n"
                ));
            }
            (IrType::Nullable(inner), other) => {
                // Only read an active payload. Borrow each element in its own
                // representation, without materializing a converted array.
                let null = format!("__ku_nullable_is_null_{}(left)", c_type_suffix(inner)?);
                let test = match other {
                    IrType::Null => null,
                    IrType::Nullable(other) => {
                        let rhs = format!("__ku_nullable_is_null_{}(right)", c_type_suffix(other)?);
                        let test = compare_pair(inner, other, "left.value", "right.value")?;
                        format!("{null} ? {rhs} : (!{rhs} && ({test}))")
                    }
                    other => {
                        let test = compare_pair(inner, other, "left.value", "right")?;
                        format!("!{null} && ({test})")
                    }
                };
                out.push_str(&format!("  return {test};\n"));
            }
            (sum, other) if sum!=other && crate::ir::union::repack(other,sum) => {
                // Match active payloads, not tag numbers across layouts. An
                // equality test must neither transfer nor clone either owner.
                let label=crate::ir::union::name(sum).unwrap();
                out.push_str("  switch(left.tag) {\n");
                for v in enum_variants(program,label)? {
                    let t=v.fields.first().map(|f| &f.ty).unwrap_or(&IrType::Null);
                    let a=format!("left.payload.V{}.item",v.tag);
                    let expr=if super::ir_type_is_ku_value(other){
                        if *t==IrType::Null {"right.tag == KU_NULL".into()}
                        else if let Some(view)=super::ku_value_borrow_wrap(t,&a)?{
                            format!("ku_value_equal({view}, right)")
                        } else {continue;}
                    }else if let IrType::Nullable(inner)=other{
                        let null=format!("__ku_nullable_is_null_{}(right)",c_type_suffix(inner)?);
                        if *t==IrType::Null {null}
                        else if inner.as_ref()==t {format!("!{null} && ({})",compare(t,&a,"right.value")?)}
                        else {continue;}
                    }else if let Some(i)=crate::ir::union::tag(other,t){
                        let test=compare(t,&a,&format!("right.payload.V{i}.item"))?;
                        format!("right.tag == {i} && ({test})")
                    }else{continue;};
                    out.push_str(&format!("    case {}: return {expr};\n",v.tag));
                }
                out.push_str("    default: return false;\n  }\n");
            }
            (sum, arm) if crate::ir::union::tag(sum,arm).is_some() => {
                let tag = crate::ir::union::tag(sum,arm).unwrap();
                let test=compare(arm,&format!("left.payload.V{tag}.item"),"right")?;
                out.push_str(&format!("  return left.tag == {tag} && ({test});\n"));
            }
            (IrType::Named(name), _) if name == "__ku_error_type" => out.push_str(
                "  return ku_string_equal(left.domain, right.domain)\n      && ku_string_equal(left.code, right.code)\n      && ku_string_equal(left.message, right.message);\n",
            ),
            (IrType::Named(name), _) => {
                if let Some(name) = enum_type_name(name) {
                    out.push_str(
                        "  if (left.tag != right.tag) return false;\n  switch (left.tag) {\n",
                    );
                    for variant in enum_variants(program, name)? {
                        out.push_str(&format!("  case {}:\n", variant.tag));
                        emit_fields(
                            out,
                            &variant.fields,
                            &format!("payload.{}.", c_ident(&variant.name)),
                        )?;
                    }
                    out.push_str("  default: return false;\n  }\n");
                } else {
                    emit_fields(out, struct_fields(program, name)?, "")?;
                }
            }
            _ => return Err(unsupported(format!("unsupported equality helper for {ty}"))),
        }
        out.push_str("}\n");
        out.check()?;
    }
    Ok(())
}
