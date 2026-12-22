//! Frame-local representation of primitive sums. Unlike the JSON value ABI,
//! no tag can carry a callback, container or unverified external pointer.
//! Inactive fields have valid empty values, so ordinary typed record moves,
//! string range guards, charging, unwind and outcome drop apply unchanged.
use super::*;
use crate::ir::{IrFieldLayout, IrLayoutTable, IrStructLayout};

const PREFIX: &str = "__ku_task_record_@scalar_";
pub(crate) const INT: u8 = 1;
pub(crate) const BOOL: u8 = 2;
pub(crate) const STR: u8 = 4;
pub(crate) const NIL: u8 = 8;
pub(crate) const FLOAT: u8 = 16;

fn valid(mask: u8) -> bool {
    mask < 32 && (mask & !NIL).count_ones() >= 2
}

pub(super) fn payload(parts: &[TypeName]) -> Option<IrType> {
    let mut stack = vec![parts];
    let mut mask = 0;
    let mut remaining = 64usize;
    while let Some(group) = stack.pop() {
        remaining = remaining.checked_sub(group.len())?;
        for ty in group {
            match ty {
                TypeName::Int => mask |= INT,
                TypeName::Float => mask |= FLOAT,
                TypeName::Bool => mask |= BOOL,
                TypeName::String => mask |= STR,
                TypeName::Null => mask |= NIL,
                TypeName::Union(nested) => stack.push(nested),
                _ => return None,
            }
        }
    }
    valid(mask).then(|| IrType::Named(format!("{PREFIX}{mask:x}")))
}

pub(crate) fn mask(ty: &IrType) -> Option<u8> {
    let IrType::Named(name) = ty else { return None };
    let key = name.strip_prefix(PREFIX)?;
    if key.is_empty() || key.len() > 2 || key.starts_with('0') {
        return None;
    }
    let value = u8::from_str_radix(key, 16).ok()?;
    valid(value).then_some(value)
}

fn layout(mask: u8) -> IrStructLayout {
    let mut fields = Vec::new();
    let mut push = |name: &str, ty| {
        fields.push(IrFieldLayout {
            name: name.to_owned(),
            ty,
            offset: fields.len(),
            is_async_callable: false,
        })
    };
    push("tag", IrType::Int);
    if mask & INT != 0 {
        push("integer", IrType::Int)
    }
    if mask & BOOL != 0 {
        push("boolean", IrType::Bool)
    }
    if mask & STR != 0 {
        push("text", IrType::Str)
    }
    if mask & FLOAT != 0 {
        push("real", IrType::Float)
    }
    IrStructLayout {
        name: format!("{PREFIX}{mask:x}"),
        fields,
    }
}

pub(crate) fn valid_layout(ty: &IrType, layouts: &IrLayoutTable) -> bool {
    let Some(m) = mask(ty) else { return false };
    let expected = layout(m);
    layouts.structs.iter().find(|s| s.name == expected.name) == Some(&expected)
}

// Only concrete Task slot/signature types reach this pass. Deduplicate
// independently of source union ordering and do not emit unused layouts.
pub(super) fn register(tasks: &TaskProgram, layouts: &mut IrLayoutTable) -> KuResult<()> {
    let mut masks = [false; 32];
    let mut visit = |ty: &IrType| {
        let payload = match ty {
            IrType::Result(inner) => inner.as_ref(),
            ty => ty,
        };
        if let Some(m) = mask(payload) {
            masks[m as usize] = true;
        }
    };
    for function in &tasks.functions {
        visit(&function.result);
        for slot in &function.slots {
            match &slot.ty {
                TaskSlotType::Value { ty, .. } | TaskSlotType::Task { result: ty } => visit(ty),
                TaskSlotType::Callable { parameters, result } => {
                    visit(result);
                    for ty in parameters {
                        visit(ty)
                    }
                }
            }
        }
    }
    for (m, used) in masks.into_iter().enumerate() {
        if used {
            let shape = layout(m as u8);
            // The compiler-only @ cannot be spelled by user code. Check also
            // the corresponding C identifier after punctuation is escaped.
            let escaped = shape.name.replace('@', "_");
            if layouts
                .structs
                .iter()
                .any(|s| s.name == escaped || s.name == shape.name)
            {
                return Err(unsupported(
                    "a conflicting Task union layout",
                    Span::default(),
                ));
            }
            layouts.structs.push(shape);
        }
    }
    Ok(())
}

impl FunctionLowerer<'_> {
    pub(super) fn sum_coerce(
        &mut self,
        source: SlotId,
        expected: &TaskSlotType,
    ) -> KuResult<SlotId> {
        let TaskSlotType::Value {
            ty,
            borrowed: false,
        } = expected
        else {
            return Ok(source);
        };
        let Some(m) = mask(ty) else { return Ok(source) };
        let TaskSlotType::Value { ty: actual, .. } = &self.function.slots[source.0].ty else {
            return Ok(source);
        };
        let tag = match actual {
            IrType::Int => INT,
            IrType::Float => FLOAT,
            IrType::Bool => BOOL,
            IrType::Str => STR,
            IrType::Null => NIL,
            _ => return Ok(source),
        };
        if tag & m == 0 {
            return Ok(source);
        }
        let mut elements = vec![self.constant(TaskConstant::Int(i64::from(tag)), IrType::Int)?];
        for (arm, default, ty) in [
            (INT, TaskConstant::Int(0), IrType::Int),
            (BOOL, TaskConstant::Bool(false), IrType::Bool),
            (STR, TaskConstant::Str(String::new()), IrType::Str),
            (FLOAT, TaskConstant::FloatBits(0), IrType::Float),
        ] {
            if m & arm != 0 {
                elements.push(if arm == tag {
                    self.copy_or_move(source)?
                } else {
                    self.constant(default, ty)?
                });
            }
        }
        let dst = self.slot(expected.clone())?;
        self.emit(TaskOp::RecordMake { dst, elements })?;
        Ok(dst)
    }
}
