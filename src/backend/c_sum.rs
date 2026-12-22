//! On-demand operations on values whose active arithmetic lane is selected at
//! run time. Operands are read only. Only a successful result becomes owned.
use super::{
    c_expr, c_type, c_value_expr, ir_type_is_ku_value, ku_value_wrap, program_uses_intrinsic,
    unsupported, COutput, IrExpr, IrProgram, IrType, KuResult,
};

pub(super) fn emit(out: &mut COutput, program: &IrProgram) -> KuResult<()> {
    if program_uses_intrinsic(program, "__ku_union_math") {
        out.push_str(include_str!("c_sum_math.c"));
    }
    if !program
        .layouts
        .enums
        .iter()
        .any(|e| e.name.starts_with("@ku_sum_"))
    {
        return out.check();
    }
    let mut pairs = Vec::new();
    for f in &program.functions {
        for b in &f.blocks {
            let mut record = |e: &IrExpr| collect(e, &mut pairs);
            for inst in &b.instructions {
                super::walk_inst_exprs(inst, &mut record);
            }
            super::walk_terminator_exprs(&b.terminator, &mut record);
        }
    }
    let mut emitted = std::collections::HashSet::new();
    for (source, target) in pairs {
        let src = c_type(&source)?;
        let dst = c_type(&target)?;
        let helper = conversion(&source, &target)?;
        if !emitted.insert(helper.clone()) {
            continue;
        }
        let mut arms = Vec::new();
        let selector = if let Some(label) = crate::ir::union::name(&source) {
            let layout = program
                .layouts
                .enums
                .iter()
                .find(|l| l.name == label)
                .ok_or_else(|| unsupported("missing union source"))?;
            for v in &layout.variants {
                let ty = v
                    .fields
                    .first()
                    .map(|f| f.ty.clone())
                    .unwrap_or(IrType::Null);
                arms.push((v.tag.to_string(), ty, format!("x.payload.V{}.item", v.tag)));
            }
            "x.tag".to_string()
        } else if let IrType::Nullable(inner) = &source {
            arms.push(("1".to_string(), IrType::Null, String::new()));
            arms.push(("0".to_string(), inner.as_ref().clone(), "x.value".into()));
            format!(
                "(int)__ku_nullable_is_null_{}(x)",
                super::c_type_suffix(inner)?
            )
        } else if ir_type_is_ku_value(&source) {
            for (id, t, key) in [
                ("KU_INT", IrType::Int, "i"),
                ("KU_BOOL", IrType::Bool, "b"),
                ("KU_FLOAT", IrType::Float, "f"),
                ("KU_STR", IrType::Str, "s"),
                ("KU_NULL", IrType::Null, ""),
            ] {
                arms.push((id.into(), t, format!("x.as.{key}")));
            }
            "x.tag".to_string()
        } else {
            return Err(unsupported("invalid union source"));
        };
        out.push_str(&format!(
            "static {dst} {helper}({src} x) {{\n  switch({selector}) {{\n"
        ));
        for (id, t, value) in arms {
            let Some(tag) = crate::ir::union::tag(&target, &t) else {
                // Primitive sums have a common ABI. Flow narrowing can also
                // exclude the null case; an impossible active tag still fails.
                if ir_type_is_ku_value(&source) || t == IrType::Null {
                    continue;
                }
                return Err(unsupported("target lacks union arm"));
            };
            let payload = if t == IrType::Null {
                String::new()
            } else {
                format!(", .payload.V{tag}.item = {value}")
            };
            out.push_str(&format!(
                "    case {id}: return ({dst}){{.tag = {tag}{payload}}};\n"
            ));
        }
        out.push_str("    default: fprintf(stderr, \"invalid union tag\\n\"); exit(1);\n  }\n}\n");
        out.check()?;
    }
    out.check()
}

fn collect(e: &IrExpr, pairs: &mut Vec<(IrType, IrType)>) {
    if let super::IrExprKind::Call {
        kind: super::IrCallKind::Intrinsic(name),
        args,
        ..
    } = &e.kind
    {
        if name == "__ku_widen_sum" && args.len() == 1 {
            let pair = (args[0].ty.clone(), e.ty.clone());
            if !pairs.contains(&pair) {
                pairs.push(pair);
            }
        }
    }
    if let super::IrExprKind::Borrow(arg) = &e.kind {
        if crate::ir::union::repack(&arg.ty, &e.ty) {
            let pair = (arg.ty.clone(), e.ty.clone());
            if !pairs.contains(&pair) {
                pairs.push(pair);
            }
        }
    }
    for child in super::expr_children(e) {
        collect(child, pairs);
    }
}

fn conversion(from: &IrType, to: &IrType) -> KuResult<String> {
    let src = c_type(from)?;
    Ok(format!("__ku_convert_{}_{src}_{}", src.len(), c_type(to)?))
}

pub(super) fn widen(arg: &IrExpr, to: &IrType) -> KuResult<String> {
    Ok(format!(
        "{}({})",
        conversion(&arg.ty, to)?,
        c_value_expr(arg)?
    ))
}

pub(super) fn widen_view(arg: &IrExpr, to: &IrType) -> KuResult<String> {
    Ok(format!(
        "&(({}[]){{ {}({}) }})[0]",
        c_type(to)?,
        conversion(&arg.ty, to)?,
        c_expr(arg)?
    ))
}

pub(super) fn math(args: &[IrExpr], ty: &IrType) -> KuResult<String> {
    let [op, a, b] = args else {
        return Err(unsupported("expected union arithmetic operands"));
    };
    let view = |x: &IrExpr| ku_value_wrap(&x.ty, &c_expr(x)?);
    let call = format!(
        "__ku_union_math({}, {}, {})",
        c_expr(op)?,
        view(a)?,
        view(b)?
    );
    Ok(match ty {
        IrType::Bool => format!("({call}).as.b"),
        IrType::Float => format!("({call}).as.f"),
        t if ir_type_is_ku_value(t) => call,
        _ => return Err(unsupported("invalid arithmetic result")),
    })
}
