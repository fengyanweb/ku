//! The existing KuValue ABI already represents a disjoint primitive sum.
//! Collapse duplicates after generic substitution and keep the narrow nullable
//! layout for a single non-null arm. No new per-program runtime registration.
use super::*;

// Same C representation as KuValue. No reachable arm owns storage.
// Keep ownership in the IR type, never infer it from the active tag.
const COPY: &str = "@ku_copy_sum";

pub(crate) fn copy_sum(ty: &IrType) -> bool {
    matches!(ty, IrType::Named(n) if n == COPY)
}

pub(crate) fn tagged_name(name: &str) -> bool {
    matches!(name, "__ku_value" | COPY)
}

pub(super) fn lower(parts: &[TypeName], lower_one: impl Fn(&TypeName) -> IrType) -> IrType {
    fn collect<'a>(parts: &'a [TypeName], out: &mut Vec<&'a TypeName>) {
        for part in parts {
            if let TypeName::Union(inner) = part {
                collect(inner, out);
            } else if !out.contains(&part) {
                out.push(part);
            }
        }
    }
    let mut members = Vec::new();
    collect(parts, &mut members);
    match members.as_slice() {
        [only] => lower_one(only),
        [TypeName::Null, t] | [t, TypeName::Null] => nullable::nullable_type(lower_one(t)),
        [_, _, ..]
            if members.iter().all(|t| {
                matches!(
                    t,
                    TypeName::String
                        | TypeName::Int
                        | TypeName::Float
                        | TypeName::Bool
                        | TypeName::Null
                )
            }) =>
        {
            IrType::Named(
                if members.contains(&&TypeName::String) {
                    "__ku_value"
                } else {
                    COPY
                }
                .into(),
            )
        }
        [_, _, ..] => nominal(&members, lower_one),
        _ => IrType::Unknown,
    }
}

pub(crate) fn is_scalar(ty: &IrType) -> bool {
    let ty = match ty {
        IrType::Nullable(inner) => inner.as_ref(),
        _ => ty,
    };
    matches!(
        ty,
        IrType::Int | IrType::Float | IrType::Bool | IrType::Str | IrType::Null
    )
}

pub(super) fn needs_tag(actual: &IrType, expected: Option<&IrType>) -> bool {
    matches!(expected,Some(IrType::Named(name)) if tagged_name(name)) && is_scalar(actual)
}

// Sums with nominal members use the ordinary enum ABI. Use a compiler-only
// marker outside the identifier grammar. The canonical suffix has no colons
// (constructor IR uses colons) and includes the complete UTF-8 nominal name.
const PREFIX: &str = "@ku_sum_";

fn code(ty: &IrType) -> Option<String> {
    Some(match ty {
        IrType::Array(inner) => format!("a{}", code(inner)?),
        IrType::Int => "i".into(),
        IrType::Float => "f".into(),
        IrType::Bool => "b".into(),
        IrType::Str => "s".into(),
        IrType::Null => "n".into(),
        IrType::Named(name) if !name.contains(':') && !name.is_empty() => {
            use std::fmt::Write;
            let mut key = String::from("r");
            for byte in name.bytes() {
                write!(key, "{byte:02x}").unwrap();
            }
            key
        }
        _ => return None,
    })
}

fn nominal(members: &[&TypeName], lower_one: impl Fn(&TypeName) -> IrType) -> IrType {
    let Some(mut keys) = members
        .iter()
        .map(|part| code(&lower_one(part)))
        .collect::<Option<Vec<_>>>()
    else {
        return IrType::Unknown;
    };
    keys.sort_unstable();
    keys.dedup();
    if keys.len() < 2 || keys.iter().map(String::len).sum::<usize>() > 4096 {
        return IrType::Unknown;
    }
    enum_ir_type(&format!("{PREFIX}{}", keys.join("_")))
}

pub(crate) fn name(ty: &IrType) -> Option<&str> {
    let IrType::Named(raw) = ty else { return None };
    enum_type_name(raw).filter(|s| s.starts_with(PREFIX))
}

/// A wider nominal sum needs a different discriminant, even when its
/// payload layout is identical. A View only retags borrowed headers.
pub(crate) fn repack(source: &IrType, target: &IrType) -> bool {
    source != target
        && name(target).is_some()
        && (name(source).is_some()
            || matches!(source, IrType::Nullable(_))
            || matches!(source,IrType::Named(n) if tagged_name(n)))
}

