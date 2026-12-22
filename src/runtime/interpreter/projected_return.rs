//! A dynamic key can replace an entry after a closure is created. The checker
//! checked the declared field shape, not a proof that its runtime tag persists.
//! Keep the scalar constraint in this closure's own capture environment only.
//! The NUL-prefixed name is unspellable in Ku. Capture by free name keeps a
//! nested function from inheriting the outer contract. No AST rewrite, extra
//! evaluation, tick, or change to the public function-value representation.
use super::*;
use crate::ast::TypeName;

const EXPECTED: &str = "\0ku.return.projection";

fn projection(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Field { .. } | ExprKind::Index { .. } | ExprKind::OptionalField { .. }
    )
}

fn has_projection(body: &[Stmt]) -> bool {
    body.iter().any(|stmt| match stmt {
        Stmt::Return {
            value: Some(expr), ..
        } => projection(expr),
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => has_projection(then_branch) || has_projection(else_branch),
        Stmt::Try {
            body,
            catch_body,
            finally_body,
            ..
        } => has_projection(body) || has_projection(catch_body) || has_projection(finally_body),
        Stmt::While { body, .. } | Stmt::For { body, .. } => has_projection(body),
        // Local functions and closure expressions own their own annotations.
        _ => false,
    })
}

pub(super) fn remember(
    captures: &mut Env,
    declared: Option<&TypeName>,
    body: &[Stmt],
    span: Span,
) -> KuResult<()> {
    let tag = match declared {
        Some(TypeName::Int) => "int",
        Some(TypeName::Bool) => "bool",
        Some(TypeName::String) => "str",
        Some(TypeName::Float) => "float",
        Some(TypeName::Null) => "null",
        _ => return Ok(()),
    };
    // Capture analysis has already checked expression and statement depth.
    if has_projection(body) {
        captures.define_owned(EXPECTED.into(), Value::String(tag.into()), false, span)?;
    }
    Ok(())
}

pub(super) fn check(expr: Option<&Expr>, value: &Value, env: &Env) -> KuResult<()> {
    let Some(expr) = expr.filter(|expr| projection(expr)) else {
        return Ok(());
    };
    if !env.contains(EXPECTED) {
        return Ok(());
    }
    env.with_value(EXPECTED, expr.span, |tag| {
        let Value::String(expected) = tag else {
            return Err(KuError::runtime(
                "invalid closure return constraint",
                expr.span,
            ));
        };
        if expected != value.type_name() {
            return Err(stdlib::core::expected_type(expected, value, expr.span));
        }
        Ok(())
    })
}
