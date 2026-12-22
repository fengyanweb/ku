//! A materialized subscript may alias an argument snapshot. Check the
//! explicit cleanup markers without relying on any particular temp numbers.
use super::*;
use crate::{checker::Checker, lexer::Lexer, parser::Parser};

fn lower(source: &str) -> IrProgram {
    let ast = Parser::new(Lexer::new(source).lex().unwrap())
        .parse_program()
        .unwrap();
    Checker::new().check(&ast).unwrap();
    let program = optimize_program(&lower_program(&ast).unwrap());
    verify_borrow_contract(&program).unwrap();
    program
}

fn function<'a>(program: &'a IrProgram, name: &str) -> &'a IrFunction {
    program.functions.iter().find(|f| f.name == name).unwrap()
}

fn drops(block: &IrBlock) -> impl Iterator<Item = TempId> + '_ {
    block.instructions.iter().filter_map(|inst| {
        let IrInst::Expr(IrExpr {
            kind:
                IrExprKind::Call {
                    kind: IrCallKind::Intrinsic(name),
                    args,
                    ..
                },
            ..
        }) = inst
        else {
            return None;
        };
        if name != "__ku_drop_borrow_temp" {
            return None;
        }
        let [IrExpr {
            kind: IrExprKind::Temp(id),
            ..
        }] = args.as_slice()
        else {
            panic!("explicit cleanup needs a temporary owner");
        };
        Some(*id)
    })
}

fn indexed_temps(f: &IrFunction) -> Vec<(TempId, TempId)> {
    f.blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .filter_map(|i| {
            let IrInst::Temp { id, value, .. } = i else {
                return None;
            };
            let IrExprKind::Index { target, .. } = &value.kind else {
                return None;
            };
            let IrExprKind::Temp(root) = target.kind else {
                panic!("expected a materialized receiver")
            };
            Some((*id, root))
        })
        .collect()
}

#[test]
fn computed_view_drops_array_snapshot_not_string_header() {
    let program = lower(r#"fn main(){xs=["a"+"b"] println(xs[xs.len()-1])}"#);
    let f = function(&program, "main");
    let [(alias, source)] = indexed_temps(f)[..] else {
        panic!("missing index read")
    };
    assert!(f.blocks.iter().flat_map(|b| &b.instructions).any(
        |i| matches!(i, IrInst::Temp {id, ty: IrType::Array(_), value: IrExpr {
            kind: IrExprKind::Call {kind: IrCallKind::Intrinsic(name),..}, ..
        }} if *id == source && name == "__ku_clone")
    ));
    assert_ne!(source, alias);
    assert_eq!(
        f.blocks.iter().flat_map(drops).collect::<Vec<_>>(),
        [source]
    );
}

#[test]
fn nested_materialized_views_release_only_the_outer_array() {
    let program = lower(r#"fn main(){println([["a"+"b"]][0][0])}"#);
    let f = function(&program, "main");
    let [(row, root), (_, receiver)] = indexed_temps(f)[..] else {
        panic!("expected two indexed temps")
    };
    assert_eq!(row, receiver);
    assert_eq!(f.blocks.iter().flat_map(drops).collect::<Vec<_>>(), [root]);
}

#[test]
fn failed_later_argument_and_call_exit_release_the_same_snapshot() {
    let program = lower(
        r#"
        fn Later():int! { fail "late" }
        fn Use(&s:str, n:int):int { return s.len()+n }
        fn main():null! {
            xs=["a"+"b"]
            println(Use(xs[xs.len()-1], Later()?))
            return ok(null)
        }
    "#,
    );
    let f = function(&program, "main");
    let [(alias, root)] = indexed_temps(f)[..] else {
        panic!("missing indexed argument")
    };
    assert!(!f.blocks.iter().flat_map(drops).any(|id| id == alias));
    let use_id = function(&program, "Use").id;
    let call = f
        .blocks
        .iter()
        .find(|b| {
            b.instructions.iter().any(|i| {
                matches!(i, IrInst::Temp{ value: IrExpr { kind: IrExprKind::Call{
            kind:IrCallKind::Direct(id), .. }, .. }, .. } if *id == use_id)
            })
        })
        .unwrap();
    let IrTerminator::SyncGuard {
        continue_block,
        cleanup_block,
    } = call.terminator
    else {
        panic!("missing guard after the consumer");
    };
    let err = f
        .blocks
        .iter()
        .find_map(|b| match b.terminator {
            IrTerminator::ResultBranch { err_block, .. } => Some(err_block),
            _ => None,
        })
        .unwrap();
    for target in [err, continue_block, cleanup_block] {
        let block = f.blocks.iter().find(|b| b.id == target).unwrap();
        assert_eq!(drops(block).collect::<Vec<_>>(), [root], "{}", block.name);
    }
}

#[test]
fn borrowed_parameter_and_earlier_root_are_never_taken_by_a_view_call() {
    let program = lower(
        r#"
        fn Show(&xs:[str]) { println(xs[xs.len()-1]) }
        fn main(){Show(["a"+"b"])}
    "#,
    );
    assert!(function(&program, "Show")
        .blocks
        .iter()
        .flat_map(drops)
        .next()
        .is_none());
    let alias = IrExpr {
        kind: IrExprKind::Temp(TempId(3)),
        ty: IrType::Str,
    };
    let root = IrExpr {
        kind: IrExprKind::Temp(TempId(1)),
        ty: IrType::Array(Box::new(IrType::Str)),
    };
    let roots = HashMap::from([(TempId(3), Some(root.clone()))]);
    assert_eq!(borrow_temporary_owner(&alias, 1, &roots), Some(&root));
    assert_eq!(borrow_temporary_owner(&alias, 2, &roots), None);
    let external = HashMap::from([(TempId(3), None)]);
    assert_eq!(borrow_temporary_owner(&alias, 0, &external), None);
}
