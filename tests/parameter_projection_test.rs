//! Owned aggregate parameters support writes to their contents, not rebinding.
use ku::{
    cli::{check_source, run_source},
    interpreter::Interpreter,
    lexer::Lexer,
    parser::Parser,
};

fn unchecked(source: &str) -> ku::error::KuResult<()> {
    let program = Parser::new(Lexer::new(source).tokenize().unwrap())
        .parse_program()
        .unwrap();
    Interpreter::new().run(program)
}

#[test]
fn parameter_projection_keeps_argument_ownership_and_mutates_contents() {
    let source = r#"
struct Row { name:str, count:int, ids:[int] }
fn Shift(ids:[int],base:int):[int] {
    for i in ids.len() { ids[i]=ids[i]+base }
    return ids
}
fn Store(words:[str],pos:int,&replacement:str):[str] {
    words[pos]=replacement.clone()
    return words
}
fn Flags(bits:[bool]):bool {
    bits[1]=bits[0]
    return bits[1]
}
fn Update(row:Row):Row {
    row.name="new"+" value"
    row.count+=2
    row.ids[0]+=4
    return row
}
fn main() {
    original=[2,5]
    shifted=Shift(original.clone(),3)
    if (shifted[0]!=5 || shifted[1]!=8 || original[0]!=2) panic("shift")
    s="new"+" text"
    changed=Store(["old","kept"],0,s)
    if (changed[0]!=s || changed[1]!="kept") panic("store")
    if (!Flags([true,false])) panic("flags")
    row=Row{name:"before",count:5,ids:original}
    next=Update(row)
    if (next.name!="new value" || next.count!=7 || next.ids[0]!=6) panic("record")
}
"#;
    run_source("parameter_projection.ku", source).unwrap();
}

#[test]
fn parameter_projection_keeps_synchronous_capture_and_closure_parameter_semantics() {
    let source = r#"
fn Capture(values:[int]):int {
    setter=() => { values[0]=9 return 0 }
    setter()
    return values[0]
}
fn main() {
    mutate=(xs:[int]):int => { xs[0]+=7 return xs[0] }
    if (mutate([4])!=11 || Capture([1])!=9) panic("closure")
}
"#;
    run_source("parameter_capture.ku", source).unwrap();
}

#[test]
fn parameter_projection_rejects_rebinding_constants_and_borrowed_roots() {
    for (source, message) in [
        (
            "fn f(v:[int]) { v=[2] } fn main() { f([1]) }",
            "immutable variable",
        ),
        (
            "fn f(v:int) { v+=1 } fn main() { f(1) }",
            "immutable variable",
        ),
        (
            "fn f(&v:[int]) { v[0]=2 } fn main() { x=[1] f(x) }",
            "borrowed parameter",
        ),
        ("fn main() { ITEMS=[1] ITEMS[0]=2 }", "immutable variable"),
        (
            "struct Row { ids:[int] } fn main() { FIXED=Row{ids:[2]} FIXED.ids[0]=1 }",
            "immutable variable",
        ),
    ] {
        for err in [
            check_source("bad_projection.ku", source).expect_err(source),
            unchecked(source).expect_err(source),
        ] {
            assert!(err.message.contains(message), "{source}: {err}");
        }
    }
}

#[test]
fn parameter_projection_preserves_bounds_and_move_diagnostics() {
    let bounds = "fn f(v:[int],i:int) { v[i]=3 } fn main() { f([1],1) }";
    let err = run_source("projection_index.ku", bounds).unwrap_err();
    assert!(err.message.contains("out of bounds"), "{err}");
    let moved = "fn f(v:[int]) { other=v v[0]=3 println(other[0]) } fn main() { f([1]) }";
    let err = check_source("moved_projection.ku", moved).unwrap_err();
    assert!(err.message.contains("mov"), "{err}");
}

// Existing Ku source constants are declared by assignment. A parameter
// uses the owner's mode even when the parameter name is capitalized.
#[test]
fn owned_parameter_projection_does_not_rebind_an_uppercase_local() {
    let src = r#"fn f(ITEMS:[int]): int { ITEMS[0]+=1 return ITEMS[0] } fn main() { if(f([1])!=2) panic("value") }"#;
    check_source("upper.ku", src).unwrap();
    unchecked(src).unwrap();
    let rebind = "fn f(ITEMS:[int]) { ITEMS=[2] } fn main() { f([1]) }";
    assert!(check_source("rebind.ku", rebind).is_err());
    assert!(unchecked(rebind).is_err());
}

#[test]
fn callback_updates_survive_projection_and_evaluate_once() {
    run_source(
        "callback.ku",
        r#"
fn Change(v:[int]):int {
    idx=() => { v[1]+=1 return 0 }
    v[idx()]=7
    v[idx()]+=3
    return v[1]*100+v[0]
}
fn Copy<T>(&x:T):T { return x.clone() }
fn main() {
    if(Change([1,2])!=410) panic("overwritten callback")
    if(Copy(42)!=42 || Copy(1.25)!=1.25 || !Copy(true)) panic("scalar")
}
"#,
    )
    .unwrap();
}