pub(crate) fn tag(sum: &IrType, arm: &IrType) -> Option<usize> {
    let key = name(sum)?.strip_prefix(PREFIX)?;
    let slot = code(arm)?;
    key.split('_').position(|part| part == slot)
}

pub(super) fn inject(sum: &IrType, tag: usize, value: IrExpr) -> IrExpr {
    let label = name(sum).expect("resolved sum");
    let (fields, args) = if value.ty == IrType::Null {
        ("", vec![])
    } else {
        ("item", vec![value])
    };
    intrinsic_expr(
        format!("__ku_enum:{label}:V{tag}:{tag}:{fields}"),
        args,
        sum.clone(),
    )
}

// No global registry. Register exactly the shapes present in this translation
// unit. Resolve nominal descriptors against real declarations, never freeform
// C names. The usual layout dependency graph rejects value cycles.
pub(super) fn register(program: &mut IrProgram) -> KuResult<()> {
    use std::collections::BTreeSet;
    fn visit(ty: &IrType, seen: &mut BTreeSet<String>) {
        match ty {
            IrType::Result(t) | IrType::Cell(t) | IrType::Nullable(t) | IrType::Array(t) => {
                visit(t, seen)
            }
            IrType::Closure { params, ret, .. } => {
                visit(ret, seen);
                for p in params {
                    visit(p, seen)
                }
            }
            _ => {
                if let Some(n) = name(ty) {
                    seen.insert(n.to_owned());
                }
            }
        }
    }
    let mut labels = BTreeSet::new();
    let layouts = &mut program.layouts;
    for field in layouts.structs.iter().flat_map(|l| &l.fields).chain(
        layouts
            .enums
            .iter()
            .flat_map(|l| &l.variants)
            .flat_map(|v| &v.fields),
    ) {
        visit(&field.ty, &mut labels);
    }
    for f in &program.functions {
        visit(&f.return_type, &mut labels);
        for p in &f.params {
            visit(&p.ty, &mut labels);
        }
        for ins in f.blocks.iter().flat_map(|b| &b.instructions) {
            match ins {
                IrInst::Temp { ty, .. }
                | IrInst::Let { ty, .. }
                | IrInst::BindOk { ty, .. }
                | IrInst::CellNew { ty, .. } => visit(ty, &mut labels),
                _ => (),
            }
        }
    }
    if labels.is_empty() {
        return Ok(());
    }
    let mut types = HashMap::new();
    for ty in [
        IrType::Int,
        IrType::Bool,
        IrType::Str,
        IrType::Float,
        IrType::Null,
    ]
    .into_iter()
    .chain(
        layouts
            .structs
            .iter()
            .map(|s| IrType::Named(s.name.clone())),
    ) {
        if let Some(k) = code(&ty) {
            types.insert(k, ty);
        }
    }
    for label in labels {
        if layouts
            .enums
            .iter()
            .any(|s| s.name == label.replace('@', "_"))
        {
            return Err(KuError::message(
                "native union has a conflicting enum layout",
            ));
        }
        let mut variants = Vec::new();
        for (tag, k) in label[PREFIX.len()..].split('_').enumerate() {
            let base = k.trim_start_matches('a');
            let mut ty = types.get(base).cloned().ok_or_else(|| {
                KuError::message("union requires a declared record or scalar payload")
            })?;
            for _ in base.len()..k.len() {
                ty = IrType::Array(Box::new(ty));
            }
            let fields = if ty == IrType::Null {
                vec![]
            } else {
                vec![IrFieldLayout {
                    name: "item".into(),
                    ty,
                    offset: 0,
                    is_async_callable: false,
                }]
            };
            variants.push(IrVariantLayout {
                name: format!("V{tag}"),
                tag,
                fields,
            });
        }
        layouts.enums.push(IrEnumLayout {
            name: label,
            variants,
        });
    }
    Ok(())
}

