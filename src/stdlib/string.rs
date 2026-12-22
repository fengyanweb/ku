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
            let value = one_string("string.len", args, span)?;
            Ok(Some(Value::Int(value.chars().count() as i64)))
        }
        "byte_len" => {
            let value = one_string("string.byte_len", args, span)?;
            Ok(Some(Value::Int(value.len() as i64)))
        }
        "parse_float" => {
            let text = one_string("string.parse_float", args, span)?;
            Ok(Some(
                match (text.len() <= 65536)
                    .then(|| text.parse::<f64>().ok())
                    .flatten()
                {
                    Some(n) if n.is_finite() => errors::ok(Value::Float(n)),
                    _ => errors::err("string", "invalid_float", "expected a finite decimal float"),
                },
            ))
        }
        "parse_int" => {
            let text = one_string("string.parse_int", args, span)?;
            Ok(Some(match text.parse::<i64>() {
                Ok(n) => Value::Result {
                    ok: true,
                    value: Box::new(Value::Int(n)),
                },
                Err(_) => errors::err(
                    "string",
                    "invalid_integer",
                    "expected a signed 64-bit decimal integer",
                ),
            }))
        }
        "index_of" | "split" => {
            expect_arg_count(function, args.len(), 2, span)?;
            Ok(Some(search_or_split(function, &args[0], &args[1], span)?))
        }
        "lines" => {
            let text = one_string("string.lines", args, span)?;
            Ok(Some(parts(text.lines(), span)?))
        }
        "chars" => {
            let value = one_string("string.chars", args, span)?;
            #[cfg(feature = "browser")]
            crate::browser::allocation(
                value
                    .len()
                    .checked_mul(36)
                    .ok_or_else(|| crate::browser::fail(span))?,
                span,
            )?;
            Ok(Some(Value::Array(
                value
                    .chars()
                    .map(|scalar| Value::String(scalar.to_string()))
                    .collect(),
            )))
        }
        "contains" => {
            let (value, needle) = two_strings("string.contains", args, span)?;
            Ok(Some(Value::Bool(value.contains(needle))))
        }
        "starts_with" => {
            let (value, needle) = two_strings("string.starts_with", args, span)?;
            Ok(Some(Value::Bool(value.starts_with(needle))))
        }
        "ends_with" => {
            let (value, needle) = two_strings("string.ends_with", args, span)?;
            Ok(Some(Value::Bool(value.ends_with(needle))))
        }
        "trim" => {
            let value = one_string("string.trim", args, span)?;
            Ok(Some(Value::String(value.trim().to_string())))
        }
        "lower" => {
            let value = one_string("string.lower", args, span)?;
            #[cfg(feature = "browser")]
            crate::browser::allocation(
                value
                    .len()
                    .checked_mul(3)
                    .ok_or_else(|| crate::browser::fail(span))?,
                span,
            )?;
            Ok(Some(Value::String(value.to_lowercase())))
        }
        "upper" => {
            let value = one_string("string.upper", args, span)?;
            #[cfg(feature = "browser")]
            crate::browser::allocation(
                value
                    .len()
                    .checked_mul(3)
                    .ok_or_else(|| crate::browser::fail(span))?,
                span,
            )?;
            Ok(Some(Value::String(value.to_uppercase())))
        }
        "replace" => {
            expect_arg_count("string.replace", args.len(), 3, span)?;
            let Value::String(value) = &args[0] else {
                return Err(expected_type("str", &args[0], span));
            };
            let Value::String(from) = &args[1] else {
                return Err(expected_type("str", &args[1], span));
            };
            let Value::String(to) = &args[2] else {
                return Err(expected_type("str", &args[2], span));
            };
            #[cfg(feature = "browser")]
            if crate::browser::active() {
                let count = value.matches(from.as_str()).count();
                let length = value
                    .len()
                    .checked_add(
                        count
                            .checked_mul(to.len())
                            .ok_or_else(|| crate::browser::fail(span))?,
                    )
                    .ok_or_else(|| crate::browser::fail(span))?;
                crate::browser::allocation(length, span)?;
            }
            Ok(Some(Value::String(value.replace(from, to))))
        }
        "slice" => {
            expect_arg_count("string.slice", args.len(), 3, span)?;
            let Value::String(value) = &args[0] else {
                return Err(expected_type("str", &args[0], span));
            };
            let Value::Int(start) = args[1] else {
                return Err(expected_type("int", &args[1], span));
            };
            let Value::Int(end) = args[2] else {
                return Err(expected_type("int", &args[2], span));
            };
            Ok(Some(slice(value, start, end)))
        }
        _ => Ok(None),
    }
}

fn parts<'a>(parts: impl Iterator<Item = &'a str>, _span: Span) -> KuResult<Value> {
    let mut values = Vec::new();
    for part in parts {
        #[cfg(feature = "browser")]
        crate::browser::allocation(std::mem::size_of::<Value>() + part.len(), _span)?;
        values.push(Value::String(part.to_owned()));
    }
    Ok(Value::Array(values))
}

fn one_string<'a>(name: &str, args: &'a [Value], span: Span) -> KuResult<&'a str> {
    expect_arg_count(name, args.len(), 1, span)?;
    let Value::String(value) = &args[0] else {
        return Err(expected_type("str", &args[0], span));
    };
    Ok(value)
}

fn two_strings<'a>(name: &str, args: &'a [Value], span: Span) -> KuResult<(&'a str, &'a str)> {
    expect_arg_count(name, args.len(), 2, span)?;
    let Value::String(left) = &args[0] else {
        return Err(expected_type("str", &args[0], span));
    };
    let Value::String(right) = &args[1] else {
        return Err(expected_type("str", &args[1], span));
    };
    Ok((left, right))
}

fn slice(value: &str, start: i64, end: i64) -> Value {
    if start < 0 || end < 0 {
        return err("string.slice indexes must be >= 0");
    }
    if start > end {
        return err("string.slice start must be <= end");
    }
    let chars = value.chars().collect::<Vec<_>>();
    let start = start as usize;
    let end = end as usize;
    if end > chars.len() {
        return err(format!(
            "string.slice end {end} out of bounds for length {}",
            chars.len()
        ));
    }
    Value::Result {
        ok: true,
        value: Box::new(Value::String(chars[start..end].iter().collect())),
    }
}

fn err(message: impl Into<String>) -> Value {
    errors::err("string", "slice_error", message)
}

pub(crate) fn search_or_split(
    method: &str,
    text: &Value,
    sep: &Value,
    span: Span,
) -> KuResult<Value> {
    let Value::String(text) = text else {
        return Err(expected_type("str", text, span));
    };
    let Value::String(sep) = sep else {
        return Err(expected_type("str", sep, span));
    };
    if method == "split" {
        parts(text.split(sep), span)
    } else {
        let index = text
            .find(sep)
            .map_or(-1, |i| text[..i].chars().count() as i64);
        Ok(Value::Int(index))
    }
}
