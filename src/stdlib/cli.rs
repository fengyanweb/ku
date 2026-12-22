//! Program arguments are scoped to the independent interpreter worker. Neither
//! CLI options nor an embedding host's own command line are exposed to Ku.
use crate::{error::KuResult, span::Span, value::Value};
use std::cell::OnceCell;

pub(crate) enum Arguments {
    Forwarded(Vec<String>),
    Runner,
}

thread_local! {
    static ARGUMENTS: OnceCell<Arguments> = const { OnceCell::new() };
}

pub(crate) fn install(args: Arguments) {
    ARGUMENTS.with(|cell| assert!(cell.set(args).is_ok()));
}

pub(super) fn args(values: &[Value], span: Span) -> KuResult<Value> {
    super::core::expect_arg_count("cli.args", values.len(), 0, span)?;
    Ok(ARGUMENTS.with(|cell| match cell.get() {
        Some(Arguments::Forwarded(args)) => super::errors::ok(Value::Array(
            args.iter().cloned().map(Value::String).collect(),
        )),
        Some(Arguments::Runner) => {
            let args = std::env::args_os()
                .skip(1)
                .map(|a| a.into_string().map(Value::String))
                .collect::<Result<Vec<_>, _>>();
            match args {
                Ok(values) => super::errors::ok(Value::Array(values)),
                Err(_) => {
                    super::errors::err("cli", "invalid_utf8", "program argument is not valid UTF-8")
                }
            }
        }
        None => super::errors::err(
            "cli",
            "unavailable",
            "read cli.args() in synchronous CLI setup",
        ),
    }))
}

/// Read only the requested key, never enumerate the process environment.
pub(super) fn env(values: &[Value], span: Span) -> KuResult<Value> {
    use super::{core, errors};
    core::expect_arg_count("cli.env", values.len(), 1, span)?;
    let Value::String(name) = &values[0] else {
        return Err(core::expected_type("str", &values[0], span));
    };
    if !ARGUMENTS.with(|args| args.get().is_some()) {
        return Ok(errors::err(
            "cli",
            "unavailable",
            "read cli.env() in synchronous CLI setup",
        ));
    }
    if name.is_empty() || name.len() > 4096 || name.contains(['=', '\0']) {
        return Ok(errors::err(
            "cli",
            "invalid_name",
            "invalid environment variable name",
        ));
    }
    Ok(match std::env::var(name) {
        Ok(value) if value.len() <= 65536 => errors::ok(Value::String(value)),
        Err(std::env::VarError::NotPresent) => {
            errors::err("cli", "not_found", "environment variable is absent")
        }
        _ => errors::err(
            "cli",
            "invalid_value",
            "environment value exceeds 65536 bytes or is not UTF-8",
        ),
    })
}