// The checker has already resolved legal binary operators. For an
// int|float operand the other runtime tag determines which checked operation
// applies. Keep plain scalars and the separate comparison lowering unchanged.
pub(super) fn numeric(op: BinaryOp, a: &IrType, b: &IrType) -> Option<(IrExpr, IrType)> {
    let union = |t: &IrType| matches!(t,IrType::Named(n)if tagged_name(n));
    let accepts = |t: &IrType| union(t) || matches!(t, IrType::Int | IrType::Float);
    if !(union(a) || union(b)) || !accepts(a) || !accepts(b) {
        return None;
    }
    let id = match op {
        BinaryOp::Add => 0,
        BinaryOp::Subtract => 1,
        BinaryOp::Multiply => 2,
        BinaryOp::Divide => 3,
        BinaryOp::Remainder => 4,
        BinaryOp::Less => 5,
        BinaryOp::LessEqual => 6,
        BinaryOp::Greater => 7,
        BinaryOp::GreaterEqual => 8,
        _ => return None,
    };
    let ty = if id >= 5 {
        IrType::Bool
    } else if a == &IrType::Float || b == &IrType::Float {
        IrType::Float
    } else {
        IrType::Named(COPY.into())
    };
    Some((int_literal(id), ty))
}

// Each changed parameter/result moves Float -> COPY at most once. All
// iterations also spend the original shared lowering budget. Do not widen
// unrelated numeric calls or force integer-only division through a double.
pub(super) fn refine_numeric(
    functions: &[IrFunction],
    signatures: &mut HashMap<String, FunctionSig>,
    callbacks: &mut CallbackRules,
) -> bool {
    fn widen(slot: &mut IrType, value: &IrExpr) -> bool {
        if *slot != IrType::Float || !copy_sum(&value.ty) {
            return false;
        }
        *slot = value.ty.clone();
        true
    }
    let mut changed = false;
    for f in functions {
        for block in &f.blocks {
            if let IrTerminator::Return(Some(value)) = &block.terminator {
                if copy_sum(&value.ty) {
                    if f.is_closure_body && f.return_type == IrType::Float {
                        changed |= callbacks.include(callable(&f.params, &f.return_type));
                    }
                    if let Some(sig) = signatures.get_mut(&f.name).filter(|sig| sig.id == f.id) {
                        if widen(&mut sig.returns, value) {
                            changed = true;
                            callbacks.widened.insert(sig.id);
                        }
                    }
                }
            }
            for ins in &block.instructions {
                let IrInst::Temp { value, .. } = ins else {
                    continue;
                };
                if let IrExprKind::Call {
                    callee,
                    kind: IrCallKind::Indirect,
                    args,
                } = &value.kind
                {
                    if let IrType::Closure { params, .. } = &callee.ty {
                        if params
                            .iter()
                            .zip(args)
                            .any(|(p, a)| p == &IrType::Float && copy_sum(&a.ty))
                        {
                            changed |= callbacks.include(callee.ty.clone());
                        }
                    }
                }
                let IrExprKind::Call {
                    callee,
                    kind: IrCallKind::Direct(id),
                    args,
                } = &value.kind
                else {
                    continue;
                };
                if !args.iter().any(|arg| copy_sum(&arg.ty)) {
                    continue;
                }
                let IrExprKind::Local(name) = &callee.kind else {
                    continue;
                };
                if let Some(sig) = signatures.get_mut(name).filter(|sig| sig.id == *id) {
                    for (slot, arg) in sig.params.iter_mut().zip(args) {
                        if widen(slot, arg) {
                            changed = true;
                            callbacks.widened.insert(sig.id);
                        }
                    }
                }
            }
        }
    }
    // A function used both directly and by value must keep a single ABI
    // across the thunk and every consumer of that precise callback shape.
    for sig in signatures.values() {
        if callbacks.referenced.contains(&sig.id) && callbacks.widened.contains(&sig.id) {
            changed |= callbacks.include(signature(sig));
        }
    }
    if !callbacks.shapes.is_empty() {
        for sig in signatures.values_mut() {
            if callbacks.referenced.contains(&sig.id) && callbacks.matches(&signature(sig)) {
                for slot in sig
                    .params
                    .iter_mut()
                    .chain(std::iter::once(&mut sig.returns))
                {
                    changed |= promote(slot);
                }
            }
            for slot in sig
                .params
                .iter_mut()
                .chain(std::iter::once(&mut sig.returns))
            {
                changed |= callbacks.rewrite(slot);
            }
        }
    }
    changed
}

fn signature(sig: &FunctionSig) -> IrType {
    IrType::Closure {
        params: sig.params.clone(),
        param_modes: sig.param_modes.clone(),
        ret: Box::new(sig.returns.clone()),
    }
}
fn callable(params: &[IrParam], ret: &IrType) -> IrType {
    IrType::Closure {
        params: params.iter().map(|p| p.ty.clone()).collect(),
        param_modes: params.iter().map(|p| p.mode).collect(),
        ret: Box::new(ret.clone()),
    }
}
fn promote(ty: &mut IrType) -> bool {
    if *ty != IrType::Float {
        return false;
    }
    *ty = IrType::Named(COPY.into());
    true
}

