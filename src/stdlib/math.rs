//! Binary64 only. Keep integer operators and diagnostics independent of libm.
use crate::{
    error::KuResult,
    span::Span,
    stdlib::core::{expect_arg_count, expected_type},
    value::Value,
};

// One closed table for checker, ordinary IR and Task lowering. The compact
// index is internal to one compilation and never appears in an artifact.
pub(crate) const OPERATIONS: &[(&str, usize)] = &[
    ("pi", 0),
    ("e", 0),
    ("abs", 1),
    ("sqrt", 1),
    ("exp", 1),
    ("ln", 1),
    ("log10", 1),
    ("sin", 1),
    ("cos", 1),
    ("tan", 1),
    ("asin", 1),
    ("acos", 1),
    ("atan", 1),
    ("floor", 1),
    ("ceil", 1),
    ("trunc", 1),
    ("round", 1),
    ("is_finite", 1),
    ("is_nan", 1),
    ("pow", 2),
    ("atan2", 2),
    ("hypot", 2),
    ("min", 2),
    ("max", 2),
];

pub(crate) fn arity(name: &str) -> Option<usize> {
    OPERATIONS
        .iter()
        .find(|(op, _)| *op == name)
        .map(|(_, n)| *n)
}

pub(crate) fn eval(name: &str, args: &[Value], span: Span) -> KuResult<Option<Value>> {
    let Some(count) = arity(name) else {
        return Ok(None);
    };
    expect_arg_count(name, args.len(), count, span)?;
    let mut input = [0.0f64; 2];
    for (slot, arg) in input.iter_mut().zip(args) {
        let Value::Float(x) = arg else {
            return Err(expected_type("float", arg, span));
        };
        *slot = *x;
    }
    let [x, y] = input;
    Ok(Some(Value::Float(match name {
        "pi" => std::f64::consts::PI,
        "e" => std::f64::consts::E,
        "abs" => x.abs(),
        "sqrt" => x.sqrt(),
        "exp" => x.exp(),
        "ln" => x.ln(),
        "log10" => x.log10(),
        "sin" => x.sin(),
        "cos" => x.cos(),
        "tan" => x.tan(),
        "asin" => x.asin(),
        "acos" => x.acos(),
        "atan" => x.atan(),
        "floor" => x.floor(),
        "ceil" => x.ceil(),
        "trunc" => x.trunc(),
        "round" => x.round(),
        "is_finite" => return Ok(Some(Value::Bool(x.is_finite()))),
        "is_nan" => return Ok(Some(Value::Bool(x.is_nan()))),
        "pow" => x.powf(y),
        "atan2" => x.atan2(y),
        "hypot" => x.hypot(y),
        "min" => x.min(y),
        "max" => x.max(y),
        _ => return Ok(None),
    })))
}
