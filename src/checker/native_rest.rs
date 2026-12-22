use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LiteralSource {
    Scalars,
    Tree,
}

// Only a closed literal can prove the tags of its descendants. In particular,
// embedding a variable previously changed with a bracket store is not proof.
fn literal_tree(expr: &Expr, depth: usize) -> bool {
    if depth > MAX_CHECK_DEPTH {
        return false;
    }
    match &expr.kind {
        ExprKind::ObjectLiteral { fields } => fields
            .iter()
            .all(|(_, value)| literal_tree(value, depth + 1)),
        ExprKind::Array(items) => items.iter().all(|value| literal_tree(value, depth + 1)),
        ExprKind::Literal(_) => true,
        _ => false,
    }
}

impl LiteralSource {
    pub(super) fn of(expr: &Expr) -> Self {
        if literal_tree(expr, 0) {
            Self::Tree
        } else {
            Self::Scalars
        }
    }
}

impl Checker {
    /// Capture the proof before consuming the source invalidates its binding.
    pub(super) fn native_pattern_source(&self, expr: &Expr) -> Option<LiteralSource> {
        let facts = self.native_field_facts.as_ref()?;
        let source = match &expr.kind {
            ExprKind::Call { callee, args } if args.is_empty() => match &callee.kind {
                ExprKind::Field { target, name } if name == "clone" => target.as_ref(),
                _ => return None,
            },
            _ => expr,
        };
        match &source.kind {
            ExprKind::ObjectLiteral { .. } => Some(LiteralSource::of(source)),
            ExprKind::Variable(name) => {
                let binding = self.scopes.iter().rev().find_map(|scope| scope.get(name))?;
                let site = facts.literal_object_bindings.get(&binding.binding_id)?;
                Some(if facts.literal_trees.contains(site) {
                    LiteralSource::Tree
                } else {
                    LiteralSource::Scalars
                })
            }
            _ => None,
        }
    }

    /// Give every independently owned fresh projection its own invalidation
    /// site. Normal store, capture and loop replay checks still apply.
    pub(super) fn record_native_literal_site(
        &mut self,
        name: &str,
        site: &impl Sized,
        source: LiteralSource,
    ) {
        if let (Some(facts), Some(binding)) = (
            &mut self.native_field_facts,
            self.scopes.last().and_then(|scope| scope.get(name)),
        ) {
            let site = std::ptr::from_ref(site) as usize;
            facts
                .literal_object_bindings
                .insert(binding.binding_id, site);
            if source == LiteralSource::Tree {
                facts.literal_trees.insert(site);
            }
        }
    }

    /// A direct scalar-only literal binding has no mutable descendants or
    /// callable fields. An intrinsic read must still check that it is live.
    /// Captures, writes and escapes continue to invalidate the entire site.
    pub(super) fn plain_native_object(&self, target: &Expr) -> bool {
        let (Some(facts), ExprKind::Variable(name)) = (&self.native_field_facts, &target.kind)
        else {
            return false;
        };
        let Some(binding) = self.scopes.iter().rev().find_map(|scope| scope.get(name)) else {
            return false;
        };
        facts
            .literal_object_bindings
            .contains_key(&binding.binding_id)
            && matches!(&binding.ty, Type::Object(fields) if fields.values().all(is_native_object_scalar))
    }

    pub(super) fn plain_native_read_method(name: &str, args: &[Expr]) -> bool {
        match (name, args) {
            ("clone", []) => true,
            ("get_or", [key, default]) => {
                matches!(key.kind, ExprKind::Literal(Literal::String(_)))
                    && matches!(
                        default.kind,
                        ExprKind::Literal(
                            Literal::Null
                                | Literal::Bool(_)
                                | Literal::Int(_)
                                | Literal::Float(_)
                                | Literal::String(_)
                        )
                    )
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer::Lexer, parser::Parser};

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn tagged_object_fields_keep_lookup_context_across_mutation() {
        for code in [
            r#"a={v:7} b={item:a["v"]?} println(b.item.as_int()?)"#,
            r#"a={v:"x"} b={item:a["v"]?} b["item"]="y" println(b.item.as_str()?)"#,
            r#"a={v:{n:2}} b={item:a["v"]?} d=b.item.take("n")? println(d.as_int()?)"#,
        ] {
            let source = format!("fn main():null! {{ {code} return ok(null) }}");
            let program = Parser::new(Lexer::new(&source).lex().unwrap())
                .parse_program()
                .unwrap();
            let facts = Checker::new().check_with_native_fields(&program).unwrap();
            assert!(facts
                .object_fields
                .values()
                .any(|ty| matches!(ty, TypeName::Custom(name) if name == "__ku_value")));
            assert!(facts.ordinary_objects.is_empty());
            let ir = crate::ir::lower_sync_with_fields(&program, facts).unwrap();
            crate::ir::verify_borrow_contract(&crate::ir::optimize_program(&ir)).unwrap();
        }
    }

    #[test]
    fn strict_field_facts_survive_pure_reads_but_not_a_tag_change() {
        let check = |tail: &str| {
            let source = format!(
                r#"fn main() {{
                o = {{ a:1, b:"old" }}
                copy = o.clone()
                println(o.b)
                println(o["b"])
                println(o.get_or("absent", null))
                {tail}
            }}"#
            );
            let program = Parser::new(Lexer::new(&source).lex().unwrap())
                .parse_program()
                .unwrap();
            let facts = Checker::new().check_with_native_fields(&program).unwrap();
            let (site, _) = facts.ordinary_objects.values().next().unwrap();
            // Capturing the same field can create a second occurrence.
            // Both must be tied to the original binding and invalidated together.
            assert!(facts
                .ordinary_objects
                .values()
                .all(|(other, _)| other == site));
            !facts.invalidated_object_literals.contains(site)
        };
        assert!(check(""));
        assert!(!check(r#"o["b"]=42"#));
        assert!(!check(r#"o = { a:2, b:"old" }"#));
        assert!(!check(r#"read = () => o.b"#));
        assert!(!check(r#"key="b" println(o[key])"#));
        assert!(!check(r#"d="default" println(o.get_or("missing",d))"#));
    }
}
