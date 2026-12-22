use super::*;
use std::collections::HashSet;

/// Nullable projections and array item headers are local views. Read them only
/// in their creating state while the owner remains unchanged. Owning uses
/// require an explicit transfer. This also checks hand-authored Task IR.
pub(super) fn validate_views(function: &TaskFunction, budget: &mut Budget) -> KuResult<()> {
    let projected: HashSet<_> = function
        .states
        .iter()
        .flat_map(|state| &state.operations)
        .filter_map(|operation| match operation {
            TaskOp::Collection {
                dst,
                operation: TaskCollectionOperation::NullableView,
                ..
            }
            | TaskOp::ArrayRead { dst, .. }
                if matches!(
                    function.slots.get(dst.0).map(|slot| &slot.ty),
                    Some(TaskSlotType::Value { borrowed: true, .. })
                ) =>
            {
                Some(*dst)
            }
            _ => None,
        })
        .collect();
    if projected.is_empty() {
        return Ok(());
    }
    for state in &function.states {
        let mut live_views: HashMap<SlotId, SlotId> = HashMap::new();
        for operation in &state.operations {
            let destination = operation_destination(operation);
            let mut copy = operation.clone();
            let mut inputs = Vec::new();
            source_op_slots(&mut copy, &mut |slot| {
                if Some(*slot) != destination {
                    inputs.push(*slot);
                }
            });
            budget.spend_many(inputs.len().saturating_add(1))?;
            if inputs
                .iter()
                .any(|slot| projected.contains(slot) && !live_views.contains_key(slot))
            {
                return Err(invalid(
                    "borrowed view outlives its creating state or unchanged owner",
                ));
            }
            if let Some(destination) = destination {
                live_views.retain(|view, owner| *view != destination && *owner != destination);
            }
            let readonly = matches!(
                operation,
                TaskOp::ArrayClone { .. }
                    | TaskOp::ArrayLen { .. }
                    | TaskOp::StringLen { .. }
                    | TaskOp::StringClone { .. }
                    | TaskOp::PrimitiveString { .. }
                    | TaskOp::TextSpan { .. }
                    | TaskOp::StringConcat { .. }
                    | TaskOp::ArrayRead { .. }
                    | TaskOp::RecordField { take: false, .. }
                    | TaskOp::ArrayTryGet { .. }
                    | TaskOp::Unary { .. }
                    | TaskOp::Binary { .. }
                    | TaskOp::Read { .. }
                    | TaskOp::Print { .. }
                    | TaskOp::Collection {
                        operation: TaskCollectionOperation::Text(_)
                            | TaskCollectionOperation::Concat
                            | TaskCollectionOperation::Push
                            | TaskCollectionOperation::First
                            | TaskCollectionOperation::Last
                            | TaskCollectionOperation::MapBuffer
                            | TaskCollectionOperation::MapField
                            | TaskCollectionOperation::NullableClone
                            | TaskCollectionOperation::NullableView
                            | TaskCollectionOperation::NullableIsNull,
                        ..
                    }
            );
            if !readonly {
                live_views.retain(|_, owner| !inputs.contains(owner));
            }
            if let TaskOp::Collection {
                dst,
                operation: TaskCollectionOperation::NullableViewEnd,
                ..
            } = operation
            {
                live_views.remove(dst);
            }
            // Retire descendants as well, even when the same parent slot
            // will be rebound by this operation. Otherwise an old leaf view
            // could silently refer to a detached owner.
            while let Some(stale) = live_views.iter().find_map(|(slot, owner)| {
                (projected.contains(owner) && !live_views.contains_key(owner)).then_some(*slot)
            }) {
                budget.spend_many(live_views.len())?;
                live_views.remove(&stale);
            }
            if let TaskOp::Collection {
                dst,
                source: Some(owner),
                operation: TaskCollectionOperation::NullableView,
                ..
            }
            | TaskOp::ArrayRead {
                dst, array: owner, ..
            } = operation
            {
                if projected.contains(dst) {
                    live_views.insert(*dst, *owner);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(operations: Vec<TaskOp>) -> TaskFunction {
        TaskFunction {
            id: TaskFunctionId(0),
            name: "view".into(),
            parameters: vec![],
            entry: StateId(0),
            slots: vec![
                TaskSlot {
                    ty: TaskSlotType::Value {
                        ty: IrType::Nullable(Box::new(IrType::Str)),
                        borrowed: false,
                    },
                },
                TaskSlot {
                    ty: TaskSlotType::Value {
                        ty: IrType::Str,
                        borrowed: true,
                    },
                },
                TaskSlot {
                    ty: TaskSlotType::Value {
                        ty: IrType::Int,
                        borrowed: false,
                    },
                },
            ],
            states: vec![TaskState {
                operations,
                terminator: TaskTerminator::Terminate,
            }],
            result: IrType::Result(Box::new(IrType::Null)),
        }
    }

    #[test]
    fn map_item_view_requires_a_live_unmodified_vector() {
        let view = TaskOp::ArrayRead {
            dst: SlotId(1),
            array: SlotId(0),
            index: SlotId(2),
        };
        let read = TaskOp::StringLen {
            dst: SlotId(2),
            src: SlotId(1),
            bytes: false,
        };
        let array = |ops| {
            let mut f = fixture(ops);
            f.slots.push(TaskSlot {
                ty: TaskSlotType::Value {
                    ty: IrType::Str,
                    borrowed: false,
                },
            });
            f.slots[0].ty = TaskSlotType::Value {
                ty: IrType::Array(Box::new(IrType::Str)),
                borrowed: false,
            };
            f
        };
        validate_views(
            &array(vec![view.clone(), read.clone()]),
            &mut Budget { remaining: 1000 },
        )
        .expect("immediate element access");
        for invalidate in [
            TaskOp::Drop { slot: SlotId(0) },
            TaskOp::ArrayTake {
                dst: SlotId(3),
                array: SlotId(0),
                index: SlotId(2),
            },
            TaskOp::Collection {
                dst: SlotId(1),
                source: Some(SlotId(1)),
                other: None,
                operation: TaskCollectionOperation::NullableViewEnd,
            },
        ] {
            let invalid = array(vec![view.clone(), invalidate, read.clone()]);
            assert!(validate_views(&invalid, &mut Budget { remaining: 1000 }).is_err());
        }
        let mut edge = array(vec![view]);
        edge.states[0].terminator = TaskTerminator::Jump { target: StateId(1) };
        edge.states.push(TaskState {
            operations: vec![read],
            terminator: TaskTerminator::Terminate,
        });
        assert!(validate_views(&edge, &mut Budget { remaining: 1000 }).is_err());
    }

    #[test]
    fn nested_row_rebinding_invalidates_every_older_leaf() {
        let row = TaskOp::ArrayRead {
            dst: SlotId(3),
            array: SlotId(0),
            index: SlotId(2),
        };
        let leaf = TaskOp::ArrayRead {
            dst: SlotId(1),
            array: SlotId(3),
            index: SlotId(2),
        };
        let read = TaskOp::StringLen {
            src: SlotId(1),
            dst: SlotId(2),
            bytes: false,
        };
        let check = |operations| {
            let mut f = fixture(operations);
            let array = IrType::Array(Box::new(IrType::Str));
            f.slots[0].ty = TaskSlotType::Value {
                ty: IrType::Array(Box::new(array.clone())),
                borrowed: false,
            };
            f.slots.push(TaskSlot {
                ty: TaskSlotType::Value {
                    ty: array,
                    borrowed: true,
                },
            });
            validate_views(&f, &mut Budget { remaining: 1000 })
        };
        check(vec![row.clone(), leaf.clone(), read.clone()]).expect("read in creating state");
        for retire in [
            row.clone(),
            TaskOp::Drop { slot: SlotId(0) },
            TaskOp::Collection {
                dst: SlotId(3),
                source: Some(SlotId(3)),
                other: None,
                operation: TaskCollectionOperation::NullableViewEnd,
            },
        ] {
            assert!(check(vec![
                row.clone(),
                leaf.clone(),
                retire,
                row.clone(),
                read.clone()
            ])
            .is_err());
        }
    }

    #[test]
    fn nullable_view_cannot_survive_owner_retirement_or_a_state_edge() {
        let view = TaskOp::Collection {
            dst: SlotId(1),
            source: Some(SlotId(0)),
            other: None,
            operation: TaskCollectionOperation::NullableView,
        };
        let read = TaskOp::StringLen {
            dst: SlotId(2),
            src: SlotId(1),
            bytes: false,
        };
        let drop = TaskOp::Drop { slot: SlotId(0) };
        let valid = fixture(vec![view.clone(), read.clone(), drop.clone()]);
        validate_views(&valid, &mut Budget { remaining: 1000 })
            .expect("read ends before owner retirement");
        let retired = fixture(vec![view.clone(), drop, read.clone()]);
        assert!(validate_views(&retired, &mut Budget { remaining: 1000 }).is_err());
        let mut edge = fixture(vec![view]);
        edge.states[0].terminator = TaskTerminator::Jump { target: StateId(1) };
        edge.states.push(TaskState {
            operations: vec![read],
            terminator: TaskTerminator::Terminate,
        });
        assert!(validate_views(&edge, &mut Budget { remaining: 1000 }).is_err());
    }
}
