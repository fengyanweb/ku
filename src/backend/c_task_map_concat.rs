//! Optional emission-only elimination of one unobserved request-map copy.
//! This does not introduce a borrowed Task slot or change its public frame ABI.

use crate::ir::task::{SlotId, TaskConstant, TaskFunction, TaskOp, TaskSlotType, TaskTerminator};
use crate::ir::IrType;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Projection {
    pub lookup: usize,
    pub concat: usize,
    pub temporary: SlotId,
}

fn owned(function: &TaskFunction, slot: SlotId, ty: &IrType) -> bool {
    matches!(function.slots.get(slot.0).map(|s| &s.ty),
        Some(TaskSlotType::Value { ty: actual, borrowed: false }) if actual == ty)
}

// Deliberately closed, fixed-size visitor. An unfamiliar operation disables
// this optional optimization instead of overlooking an escape or side effect.
fn operands(op: &TaskOp) -> Option<([Option<SlotId>; 3], Option<SlotId>)> {
    let (a, b, c, destination) = match op {
        TaskOp::Init { dst, .. } => (Some(*dst), None, None, Some(*dst)),
        TaskOp::StringClone { dst, src }
        | TaskOp::Move { dst, src }
        | TaskOp::Copy { dst, src }
        | TaskOp::WrapOk { dst, src } => (Some(*dst), Some(*src), None, Some(*dst)),
        TaskOp::StringConcat { dst, left, right } => {
            (Some(*dst), Some(*left), Some(*right), Some(*dst))
        }
        TaskOp::HttpMapGet {
            dst, request, key, ..
        } => (Some(*dst), Some(*request), Some(*key), Some(*dst)),
        TaskOp::HttpResponse {
            dst, body, status, ..
        } => (Some(*dst), *body, *status, Some(*dst)),
        TaskOp::Drop { slot } | TaskOp::DropIfInit { slot } | TaskOp::Read { slot } => {
            (Some(*slot), None, None, None)
        }
        _ => return None,
    };
    Some(([a, b, c], destination))
}

