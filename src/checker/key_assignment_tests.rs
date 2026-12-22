use super::*;
use crate::{lexer::Lexer, parser::Parser};

fn check_both(source: &str) -> [KuResult<()>; 2] {
    let program = Parser::new(Lexer::new(source).lex().unwrap())
        .parse_program()
        .unwrap();
    [
        Checker::new().check(&program),
        Checker::new().check_with_native_fields(&program).map(drop),
    ]
}

fn accepts(source: &str) {
    for result in check_both(source) {
        result.unwrap_or_else(|error| panic!("{error}\n{source}"));
    }
}

fn rejects(source: &str, message: &str, code: Option<&str>) {
    for result in check_both(source) {
        let error = result.expect_err(source);
        assert!(error.message.contains(message), "{error}\n{source}");
        if let Some(code) = code {
            let diagnostic = error.diagnostic_data("key.ku", source);
            assert_eq!(diagnostic.code, code, "{error}\n{source}");
            assert!(!diagnostic.helps.is_empty());
        }
    }
}

#[test]
fn constants_reject_projection_writes_in_both_checker_modes() {
    for body in [
        r#"M={} M["x"]=2"#,
        r#"M={x:1} k="x" M[k]=2"#,
        "M={x:1} M.x=2",
        "M={x:1} M.x+=2",
        "M=[1] M[0]=2",
        "M:[int]=[1] M[0]+=2",
        "M={items:[1]} M.items[0]=2",
        "M=Box{n:1} M.n+=1",
    ] {
        rejects(
            &format!("struct Box {{ n:int }} fn main() {{ {body} }}"),
            "cannot assign to immutable variable 'M'",
            None,
        );
    }
}

#[test]
fn constant_reads_moves_and_distinct_owners_stay_legal() {
    accepts("fn main(){ M={n:1} println(M.n) duplicate=M.clone() duplicate.n=2 moved=M println(moved.n) }");
    accepts("fn main(){ ITEMS_2=[1] a=ITEMS_2.clone() a[0]+=2 println(ITEMS_2[0]) }");
    accepts("fn main(){ Mix={n:1} Mix.n=2 println(Mix.n) }");
    // Parameters and loop bindings are not declarations of source constants.
    accepts("fn Write(M:[int]) { M[0]=2 } fn main() { Write([1]) }");
    accepts("fn main(){ for M in [[1]] { M[0]=2 println(M[0]) } }");
}

#[test]
fn object_key_stores_require_owned_strings() {
    for source in [
        r#"fn Put(&key:str){ m={} m[key]=2 } fn main(){}"#,
        r#"fn Put(&key:str){ m={x:1} m[key]=2 } fn main(){}"#,
        r#"fn Put(&keys:[str]){ m={} m[keys[0]]=2 } fn main(){}"#,
        "struct Keys { item:str } fn Put(&keys:Keys){ m={} m[keys.item]=2 } fn main(){}",
    ] {
        rejects(source, "object key assignment", Some("E0917"));
    }
    accepts(r#"fn Put(&key:str){ m={} m[key.clone()]=2 println(key) } fn main(){}"#);
    accepts(r#"fn Put(&key:str){ k=key.clone() m={} m[k]=2 println(k) } fn main(){}"#);
    accepts(r#"fn main(){ key="x" m={} m[key]=1 m[key]=2 println(key) }"#);
    accepts("fn Read(&key:int){ a=[2] a[key]=4 println(a[0]) } fn main(){}");
}

#[test]
fn assignment_preserves_borrow_and_move_diagnostic_precedence() {
    rejects(
        "fn Change(&M:[int]){ M[0]=3 } fn main(){}",
        "cannot modify through borrowed parameter",
        Some("E0910"),
    );
    rejects(
        r#"fn main(){ key="x" m={} m[key]=key }"#,
        "use of moved value",
        Some("E0901"),
    );
    rejects(
        r#"fn Put(&key:str){ m={} m["x"]=1 println(m.get_or(key,0)) } fn main(){}"#,
        "object.get_or",
        Some("E0917"),
    );
}