// Only a callable through which a numeric sum flows needs a widened ABI.
// The storage stays inline and the old indirect-call machinery is unchanged.
#[derive(Default)]
pub(super) struct CallbackRules {
    shapes: Vec<IrType>,
    referenced: HashSet<FunctionId>,
    widened: HashSet<FunctionId>,
}
impl CallbackRules {
    fn key(mut ty: IrType) -> IrType {
        if let IrType::Closure { params, ret, .. } = &mut ty {
            for slot in params.iter_mut().chain(std::iter::once(ret.as_mut())) {
                promote(slot);
            }
        }
        ty
    }
    fn include(&mut self, ty: IrType) -> bool {
        let key = Self::key(ty);
        if self.shapes.contains(&key) {
            return false;
        }
        self.shapes.push(key);
        true
    }
    fn matches(&self, ty: &IrType) -> bool {
        !self.shapes.is_empty() && self.shapes.contains(&Self::key(ty.clone()))
    }
    fn rewrite(&self, ty: &mut IrType) -> bool {
        if let IrType::Closure { params, ret, .. } = ty {
            let mut changed = false;
            for slot in params.iter_mut().chain(std::iter::once(ret.as_mut())) {
                changed |= self.rewrite(slot);
            }
            if self.matches(ty) {
                let new = Self::key(ty.clone());
                if new != *ty {
                    *ty = new;
                    return true;
                }
            }
            return changed;
        }
        false
    }
}

// A binding annotated or inferred float can receive a numeric union expression
// on only one branch. Re-lower the binding from its declaration, not just the
// one Store; an unexecuted branch must not reinterpret a double as a KuValue.
// Sites are partitioned by concrete parent function (including specializations).
#[derive(Default)]
pub(super) struct NumericLocals {
    pub(super) callbacks: Option<Rc<RefCell<CallbackRules>>>,
    required: Option<Rc<RefCell<HashSet<BoxedBindingSite>>>>,
    declared: HashMap<String, BoxedBindingSite>,
}

pub(super) type Sites = Rc<RefCell<HashSet<BoxedBindingSite>>>;

impl NumericLocals {
    pub(super) fn reference(&self, id: FunctionId) {
        if let Some(r) = &self.callbacks {
            r.borrow_mut().referenced.insert(id);
        }
    }
    pub(super) fn binding(&self, mut ty: IrType) -> IrType {
        if let Some(r) = &self.callbacks {
            r.borrow().rewrite(&mut ty);
        }
        ty
    }
    pub(super) fn closure(&self, params: &mut [IrParam], ret: &mut IrType) {
        let Some(r) = &self.callbacks else {
            return;
        };
        let r = r.borrow();
        if r.shapes.is_empty() {
            return;
        }
        if r.matches(&callable(params, ret)) {
            for param in params {
                promote(&mut param.ty);
            }
            promote(ret);
        }
    }
    pub(super) fn begin(&mut self, sites: Sites) {
        self.required = Some(sites);
    }

    pub(super) fn for_child(&self, captures: &[(String, IrType)]) -> Self {
        let mut child = Self {
            callbacks: self.callbacks.clone(),
            required: self.required.clone(),
            ..Default::default()
        };
        for (name, _) in captures {
            if let Some(site) = self.declared.get(name) {
                child.declared.insert(name.clone(), site.clone());
            }
        }
        child
    }
    pub(super) fn initializer(&mut self, name: &str, span: Span, value: IrExpr) -> IrExpr {
        if copy_sum(&value.ty) {
            return value;
        }
        let Some(plan) = &self.required else {
            return value;
        };
        let site = BoxedBindingSite::new(name, span);
        if plan.borrow().contains(&site) {
            return nullable::coerce(value, Some(&IrType::Named(COPY.into())));
        }
        value
    }
    pub(super) fn remember(&mut self, name: &str, span: Span, ir_name: &str) {
        if self.required.is_some() {
            self.declared
                .insert(ir_name.to_owned(), BoxedBindingSite::new(name, span));
        }
    }
    pub(super) fn assignment(&self, ir_name: &str) {
        if let (Some(plan), Some(site)) = (&self.required, self.declared.get(ir_name)) {
            plan.borrow_mut().insert(site.clone());
        }
    }
}