pub(super) fn prove(function: &TaskFunction) -> Option<Projection> {
    // One straight-line state is the initial safe subset. In particular this
    // cannot change a snapshot across await, a backedge, a handler or finally.
    if function.entry.0 != 0
        || function.states.len() != 1
        || function.slots.len() > 64
        || function.parameters.len() > 64
    {
        return None;
    }
    let state = &function.states[0];
    if state.operations.len() > 128 {
        return None;
    }
    let result = match state.terminator {
        TaskTerminator::Complete { value } | TaskTerminator::Exit { value } => value,
        _ => return None,
    };
    let mut definitions = [0u16; 64];
    for parameter in &function.parameters {
        if parameter.0 >= function.slots.len() {
            return None;
        }
        *definitions.get_mut(parameter.0)? += 1;
    }
    let mut lookup = None;
    for (index, op) in state.operations.iter().enumerate() {
        let (refs, destination) = operands(op)?;
        if refs
            .into_iter()
            .flatten()
            .any(|slot| slot.0 >= function.slots.len())
        {
            return None;
        }
        if let Some(dst) = destination {
            *definitions.get_mut(dst.0)? += 1;
        }
        if matches!(op, TaskOp::HttpMapGet { .. }) && lookup.replace(index).is_some() {
            return None;
        }
    }
    let lookup = lookup?;
    let TaskOp::HttpMapGet {
        dst: temporary,
        request,
        key,
        map,
    } = &state.operations[lookup]
    else {
        return None;
    };
    if !matches!(map.as_str(), "params" | "query" | "headers")
        || !matches!(function.slots.get(request.0).map(|s| &s.ty),
            Some(TaskSlotType::Value { ty, borrowed: false }) if crate::ir::task::http_request_type(ty))
        || !function.parameters.contains(request)
        || !owned(function, *temporary, &IrType::Str)
        || !owned(function, *key, &IrType::Str)
        || [*temporary, *request, *key]
            .iter()
            .any(|s| definitions[s.0] != 1)
        || result == *temporary
        || result == *request
    {
        return None;
    }
    let key_definition = state.operations[..lookup].iter().position(
        |op| matches!(op, TaskOp::Init { dst, value: TaskConstant::Str(_) } if dst == key),
    )?;
    let mut concat = lookup + 1;
    while matches!(state.operations.get(concat),
        Some(TaskOp::Drop { slot } | TaskOp::DropIfInit { slot }) if slot == key)
    {
        concat += 1;
    }
    let TaskOp::StringConcat { dst, left, right } = state.operations.get(concat)? else {
        return None;
    };
    if (*left == *temporary) == (*right == *temporary)
        || !owned(function, *dst, &IrType::Str)
        || !owned(
            function,
            if left == temporary { *right } else { *left },
            &IrType::Str,
        )
        || dst == temporary
        || dst == request
        || dst == key
    {
        return None;
    }
    for (index, op) in state.operations.iter().enumerate() {
        let (refs, _) = operands(op)?;
        for slot in refs.into_iter().flatten() {
            let drop = matches!(op, TaskOp::Drop { .. } | TaskOp::DropIfInit { .. });
            if slot == *temporary && index != lookup && index != concat && !(drop && index > concat)
            {
                return None;
            }
            // The original request remains the only map owner, live and
            // unchanged through concat. Nothing can hand it to an unknown API.
            if slot == *request && index != lookup && !(drop && index > concat) {
                return None;
            }
            if slot == *key
                && index != key_definition
                && index != lookup
                && !(drop && index > lookup)
            {
                return None;
            }
        }
    }
    Some(Projection {
        lookup,
        concat,
        temporary: *temporary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::task::{StateId, TaskFunctionId, TaskSlot, TaskState};

    fn fixture() -> TaskFunction {
        let string = TaskSlot {
            ty: TaskSlotType::Value {
                ty: IrType::Str,
                borrowed: false,
            },
        };
        TaskFunction {
            id: TaskFunctionId(7),
            name: "arbitrary_name".into(),
            entry: StateId(0),
            parameters: vec![SlotId(0)],
            result: IrType::Result(Box::new(IrType::Str)),
            slots: vec![
                TaskSlot {
                    ty: TaskSlotType::Value {
                        ty: IrType::Named("__ku_http_request".into()),
                        borrowed: false,
                    },
                },
                string.clone(),
                string.clone(),
                string.clone(),
                string,
                TaskSlot {
                    ty: TaskSlotType::Value {
                        ty: IrType::Result(Box::new(IrType::Str)),
                        borrowed: false,
                    },
                },
            ],
            states: vec![TaskState {
                operations: vec![
                    TaskOp::Init {
                        dst: SlotId(1),
                        value: TaskConstant::Str("prefix".into()),
                    },
                    TaskOp::Init {
                        dst: SlotId(2),
                        value: TaskConstant::Str("arbitrary-key".into()),
                    },
                    TaskOp::HttpMapGet {
                        dst: SlotId(3),
                        request: SlotId(0),
                        key: SlotId(2),
                        map: "query".into(),
                    },
                    TaskOp::Drop { slot: SlotId(2) },
                    TaskOp::StringConcat {
                        dst: SlotId(4),
                        left: SlotId(1),
                        right: SlotId(3),
                    },
                    TaskOp::Drop { slot: SlotId(1) },
                    TaskOp::Drop { slot: SlotId(3) },
                    TaskOp::WrapOk {
                        dst: SlotId(5),
                        src: SlotId(4),
                    },
                ],
                terminator: TaskTerminator::Exit { value: SlotId(5) },
            }],
        }
    }

    #[test]
    fn map_concat_proves_either_operand_without_recognizing_key_or_program_name() {
        for map in ["params", "query", "headers"] {
            for left_projection in [false, true] {
                let mut f = fixture();
                if let TaskOp::HttpMapGet { map: name, .. } = &mut f.states[0].operations[2] {
                    *name = map.into();
                }
                if left_projection {
                    f.states[0].operations[4] = TaskOp::StringConcat {
                        dst: SlotId(4),
                        left: SlotId(3),
                        right: SlotId(1),
                    };
                }
                assert_eq!(
                    prove(&f),
                    Some(Projection {
                        lookup: 2,
                        concat: 4,
                        temporary: SlotId(3)
                    })
                );
            }
        }
    }

    #[test]
    fn map_concat_accepts_only_the_static_key_drop_between_lookup_and_use() {
        let mut f = fixture();
        f.states[0].operations.remove(3);
        assert!(prove(&f).is_some());
        for operation in [
            TaskOp::Read { slot: SlotId(1) },
            TaskOp::Drop { slot: SlotId(0) },
            TaskOp::Move {
                dst: SlotId(1),
                src: SlotId(0),
            },
            TaskOp::Print {
                value: SlotId(1),
                newline: false,
            },
        ] {
            let mut f = fixture();
            f.states[0].operations.insert(3, operation);
            assert!(prove(&f).is_none());
        }
    }

    #[test]
    fn map_concat_retains_owned_snapshot_for_observed_or_redefined_projection() {
        for operation in [
            TaskOp::Read { slot: SlotId(3) },
            TaskOp::StringClone {
                dst: SlotId(1),
                src: SlotId(3),
            },
            TaskOp::StringConcat {
                dst: SlotId(1),
                left: SlotId(3),
                right: SlotId(3),
            },
            TaskOp::Init {
                dst: SlotId(3),
                value: TaskConstant::Str("replacement".into()),
            },
        ] {
            let mut f = fixture();
            f.states[0].operations.insert(5, operation);
            assert!(prove(&f).is_none());
        }
        let mut f = fixture();
        f.states[0].terminator = TaskTerminator::Complete { value: SlotId(3) };
        assert!(prove(&f).is_none());
    }

    #[test]
    fn map_concat_rejects_response_nullable_and_borrowed_owners() {
        for ty in [
            IrType::Named("__ku_http_response".into()),
            IrType::Nullable(Box::new(IrType::Named("__ku_http_request".into()))),
        ] {
            let mut f = fixture();
            f.slots[0].ty = TaskSlotType::Value {
                ty,
                borrowed: false,
            };
            assert!(prove(&f).is_none());
        }
        for index in [0, 2, 3] {
            let mut f = fixture();
            if let TaskSlotType::Value { borrowed, .. } = &mut f.slots[index].ty {
                *borrowed = true;
            }
            assert!(prove(&f).is_none());
        }
    }

    #[test]
    fn map_concat_does_not_borrow_across_a_state_or_await_or_backedge() {
        for terminator in [
            TaskTerminator::Jump { target: StateId(0) },
            TaskTerminator::Suspend {
                resume: StateId(0),
                cleanup: StateId(0),
            },
            TaskTerminator::Await {
                task: SlotId(1),
                dst: SlotId(4),
                ready: StateId(0),
                cleanup: StateId(0),
            },
        ] {
            let mut f = fixture();
            f.states[0].terminator = terminator;
            assert!(prove(&f).is_none());
        }
        let mut f = fixture();
        f.states.push(f.states[0].clone());
        assert!(prove(&f).is_none());
    }

    #[test]
    fn map_concat_unknown_operations_and_nonconstant_key_fall_back() {
        let mut f = fixture();
        f.states[0].operations.insert(0, TaskOp::FinallyUnwindBegin);
        assert!(prove(&f).is_none());
        let mut f = fixture();
        f.states[0].operations[1] = TaskOp::StringClone {
            dst: SlotId(2),
            src: SlotId(1),
        };
        assert!(prove(&f).is_none());
        let mut f = fixture();
        f.parameters.push(SlotId(3));
        assert!(prove(&f).is_none());
    }

    #[test]
    fn map_concat_bounds_analysis_and_rejects_invalid_slot_references() {
        let mut f = fixture();
        f.states[0]
            .operations
            .extend(vec![TaskOp::Read { slot: SlotId(1) }; 129]);
        assert!(prove(&f).is_none());
        let mut f = fixture();
        f.states[0].operations.push(TaskOp::Read {
            slot: SlotId(usize::MAX),
        });
        assert!(prove(&f).is_none());
        let mut f = fixture();
        f.parameters = vec![SlotId(0); 65];
        assert!(prove(&f).is_none());
        let mut f = fixture();
        f.parameters.push(SlotId(63));
        assert!(prove(&f).is_none());
    }
}
