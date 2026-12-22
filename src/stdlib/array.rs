use crate::{
    error::KuResult,
    span::Span,
    stdlib::{
        core::{expect_arg_count, expected_type},
        errors,
    },
    value::Value,
};

pub fn eval(function: &str, args: &[Value], span: Span) -> KuResult<Option<Value>> {
    #[cfg(feature = "browser")]
    crate::browser::preflight_args(args, span)?;
    match function {
        "len" => {
            let values = one_array("array.len", args, span)?;
            Ok(Some(Value::Int(values.len() as i64)))
        }
        "is_empty" => {
            let values = one_array("array.is_empty", args, span)?;
            Ok(Some(Value::Bool(values.is_empty())))
        }
        "join" => {
            expect_arg_count("array.join", args.len(), 2, span)?;
            Ok(Some(join(&args[0], &args[1], span)?))
        }
        "push" => {
            expect_arg_count("array.push", args.len(), 2, span)?;
            let Value::Array(values) = &args[0] else {
                return Err(expected_type("array", &args[0], span));
            };
            let mut next = values.clone();
            next.push(args[1].clone());
            Ok(Some(Value::Array(next)))
        }
        "concat" => {
            expect_arg_count("array.concat", args.len(), 2, span)?;
            let Value::Array(left) = &args[0] else {
                return Err(expected_type("array", &args[0], span));
            };
            let Value::Array(right) = &args[1] else {
                return Err(expected_type("array", &args[1], span));
            };
            let length = left
                .len()
                .checked_add(right.len())
                .ok_or_else(|| crate::error::KuError::runtime("array length overflow", span))?;
            #[cfg(feature = "browser")]
            crate::browser::allocation(
                length
                    .checked_mul(32)
                    .ok_or_else(|| crate::browser::fail(span))?,
                span,
            )?;
            let mut next = Vec::with_capacity(length);
            next.extend(left.iter().cloned());
            next.extend(right.iter().cloned());
            Ok(Some(Value::Array(next)))
        }
        "first" => {
            let values = one_array("array.first", args, span)?;
            Ok(Some(values.first().cloned().unwrap_or(Value::Null)))
        }
        "last" => {
            let values = one_array("array.last", args, span)?;
            Ok(Some(values.last().cloned().unwrap_or(Value::Null)))
        }
        "try_get" => {
            expect_arg_count("array.try_get", args.len(), 2, span)?;
            let Value::Array(values) = &args[0] else {
                return Err(expected_type("array", &args[0], span));
            };
            let Value::Int(index) = args[1] else {
                return Err(expected_type("int", &args[1], span));
            };
            if index < 0 {
                return Ok(Some(err("array index must be >= 0")));
            }
            let Some(value) = values.get(index as usize) else {
                return Ok(Some(err(format!(
                    "array index {index} out of bounds for length {}",
                    values.len()
                ))));
            };
            Ok(Some(Value::Result {
                ok: true,
                value: Box::new(value.clone()),
            }))
        }
        _ => Ok(None),
    }
}

fn one_array<'a>(name: &str, args: &'a [Value], span: Span) -> KuResult<&'a [Value]> {
    expect_arg_count(name, args.len(), 1, span)?;
    let Value::Array(values) = &args[0] else {
        return Err(expected_type("array", &args[0], span));
    };
    Ok(values)
}

fn err(message: impl Into<String>) -> Value {
    errors::err("array", "index_out_of_bounds", message)
}

pub(crate) fn join(array: &Value, sep: &Value, span: Span) -> KuResult<Value> {
    let Value::Array(values) = array else {
        return Err(expected_type("array", array, span));
    };
    let Value::String(separator) = sep else {
        return Err(expected_type("str", sep, span));
    };
    let overflow = || crate::error::KuError::runtime("array.join result too large", span);
    let mut size = values
        .len()
        .saturating_sub(1)
        .checked_mul(separator.len())
        .ok_or_else(overflow)?;
    for value in values {
        let Value::String(part) = value else {
            return Err(expected_type("str", value, span));
        };
        size = size.checked_add(part.len()).ok_or_else(overflow)?;
    }
    #[cfg(feature = "browser")]
    crate::browser::allocation(size, span)?;
    let mut out = String::new();
    out.try_reserve_exact(size).map_err(|_| overflow())?;
    for (i, value) in values.iter().enumerate() {
        if i > 0 {
            out.push_str(separator);
        }
        if let Value::String(part) = value {
            out.push_str(part);
        }
    }
    Ok(Value::String(out))
}
