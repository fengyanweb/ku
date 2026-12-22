use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::{
    ast::*,
    error::{unique_spelling_candidate, DiagnosticId, KuError, KuResult},
    span::Span,
    stdlib::metadata::{self, ArgRule, Signature, TypePattern},
};

mod generic;
mod input_checks;
use input_checks::input_field_type;
#[cfg(test)]
mod key_assignment_tests;
#[cfg(test)]
mod loop_analysis_tests;
mod native_rest;
mod nullable;
mod statement_depth;
pub(crate) use generic::{native_local_generic_span, native_specialization_plan, GenericCallSite};

const MAX_CHECK_DEPTH: usize = 32;
// Shared by nested speculative loop passes, never replenished per loop.
const MAX_LOOP_ANALYSIS_WORK: usize = 100_000;
/// Prefix owned by the compiler's generated C identifiers; see `reject_reserved_name`.
const RESERVED_NAME_PREFIX: &str = "__ku_";
/// Sub-namespaces the import expander synthesizes inside the reserved prefix. These
/// are the only generated names that exist before checking — everything else under
/// `__ku_` is created during lowering or codegen, well after this check runs.
const EXPANDER_PREFIXES: [&str; 2] = ["__ku_import", "__ku_ns"];

#[derive(Debug, Clone, PartialEq)]
enum Type {
    Int,
    Float,
    Bool,
    String,
    Null,
    Array(Box<Type>),
    Result(Box<Type>),
    Task(Box<Type>),
    Union(Vec<Type>),
    Object(HashMap<String, Type>),
    StringMap,
    DynamicObject,
    Struct(String),
    Enum(String),
    /// An opaque owned handle from a C-library binding (e.g. a `pg` connection or
    /// result). The string is the backend's synthetic type id (`__ku_pg_client`). It is
    /// owned (move-tracked, dropped so the backend can close the C resource) and can
    /// expose only checker-recognized receiver methods; it has no user-visible fields.
    Native(String),
    Generic(String),
    Void,
    FunctionValue {
        params: Vec<FunctionValueParam>,
        return_type: Option<Box<Type>>,
        body: Vec<Stmt>,
        /// Checker-local lexical identity for an available function body. Type
        /// annotations carry `None`; concrete top-level/local functions and
        /// closure literals carry a fresh id that survives `Type::clone`.
        body_id: Option<FunctionBodyId>,
        is_async: bool,
    },
    /// A tagged dynamic value read out of a dynamic object (`obj[key]?`,
    /// `get_or`). A first-class type, NOT `Unknown`: only println /
    /// json.stringify/encode / object-array nesting / `==` `!=` / explicit
    /// `.as_int()` / `.as_str()` accept it; arithmetic is rejected.
    KuValue,
    Unknown,
}

/// How a projection path has been moved out. Both states forbid reading the
/// path; they differ only for diagnostics and control-flow merging.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoveMark {
    /// Moved on every path reaching here.
    Moved,
    /// Moved on some control-flow paths but not all; still unreadable until it is
    /// re-initialized.
    MaybeMoved,
}

#[derive(Debug, Clone, Copy)]
struct MoveState {
    mark: MoveMark,
    origin: Option<Span>,
}

// Source locations are diagnostic metadata, never part of ownership joins,
// closure-effect equality or a speculative analysis fixed point.
impl PartialEq for MoveState {
    fn eq(&self, other: &Self) -> bool {
        self.mark == other.mark
    }
}
impl Eq for MoveState {}

/// True when `prefix` is a (non-strict) projection prefix of `full`: `[]` is a
/// prefix of everything, `["user"]` is a prefix of `["user", "name"]`.
fn path_is_prefix(prefix: &[String], full: &[String]) -> bool {
    prefix.len() <= full.len() && prefix.iter().zip(full).all(|(a, b)| a == b)
}

/// A movable place: a local variable plus a static struct-field projection path
/// (`user` → `{root: "user", path: []}`, `config.user.name` → `{root: "config",
/// path: ["user", "name"]}`).
#[derive(Debug, Clone)]
struct PlacePath {
    root: String,
    path: Vec<String>,
}

/// What kind of place an expression denotes for move analysis.
enum PlaceClass {
    Movable(PlacePath),
    Index,
    Fresh,
}

/// Render a place as `user.name` / `config.user.name` for diagnostics.
fn place_display(root: &str, path: &[String]) -> String {
    let mut out = root.to_string();
    for segment in path {
        out.push('.');
        out.push_str(segment);
    }
    out
}

fn read_of_moved_error(root: &str, path: &[String], mark: MoveMark, span: Span) -> KuError {
    let place = place_display(root, path);
    let how = match mark {
        MoveMark::Moved => "was moved out",
        MoveMark::MaybeMoved => "may have been moved out on some paths",
    };
    if path.is_empty() {
        KuError::runtime(
            format!("use of moved value '{place}'; it {how} — call '.clone()' when an owned copy is required"),
            span,
        )
    } else {
        KuError::runtime(
            format!("use of moved field '{place}'; it {how} — read it before the move, or '.clone()' it when an owned copy is required"),
            span,
        )
    }
}

fn move_of_moved_error(root: &str, path: &[String], span: Span) -> KuError {
    let place = place_display(root, path);
    if path.is_empty() {
        KuError::runtime(
            format!("use of moved value '{place}'; call '{place}.clone()' before moving when an explicit copy is required"),
            span,
        )
    } else {
        KuError::runtime(
            format!("use of moved field '{place}'; it was already moved out — call '.clone()' when an owned copy is required"),
            span,
        )
    }
}

type BindingId = u64;

mod http_shared;
use http_shared::HttpSharedCallable;

/// The binding cells reachable from closures contained in a value. `complete`
/// distinguishes a proven empty dependency set (for example a top-level
/// function) from a value whose provenance the checker could not recover.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ClosureProvenance {
    dependencies: HashSet<BindingId>,
    complete: bool,
    /// An indirect write may have changed the body. This follows values through
    /// clone/move/return; a fresh alias cannot validate a stale callable Type.
    http_callable_body_uncertain: bool,
    /// Flow-local evidence travels with aliases and escaping environments.
    /// These are not ownership edges: copying a value does not capture its cell.
    http_shared: BTreeMap<BindingId, HttpSharedCallable>,
}

impl ClosureProvenance {
    fn empty() -> Self {
        Self {
            dependencies: HashSet::new(),
            complete: true,
            http_callable_body_uncertain: false,
            http_shared: BTreeMap::new(),
        }
    }

    fn unknown() -> Self {
        Self {
            dependencies: HashSet::new(),
            complete: false,
            http_callable_body_uncertain: false,
            http_shared: BTreeMap::new(),
        }
    }

    fn merge(&mut self, other: &Self) {
        self.dependencies.extend(other.dependencies.iter().copied());
        self.complete &= other.complete;
        self.http_callable_body_uncertain |= other.http_callable_body_uncertain;
        for (binding, origin) in &other.http_shared {
            self.http_shared
                .entry(*binding)
                .or_insert_with(|| origin.clone());
        }
    }
}

#[derive(Debug)]
struct ClosureReturnFlow {
    returned: Option<ClosureProvenance>,
    fallthrough: Option<HashMap<String, ClosureProvenance>>,
    complete: bool,
}

#[derive(Debug, Clone)]
struct ClosureWriteEffect {
    target: BindingId,
    provenance: ClosureProvenance,
    /// A recovered assignment site; opaque may-writes use the calling site.
    assignment_span: Option<Span>,
}

#[derive(Clone)]
struct ClosureEffectSummary {
    effects: Vec<ClosureWriteEffect>,
    complete: bool,
}

#[derive(Clone)]
struct ClosureEffectEnvironment {
    symbolic: HashMap<String, ClosureProvenance>,
    /// Concrete call-site types for higher-order parameters and aliases. The
    /// annotation alone has no body, while the actual FunctionValue may carry a
    /// checker body id and a captured environment that must be followed for
    /// write-effect analysis.
    types: HashMap<String, Type>,
    locals: HashSet<String>,
}

struct ClosureEffectFlow {
    environment: ClosureEffectEnvironment,
    effects: Vec<ClosureWriteEffect>,
    complete: bool,
    falls_through: bool,
}

#[derive(Clone, Copy)]
struct ClosureBodyView<'a> {
    params: &'a [FunctionValueParam],
    body: &'a [Stmt],
    body_id: FunctionBodyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ClosureProvenanceKey {
    dependencies: Vec<BindingId>,
    complete: bool,
    http_callable_body_uncertain: bool,
    http_shared: Vec<BindingId>,
}

impl From<&ClosureProvenance> for ClosureProvenanceKey {
    fn from(provenance: &ClosureProvenance) -> Self {
        let mut dependencies = provenance.dependencies.iter().copied().collect::<Vec<_>>();
        dependencies.sort_unstable();
        Self {
            dependencies,
            complete: provenance.complete,
            http_callable_body_uncertain: provenance.http_callable_body_uncertain,
            http_shared: provenance.http_shared.keys().copied().collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ClosureReturnSummaryKey {
    body_id: FunctionBodyId,
    captured_environment: ClosureProvenanceKey,
    arguments: Vec<ClosureProvenanceKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ClosureEffectSummaryKey {
    body_id: FunctionBodyId,
    captured_environment: ClosureProvenanceKey,
    arguments: Vec<ClosureProvenanceKey>,
    /// Provenance can be identical for two function values with different
    /// bodies (for example Discard and a setter). Keep their summaries apart.
    argument_bodies: Vec<Option<FunctionBodyId>>,
}

// Keep this below the default Windows test-thread stack's practical recursive
// depth. Cache hits make ordinary DAGs near-linear; the budget converts a deep
// unique chain to conservative provenance before Rust call-stack exhaustion.
const MAX_CLOSURE_SUMMARY_STATES: usize = 96;

struct ClosureSummaryContext {
    active_bodies: HashSet<FunctionBodyId>,
    return_cache: HashMap<ClosureReturnSummaryKey, ClosureProvenance>,
    active_effect_bodies: HashSet<FunctionBodyId>,
    effect_cache: HashMap<ClosureEffectSummaryKey, ClosureEffectSummary>,
    remaining_states: usize,
}

impl ClosureSummaryContext {
    fn new() -> Self {
        Self {
            active_bodies: HashSet::new(),
            return_cache: HashMap::new(),
            active_effect_bodies: HashSet::new(),
            effect_cache: HashMap::new(),
            remaining_states: MAX_CLOSURE_SUMMARY_STATES,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct VarType {
    binding_id: BindingId,
    ty: Type,
    /// Read-only flow evidence for an existing T|null binding. Storage and
    /// assignment checking always retain `ty`; this is never a representation.
    narrowed_type: Option<Type>,
    mutable: bool,
    // Parameters and patterns also use mutable=false. Only a source constant
    // forbids projection stores by the uppercase declaration rule.
    source_constant: bool,
    borrowed: bool,
    /// Move state at struct-field-path granularity. A key is a projection path
    /// from this variable (`[]` = the whole variable, `["name"]` = the `name`
    /// field, `["user", "name"]` = a nested field). A present key means that path
    /// — and everything under it — has been moved out; an absent path is live.
    /// Array/object index projections are never tracked here (they cannot be
    /// partially moved; the checker requires an explicit `.clone()`).
    moves: BTreeMap<Vec<String>, MoveState>,
    /// True only for a `catch` error binding. Its checker type is `Type::Object`
    /// (so `fail {...}` can pass an object literal), but the runtime backs it with
    /// a `KuError` struct whose fields the C backend can move-and-clear — unlike a
    /// user object literal of the same shape. This flag distinguishes the two
    /// reliably, so error fields stay movable while user-object fields require an
    /// explicit `.clone()`.
    /// This binding is lowered to a native struct (a caught error, or an HTTP
    /// handler's request), so its fields are individually movable rather than
    /// being hashmap entries the backend cannot move-and-clear.
    struct_backed: bool,
    /// A closure captured this binding, so its value now lives in a shared cell
    /// that the closure reads on every call. Moving it would empty that cell.
    captured: bool,
    /// Dependencies owned by closures currently stored in this binding. These
    /// form a checker-only graph used to reject local-RC cycles before lowering.
    closure_provenance: ClosureProvenance,
}

impl VarType {
    fn live(
        binding_id: BindingId,
        ty: Type,
        mutable: bool,
        closure_provenance: ClosureProvenance,
    ) -> Self {
        Self {
            binding_id,
            ty,
            narrowed_type: None,
            mutable,
            source_constant: false,
            borrowed: false,
            moves: BTreeMap::new(),
            struct_backed: false,
            captured: false,
            closure_provenance,
        }
    }

    /// The move mark on the whole variable (`[]`), if any. Used for the bare
    /// "use of moved value" diagnostic and for task/closure whole-value checks.
    fn whole_move(&self) -> Option<MoveMark> {
        self.moves.get(&Vec::new()).map(|state| state.mark)
    }

    /// The move mark blocking a read of the place at `path`, if any. A move at `q`
    /// blocks reading `p` when the two lie on one root-to-leaf line: `q` is an
    /// ancestor of `p` (a parent was moved) or `p` is an ancestor of `q` (a part
    /// of `p` was moved, so `p` can no longer be used as a whole).
    fn read_block(&self, path: &[String]) -> Option<MoveMark> {
        self.moves.iter().find_map(|(q, state)| {
            (path_is_prefix(q, path) || path_is_prefix(path, q)).then_some(state.mark)
        })
    }

    fn with_move_origin(&self, error: KuError, path: &[String]) -> KuError {
        let blocking = self
            .moves
            .iter()
            .filter(|(q, _)| path_is_prefix(q, path) || path_is_prefix(path, q));
        let mut origin = None;
        let mut conditional = false;
        for (_, state) in blocking {
            let Some(span) = state.origin else {
                return error;
            };
            if origin.is_some_and(|previous| previous != span) {
                return error;
            }
            origin = Some(span);
            conditional |= state.mark == MoveMark::MaybeMoved;
        }
        if let Some(span) = origin {
            error.with_related_span(
                span,
                if conditional {
                    "ownership may have transferred here"
                } else {
                    "ownership transferred here"
                },
            )
        } else {
            error
        }
    }

    /// Mark `path` moved. Any finer moves strictly under `path` are subsumed.
    fn mark_moved(&mut self, path: Vec<String>, mark: MoveMark, origin: Span) {
        self.moves
            .retain(|q, _| !(q.len() > path.len() && path_is_prefix(&path, q)));
        self.moves.insert(
            path,
            MoveState {
                mark,
                origin: Some(origin),
            },
        );
    }

    /// Re-initialize `path` and everything under it (an assignment to that place).
    fn reinit(&mut self, path: &[String]) {
        self.moves.retain(|q, _| !path_is_prefix(path, q));
    }

    fn any_moved(&self) -> bool {
        !self.moves.is_empty()
    }
}

type MoveScopes = Vec<HashMap<String, VarType>>;

/// Abrupt exits captured while checking one lexical `try`. Recording them at
/// the actual `return` / `fail` / `?` site is important: an `if` deliberately
/// removes diverging branches from its fallthrough join, and an assignment can
/// re-initialize its target after a throwable RHS has already consumed it.
#[derive(Debug)]
struct TryExitCollector {
    /// Only bindings visible before the try body are visible to catch/finally.
    outer_scope_len: usize,
    returns: Vec<MoveScopes>,
    throws: Vec<MoveScopes>,
}

impl TryExitCollector {
    fn new(outer_scope_len: usize) -> Self {
        Self {
            outer_scope_len,
            returns: Vec::new(),
            throws: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum TryExitKind {
    Return,
    Throw,
}

#[derive(Debug, Clone, Copy)]
enum TryPathKind {
    Normal,
    Return,
    Throw,
}

#[derive(Debug, Clone, PartialEq)]
struct FunctionValueParam {
    name: String,
    mode: ParamMode,
    ty: Option<Type>,
}

type FunctionBodyId = u64;

#[derive(Clone, Copy)]
struct FunctionValueBodyRef<'a> {
    params: &'a [FunctionValueParam],
    return_type: Option<&'a Type>,
    body: &'a [Stmt],
    body_id: Option<FunctionBodyId>,
}

#[derive(Debug, Default)]
struct AnonymousReturnEvidence {
    payload: Option<Type>,
    has_null: bool,
    unsupported: bool,
    reachable_catches: HashSet<usize>,
}

impl AnonymousReturnEvidence {
    fn observe(&mut self, ty: &Type) {
        let payload = match ty {
            Type::Null | Type::Void => {
                self.has_null = true;
                return;
            }
            Type::Union(parts) => match parts.as_slice() {
                [Type::Null, payload] | [payload, Type::Null] => payload,
                _ => {
                    self.unsupported = true;
                    return;
                }
            },
            ty => ty,
        };
        if !matches!(payload, Type::Int | Type::Float | Type::Bool | Type::String)
            || self
                .payload
                .as_ref()
                .is_some_and(|previous| previous != payload)
        {
            self.unsupported = true;
        } else if self.payload.is_none() {
            self.payload = Some(payload.clone());
        }
    }

    fn nullable_type(self, falls_through: bool) -> Option<Type> {
        if self.unsupported || !(self.has_null || falls_through) {
            return None;
        }
        self.payload
            .map(|payload| Type::Union(vec![payload, Type::Null]))
    }

    fn stmt_falls_through(&self, stmt: &Stmt) -> bool {
        let block_falls_through =
            |body: &[Stmt]| body.iter().all(|stmt| self.stmt_falls_through(stmt));
        match stmt {
            Stmt::If {
                then_branch,
                else_branch,
                ..
            } => block_falls_through(then_branch) || block_falls_through(else_branch),
            Stmt::Try {
                body,
                catch_body,
                finally_body,
                ..
            } => {
                block_falls_through(finally_body)
                    && (block_falls_through(body)
                        || (self
                            .reachable_catches
                            .contains(&(stmt as *const Stmt as usize))
                            && block_falls_through(catch_body)))
            }
            // The native IR considers both exits of a loop condition before
            // optimization.
            Stmt::While { .. } => true,
            _ => !stmt_stops_fallthrough(stmt),
        }
    }
}

fn has_scalar_nullable_payload(ty: &Type) -> bool {
    matches!(ty, Type::Union(parts) if matches!(parts.as_slice(),
        [Type::Null, Type::Int | Type::Float | Type::Bool | Type::String]
        | [Type::Int | Type::Float | Type::Bool | Type::String, Type::Null]))
}

#[derive(Debug, Clone)]
struct FunctionType {
    type_params: Vec<String>,
    params: Vec<Type>,
    value_params: Vec<FunctionValueParam>,
    parameter_spans: Vec<Span>,
    return_type: Option<Type>,
    returns: Type,
    body: Vec<Stmt>,
    body_id: FunctionBodyId,
    is_async: bool,
}

#[derive(Debug, Clone)]
struct StructType {
    fields: HashMap<String, Type>,
}

#[derive(Debug, Clone)]
struct EnumType {
    variants: HashMap<String, Vec<Type>>,
}

/// Facts about field projections in the AST being checked. Identity keys
/// are never dereferenced; copied trees fall back to checked dynamic values.
#[derive(Default)]
pub(crate) struct NativeFieldFacts {
    pub(crate) destructured: HashMap<usize, TypeName>,
    pub(crate) optional: HashMap<usize, TypeName>,
    ordinary_objects: HashMap<usize, (usize, TypeName)>,
    // Names resolved on a structural object, including invalidated sites.
    // This records a projection's checked context, NOT its live runtime tag.
    pub(crate) object_fields: HashMap<usize, TypeName>,
    pub(crate) compound_fields: HashMap<usize, TypeName>,
    // Inferred locals receiving a projected value must retain its live tag
    // for display. A checked payload is required if consumed as a typed value.
    projected_locals: HashMap<BindingId, usize>,
    pub(crate) typed_projections: HashSet<usize>,
    displayed_local: Option<usize>,
    literal_object_bindings: HashMap<BindingId, usize>,
    literal_trees: HashSet<usize>,
    invalidated_object_literals: HashSet<usize>,
}

impl NativeFieldFacts {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has_projections(&self) -> bool {
        !self.object_fields.is_empty()
            || !self.compound_fields.is_empty()
            || !self.ordinary_objects.is_empty()
            || !self.optional.is_empty()
            || !self.destructured.is_empty()
    }

    pub(crate) fn ordinary_object_type(&self, expr: &Expr) -> Option<&TypeName> {
        let (literal, ty) = self
            .ordinary_objects
            .get(&(std::ptr::from_ref(expr) as usize))?;
        (!self.invalidated_object_literals.contains(literal)).then_some(ty)
    }

    fn record_display(&mut self, expr: &Expr) {
        if matches!(expr.kind, ExprKind::Variable(_)) {
            self.displayed_local = Some(std::ptr::from_ref(expr) as usize);
        }
    }

    fn invalidate_object_binding(&mut self, binding: BindingId) {
        if let Some(literal) = self.literal_object_bindings.remove(&binding) {
            // A checker replay (for example on a loop back edge) may assign the
            // same declaration a new binding ID. Retain the invalidation by site.
            self.invalidated_object_literals.insert(literal);
        }
    }
}

fn is_native_object_scalar(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Int | Type::Float | Type::Bool | Type::String | Type::Null
    )
}

fn native_field_type(ty: &Type) -> Option<TypeName> {
    Some(match ty {
        Type::Int => TypeName::Int,
        Type::Float => TypeName::Float,
        Type::Bool => TypeName::Bool,
        Type::String => TypeName::String,
        Type::Null => TypeName::Null,
        Type::Array(inner)
            if matches!(
                inner.as_ref(),
                Type::Int | Type::Float | Type::Bool | Type::String
            ) =>
        {
            TypeName::Array(Box::new(native_field_type(inner)?))
        }
        Type::Object(_) | Type::StringMap | Type::DynamicObject => {
            TypeName::Custom("__ku_object".into())
        }
        Type::Union(parts)
            if (parts.len() == 2 && parts.contains(&Type::Null))
                || parts.iter().all(is_native_object_scalar) =>
        {
            TypeName::Union(parts.iter().map(native_field_type).collect::<Option<_>>()?)
        }
        _ => return None,
    })
}

pub struct Checker {
    native_field_facts: Option<NativeFieldFacts>,
    functions: HashMap<String, FunctionType>,
    structs: HashMap<String, StructType>,
    enums: HashMap<String, EnumType>,
    scopes: Vec<HashMap<String, VarType>>,
    current_return: Type,
    check_depth: usize,
    /// Only the just-completed expression's value evidence, not a scope/span
    /// cache. Call results retain the arguments as they were evaluated. The
    /// address is compared for identity only, never dereferenced or persisted.
    completed_expression_provenance: Option<(usize, Span, ClosureProvenance)>,
    recoverable_depth: usize,
    loop_depth: usize,
    /// One collector per enclosing loop; each holds the move state captured at
    /// every `break` that exits that loop, so the after-loop state can join them
    /// (a value moved on a break path is moved after the loop).
    loop_break_states: Vec<Vec<Vec<HashMap<String, VarType>>>>,
    /// Move state captured at each `continue`. A `continue` jumps to the top of the
    /// iteration, so unlike a `break` its moves belong to the loop-top join, not to
    /// the state after the loop.
    loop_continue_states: Vec<Vec<Vec<HashMap<String, VarType>>>>,
    template_mode: bool,
    async_depth: usize,
    readonly_capture: Option<ReadonlyCapture>,
    std_modules: HashSet<String>,
    function_value_inference_stack: Vec<FunctionBodyId>,
    /// Inference for one unannotated anonymous function. Sibling and nested
    /// function bodies must not contribute returns to it.
    anonymous_return_evidence: Option<AnonymousReturnEvidence>,
    /// Bodies currently re-audited below an outer read-only execution boundary.
    /// This guard is independent from return inference because annotated direct
    /// and mutually recursive FunctionValues must terminate too.
    readonly_function_body_stack: Vec<FunctionBodyId>,
    next_function_body_id: FunctionBodyId,
    next_binding_id: BindingId,
    /// Lexical binding identities visible when a concrete local function or
    /// closure body was created. Effect summaries use this table to distinguish
    /// an outer-cell write from an implicit/local binding, even after aliases or
    /// same-name shadowing appear at the call site.
    function_body_outer_bindings: HashMap<FunctionBodyId, HashMap<String, BindingId>>,
    /// Stage 6c-str: scope-index boundaries of the closure bodies currently being
    /// checked (one per nesting level). Moving an owned value found in a scope
    /// below the active boundary out of the closure is rejected (E0904).
    closure_capture_boundaries: Vec<usize>,
    /// One frame per active lexical `try`. Only the innermost frame records an
    /// exit; after its finally is checked, still-pending exits are forwarded to
    /// the parent so nested try/finally chains preserve execution order.
    try_exit_collectors: Vec<TryExitCollector>,
    generic_state: generic::GenericState,
    loop_analysis_remaining: usize,
    loop_analysis_depth: usize,
    loop_analysis_exhausted: Option<Span>,
}

impl Checker {
    pub fn new() -> Self {
        Self {
            native_field_facts: None,
            functions: HashMap::new(),
            structs: HashMap::new(),
            enums: HashMap::new(),
            scopes: vec![HashMap::new()],
            current_return: Type::Void,
            check_depth: 0,
            completed_expression_provenance: None,
            recoverable_depth: 0,
            loop_depth: 0,
            loop_break_states: Vec::new(),
            loop_continue_states: Vec::new(),
            template_mode: false,
            async_depth: 0,
            readonly_capture: None,
            std_modules: HashSet::new(),
            function_value_inference_stack: Vec::new(),
            anonymous_return_evidence: None,
            readonly_function_body_stack: Vec::new(),
            next_function_body_id: 1,
            next_binding_id: 1,
            function_body_outer_bindings: HashMap::new(),
            closure_capture_boundaries: Vec::new(),
            try_exit_collectors: Vec::new(),
            generic_state: generic::GenericState::default(),
            loop_analysis_remaining: MAX_LOOP_ANALYSIS_WORK,
            loop_analysis_depth: 0,
            loop_analysis_exhausted: None,
        }
    }

    fn fresh_function_body_id(&mut self) -> FunctionBodyId {
        let body_id = self.next_function_body_id;
        self.next_function_body_id = self
            .next_function_body_id
            .checked_add(1)
            .expect("checker function body id space exhausted");
        body_id
    }

    fn fresh_binding_id(&mut self) -> BindingId {
        let binding_id = self.next_binding_id;
        self.next_binding_id = self
            .next_binding_id
            .checked_add(1)
            .expect("checker binding id space exhausted");
        binding_id
    }

    fn visible_binding_ids(&self) -> HashMap<String, BindingId> {
        let mut bindings = HashMap::new();
        for scope in &self.scopes {
            for (name, binding) in scope {
                bindings.insert(name.clone(), binding.binding_id);
            }
        }
        bindings
    }

    fn record_function_body_outer_bindings(
        &mut self,
        body_id: FunctionBodyId,
        captured_names: &HashSet<String>,
    ) {
        let bindings = self
            .visible_binding_ids()
            .into_iter()
            .filter(|(name, _)| captured_names.contains(name))
            .collect();
        self.function_body_outer_bindings.insert(body_id, bindings);
    }

    pub fn check(mut self, program: &Program) -> KuResult<()> {
        self.check_program(program)?;
        self.check_generic_instances()
    }

    pub(crate) fn check_with_native_fields(
        mut self,
        program: &Program,
    ) -> KuResult<NativeFieldFacts> {
        self.native_field_facts = Some(NativeFieldFacts::default());
        self.check_program(program)?;
        self.check_generic_instances()?;
        Ok(self.native_field_facts.take().unwrap_or_default())
    }

    fn record_native_optional_type(&mut self, expr: &Expr, ty: &Type) {
        if let Some(facts) = &mut self.native_field_facts {
            let id = std::ptr::from_ref(expr) as usize;
            if let Some(ty) = native_field_type(ty) {
                facts.optional.insert(id, ty);
            } else {
                facts.optional.remove(&id);
            }
        }
    }

    // Capture the source before a move consumes it. Only a *new* binding
    // of the checked object receives a site of its own. Stores, escapes and
    // later assignments still invalidate that site independently.
    fn record_native_object_literal_binding(
        &mut self,
        name: &str,
        value: &Expr,
        proof: Option<native_rest::LiteralSource>,
    ) {
        if let (Some(facts), Some(binding)) = (
            &mut self.native_field_facts,
            self.scopes.last().and_then(|scope| scope.get(name)),
        ) {
            let id = std::ptr::from_ref(value) as usize;
            if facts.object_fields.contains_key(&id) {
                facts.projected_locals.insert(binding.binding_id, id);
            }
        }
        let Some(proof) = proof else { return };
        if self
            .scopes
            .last()
            .and_then(|scope| scope.get(name))
            .is_some_and(|binding| matches!(binding.ty, Type::Object(_)))
        {
            self.record_native_literal_site(name, value, proof);
        }
    }

    fn invalidate_native_object_binding(&mut self, name: &str) {
        if let Some(facts) = self
            .native_field_facts
            .as_mut()
            .filter(|facts| !facts.literal_object_bindings.is_empty())
        {
            if let Some(binding) = self.scopes.iter().rev().find_map(|scope| scope.get(name)) {
                facts.invalidate_object_binding(binding.binding_id);
            }
        }
    }

    fn record_native_object_field_type(&mut self, expr: &Expr, target: &Expr, ty: &Type) {
        let Some(facts) = &mut self.native_field_facts else {
            return;
        };
        let id = std::ptr::from_ref(expr) as usize;
        // A field initialized by a checked index already carries a KuValue.
        // Keep that context for the owned runtime lookup, without claiming
        // a fixed payload tag or making the containing literal immutable.
        if matches!(ty, Type::KuValue) {
            facts
                .object_fields
                .insert(id, TypeName::Custom("__ku_value".into()));
        } else if let Some(expected) = native_field_type(ty) {
            facts.object_fields.insert(id, expected);
        } else {
            facts.object_fields.remove(&id);
        }
        let site = match &target.kind {
            ExprKind::Variable(name) => self
                .scopes
                .iter()
                .rev()
                .find_map(|scope| scope.get(name))
                .and_then(|binding| facts.literal_object_bindings.get(&binding.binding_id))
                .copied(),
            // A checked projection inherits its root's invalidation site.
            ExprKind::Field { .. } => facts
                .ordinary_objects
                .get(&(std::ptr::from_ref(target) as usize))
                .map(|(site, _)| *site),
            _ => None,
        };
        if let Some(site) = site {
            if is_native_object_scalar(ty) || facts.literal_trees.contains(&site) {
                if let Some(ty) = native_field_type(ty) {
                    facts.ordinary_objects.insert(id, (site, ty));
                    return;
                }
            }
        }
        facts.ordinary_objects.remove(&id);
    }

    fn check_program(&mut self, program: &Program) -> KuResult<()> {
        statement_depth::check(program)?;
        let mut top_level_names = HashMap::new();
        for item in &program.items {
            match item {
                Item::Function(function) => {
                    reject_reserved_name(&function.name, function.span)?;
                    for param in &function.params {
                        reject_reserved_name(&param.name, param.span)?;
                    }
                    let is_async = function.is_async;
                    if let Some(previous_async) =
                        top_level_names.insert(function.name.clone(), is_async)
                    {
                        if function.name == "main" && previous_async != is_async {
                            return Err(KuError::runtime(
                                "async fn main() cannot coexist with fn main()",
                                function.span,
                            ));
                        }
                        return Err(KuError::runtime(
                            format!("top-level name '{}' is already defined", function.name),
                            function.span,
                        ));
                    }
                }
                Item::Import(_) => {}
                Item::Struct(decl) => {
                    reject_reserved_name(&decl.name, decl.span)?;
                    for field in &decl.fields {
                        reject_reserved_name(&field.name, decl.span)?;
                    }
                    if top_level_names.insert(decl.name.clone(), false).is_some() {
                        return Err(KuError::runtime(
                            format!("top-level name '{}' is already defined", decl.name),
                            decl.span,
                        ));
                    }
                }
                Item::Enum(decl) => {
                    reject_reserved_name(&decl.name, decl.span)?;
                    for variant in &decl.variants {
                        reject_reserved_name(&variant.name, decl.span)?;
                        for field in &variant.fields {
                            reject_reserved_name(&field.name, decl.span)?;
                        }
                    }
                    if top_level_names.insert(decl.name.clone(), false).is_some() {
                        return Err(KuError::runtime(
                            format!("top-level name '{}' is already defined", decl.name),
                            decl.span,
                        ));
                    }
                }
                Item::Module(decl) => {
                    if let Some(name) = decl.name.strip_prefix("std:") {
                        self.std_modules.insert(name.to_string());
                        continue;
                    }
                    if top_level_names.insert(decl.name.clone(), false).is_some() {
                        return Err(KuError::runtime(
                            format!("top-level name '{}' is already defined", decl.name),
                            decl.span,
                        ));
                    }
                }
            }
        }

        for item in aggregate_declaration_order(&program.items)? {
            match item {
                Item::Struct(decl) => self.collect_struct(decl)?,
                Item::Enum(decl) => self.collect_enum(decl)?,
                Item::Function(_) | Item::Module(_) | Item::Import(_) => {}
            }
        }

        for item in &program.items {
            if let Item::Function(function) = item {
                let body_id = self.fresh_function_body_id();
                self.functions.insert(
                    function.name.clone(),
                    FunctionType {
                        type_params: function.type_params.clone(),
                        parameter_spans: function
                            .params
                            .iter()
                            .map(|parameter| parameter.span)
                            .collect(),
                        params: function
                            .params
                            .iter()
                            .map(|p| {
                                self.resolve_optional_type_name_with_generics(
                                    &p.ty,
                                    p.span,
                                    &function.type_params,
                                )
                            })
                            .collect::<KuResult<Vec<_>>>()?,
                        value_params: function
                            .params
                            .iter()
                            .map(|p| {
                                Ok(FunctionValueParam {
                                    name: p.name.clone(),
                                    mode: p.mode,
                                    ty: p
                                        .ty
                                        .as_ref()
                                        .map(|ty| {
                                            self.resolve_type_name_with_generics(
                                                ty,
                                                p.span,
                                                &function.type_params,
                                            )
                                        })
                                        .transpose()?,
                                })
                            })
                            .collect::<KuResult<Vec<_>>>()?,
                        return_type: function
                            .return_type
                            .as_ref()
                            .map(|ty| {
                                self.resolve_type_name_with_generics(
                                    ty,
                                    function.span,
                                    &function.type_params,
                                )
                            })
                            .transpose()?,
                        returns: function
                            .return_type
                            .as_ref()
                            .map(|ty| {
                                self.resolve_type_name_with_generics(
                                    ty,
                                    function.span,
                                    &function.type_params,
                                )
                            })
                            .transpose()?
                            .unwrap_or(Type::Unknown),
                        body: function.body.clone(),
                        body_id,
                        is_async: function.is_async,
                    },
                );
            }
        }

        if !self.functions.contains_key("main") {
            return Err(KuError::message("missing main function"));
        }
        if let Some(function) = program.items.iter().find_map(|item| match item {
            Item::Function(function) if function.name == "main" => Some(function),
            _ => None,
        }) {
            if !function.params.is_empty() {
                return Err(KuError::runtime(
                    "main function cannot have parameters",
                    function.span,
                ));
            }
        }

        let has_generic_functions = self
            .functions
            .values()
            .any(|function| !function.type_params.is_empty());
        for item in &program.items {
            if let Item::Function(function) = item {
                if has_generic_functions {
                    self.generic_state.context.clone_from(&function.name);
                }
                // Template variables remain in scope throughout the body, not
                // only in its signature. Concrete rechecks install actual types.
                self.generic_state.bindings.extend(
                    function
                        .type_params
                        .iter()
                        .map(|name| (name.clone(), Type::Generic(name.clone()))),
                );
                let checked = self.check_function(function);
                // A fully specialized tree has no templates. Its internal
                // object type names stay in scope for all concrete bodies.
                if !function.type_params.is_empty() {
                    self.generic_state.bindings.clear();
                }
                self.check_loop_analysis_budget()?;
                checked?;
            }
        }
        Ok(())
    }

    fn collect_struct(&mut self, decl: &StructDecl) -> KuResult<()> {
        if self.structs.contains_key(&decl.name) {
            return Err(KuError::runtime(
                format!("struct '{}' is already defined", decl.name),
                decl.span,
            ));
        }
        let mut fields = HashMap::new();
        for field in &decl.fields {
            if fields.contains_key(&field.name) {
                return Err(KuError::runtime(
                    format!("duplicate struct field '{}'", field.name),
                    field.span,
                ));
            }
            fields.insert(
                field.name.clone(),
                self.resolve_required_type_name(&field.ty, field.span)?,
            );
        }
        self.structs
            .insert(decl.name.clone(), StructType { fields });
        Ok(())
    }

    fn collect_enum(&mut self, decl: &EnumDecl) -> KuResult<()> {
        if self.enums.contains_key(&decl.name) {
            return Err(KuError::runtime(
                format!("enum '{}' is already defined", decl.name),
                decl.span,
            ));
        }
        let mut variants = HashMap::new();
        for variant in &decl.variants {
            if variants.contains_key(&variant.name) {
                return Err(KuError::runtime(
                    format!("duplicate enum variant '{}'", variant.name),
                    variant.span,
                ));
            }
            variants.insert(
                variant.name.clone(),
                variant
                    .fields
                    .iter()
                    .map(|p| self.resolve_required_type_name(&p.ty, p.span))
                    .collect::<KuResult<Vec<_>>>()?,
            );
        }
        self.enums.insert(decl.name.clone(), EnumType { variants });
        Ok(())
    }

    fn check_function(&mut self, function: &FnDecl) -> KuResult<()> {
        reject_duplicate_params(function)?;
        reject_async_borrowed_params(function)?;
        let is_async = function.is_async;
        if is_async {
            self.require_async_result_return(function)?;
        }
        let saved_async_depth = self.async_depth;
        self.async_depth = usize::from(is_async);
        self.push_scope();
        let explicit_return = function
            .return_type
            .as_ref()
            .map(|ty| {
                self.resolve_type_name_with_generics(ty, function.span, &function.type_params)
            })
            .transpose()?;
        self.current_return = explicit_return.clone().unwrap_or(Type::Unknown);
        for param in &function.params {
            self.define(
                param.name.clone(),
                self.resolve_optional_type_name_with_generics(
                    &param.ty,
                    param.span,
                    &function.type_params,
                )?,
                false,
                param.span,
            )?;
            self.set_parameter_mode(&param.name, param.mode);
        }
        let mut inferred_return = Type::Null;
        for stmt in &function.body {
            if let Some(return_type) = self.check_stmt_and_infer_return(stmt)? {
                inferred_return =
                    merge_return_types(&inferred_return, &return_type, stmt_span(stmt))?;
            }
        }
        if let Some(expected) = &explicit_return {
            if expected != &Type::Void
                && !block_may_return(&function.body, matches!(expected, Type::Result(_)))
            {
                return Err(KuError::runtime(
                    format!(
                        "function '{}' must return {}",
                        function.name,
                        type_name(expected)
                    ),
                    function.span,
                ));
            }
        }
        let resolved_return = explicit_return.unwrap_or(inferred_return);
        if let Some(signature) = self.functions.get_mut(&function.name) {
            signature.returns = resolved_return;
        }
        if self.current_return != Type::Unknown
            && self.current_return != Type::Void
            && !block_may_return(
                &function.body,
                matches!(self.current_return, Type::Result(_)),
            )
        {
            return Err(KuError::runtime(
                format!(
                    "function '{}' must return {}",
                    function.name,
                    type_name(&self.current_return)
                ),
                function.span,
            ));
        }
        self.pop_scope();
        self.current_return = Type::Void;
        self.async_depth = saved_async_depth;
        Ok(())
    }

    fn resolve_type_name(&self, name: &TypeName, span: Span) -> KuResult<Type> {
        self.resolve_type_name_with_generics(name, span, &[])
    }

    fn resolve_type_name_with_generics(
        &self,
        name: &TypeName,
        span: Span,
        generics: &[String],
    ) -> KuResult<Type> {
        match name {
            TypeName::Int => Ok(Type::Int),
            TypeName::Float => Ok(Type::Float),
            TypeName::Bool => Ok(Type::Bool),
            TypeName::String => Ok(Type::String),
            TypeName::Null => Ok(Type::Null),
            TypeName::Array(inner) => Ok(Type::Array(Box::new(
                self.resolve_type_name_with_generics(inner, span, generics)?,
            ))),
            TypeName::Result(inner) => Ok(Type::Result(Box::new(
                self.resolve_type_name_with_generics(inner, span, generics)?,
            ))),
            TypeName::Function {
                params,
                param_modes,
                return_type,
                is_async,
            } => {
                if params.len() != param_modes.len() {
                    return Err(KuError::runtime(
                        "invalid function type parameter mode count",
                        span,
                    ));
                }
                if *is_async && param_modes.contains(&ParamMode::View) {
                    return Err(KuError::runtime(
                        "async functions cannot declare borrowed parameters",
                        span,
                    ));
                }
                Ok(Type::FunctionValue {
                    params: params
                        .iter()
                        .enumerate()
                        .map(|(index, ty)| {
                            Ok(FunctionValueParam {
                                name: format!("arg{index}"),
                                mode: param_modes[index],
                                ty: Some(self.resolve_type_name_with_generics(ty, span, generics)?),
                            })
                        })
                        .collect::<KuResult<Vec<_>>>()?,
                    return_type: Some(Box::new(self.resolve_type_name_with_generics(
                        return_type,
                        span,
                        generics,
                    )?)),
                    body: Vec::new(),
                    body_id: None,
                    is_async: *is_async,
                })
            }
            TypeName::Union(types) => {
                let mut resolved = Vec::with_capacity(types.len());
                for ty in types {
                    let ty = self.resolve_type_name_with_generics(ty, span, generics)?;
                    if !resolved.iter().any(|existing| {
                        // A generic wildcard matches its eventual type but does
                        // not subsume any other declared arm before substitution.
                        if !generics.is_empty() || existing == &Type::Null || ty == Type::Null {
                            existing == &ty
                        } else {
                            type_matches(existing, &ty)
                        }
                    }) {
                        resolved.push(ty);
                    }
                }
                Ok(Type::Union(resolved))
            }
            TypeName::Custom(name) if self.generic_state.bindings.contains_key(name) => {
                Ok(self.generic_state.bindings[name].clone())
            }
            TypeName::Custom(name) if generics.contains(name) => Ok(Type::Generic(name.clone())),
            TypeName::Custom(name) if self.structs.contains_key(name) => {
                Ok(Type::Struct(name.clone()))
            }
            TypeName::Custom(name) if self.enums.contains_key(name) => Ok(Type::Enum(name.clone())),
            TypeName::Custom(name) if name == "KuValue" => Ok(Type::KuValue),
            TypeName::Custom(name) if name == "HttpRequest" => Ok(http_request_type()),
            TypeName::Custom(name) if name == "HttpResponse" => Ok(http_response_type()),
            TypeName::Custom(name) => {
                Err(KuError::runtime(format!("undefined type '{name}'"), span))
            }
        }
    }

    fn resolve_optional_type_name_with_generics(
        &self,
        name: &Option<TypeName>,
        span: Span,
        generics: &[String],
    ) -> KuResult<Type> {
        match name {
            Some(name) => self.resolve_type_name_with_generics(name, span, generics),
            None => Ok(Type::Unknown),
        }
    }

    fn resolve_required_type_name(&self, name: &Option<TypeName>, span: Span) -> KuResult<Type> {
        match name {
            Some(name) => self.resolve_type_name(name, span),
            None => Err(KuError::runtime("expected type name", span)),
        }
    }

    /// Capture the state that exists at an abrupt exit from the innermost try.
    /// This is called only after the exit expression has been consumed, and
    /// therefore before an enclosing assignment can re-initialize its target.
    fn capture_try_exit(&mut self, kind: TryExitKind) {
        let Some(outer_scope_len) = self
            .try_exit_collectors
            .last()
            .map(|collector| collector.outer_scope_len)
        else {
            return;
        };
        let state = self.scopes[..outer_scope_len.min(self.scopes.len())].to_vec();
        let collector = self
            .try_exit_collectors
            .last_mut()
            .expect("try exit collector disappeared while capturing an exit");
        match kind {
            TryExitKind::Return => collector.returns.push(state),
            TryExitKind::Throw => collector.throws.push(state),
        }
    }

    fn take_current_try_exits(&mut self) -> (Vec<MoveScopes>, Vec<MoveScopes>) {
        let collector = self
            .try_exit_collectors
            .last_mut()
            .expect("try exit collection requires an active try");
        (
            std::mem::take(&mut collector.returns),
            std::mem::take(&mut collector.throws),
        )
    }

    /// Forward exits that remain pending after an inner finally to the parent
    /// try. Truncation removes scopes local to the nested construct.
    fn forward_try_exits(&mut self, returns: Vec<MoveScopes>, throws: Vec<MoveScopes>) {
        let Some(parent) = self.try_exit_collectors.last_mut() else {
            return;
        };
        let parent_len = parent.outer_scope_len;
        parent.returns.extend(returns.into_iter().map(|mut state| {
            state.truncate(parent_len);
            state
        }));
        parent.throws.extend(throws.into_iter().map(|mut state| {
            state.truncate(parent_len);
            state
        }));
    }

    fn check_stmt(&mut self, stmt: &Stmt) -> KuResult<()> {
        self.completed_expression_provenance = None;
        self.check_loop_analysis_budget()?;
        if self.loop_analysis_depth != 0 {
            self.charge_loop_analysis(stmt_span(stmt))?;
        }
        match stmt {
            Stmt::VarDecl {
                name,
                mutable,
                ty,
                value,
                span,
            } => {
                let declared = ty
                    .as_ref()
                    .map(|ty| self.resolve_type_name(ty, *span))
                    .transpose()?;
                let proof = self.native_pattern_source(value);
                let actual = self.consume_expr_expecting(value, declared.as_ref())?;
                let closure_provenance = if self.type_may_contain_function_value(&actual) {
                    self.expression_closure_provenance(value)
                } else {
                    ClosureProvenance::empty()
                };
                let expected = declared.unwrap_or_else(|| actual.clone());
                if !type_matches(&expected, &actual) {
                    return Err(type_error(*span, &expected, &actual));
                }
                let stored_type = if matches!(expected, Type::FunctionValue { .. })
                    && matches!(actual, Type::FunctionValue { .. })
                {
                    actual.clone()
                } else {
                    expected
                };
                self.define_local(name, stored_type, *mutable, *span)?;
                self.record_native_object_literal_binding(name, value, proof);
                self.set_closure_provenance(name, closure_provenance, *span)
            }
            Stmt::Assign { name, value, span } => {
                if self.contains(name) {
                    self.reject_http_shared_write(
                        self.get_allow_moved(name, *span)?.binding_id,
                        *span,
                    )?;
                    reject_direct_closure_cycle(name, value, *span)?;
                }
                // A closure assigned to an already-declared function-typed
                // variable takes that binding as its expected function type.
                let expected = if self.contains(name) {
                    Some(self.get_allow_moved(name, *span)?.ty)
                } else {
                    None
                };
                let proof = self.native_pattern_source(value);
                let actual = self.consume_expr_expecting(value, expected.as_ref())?;
                let closure_provenance = if self.type_may_contain_function_value(&actual) {
                    self.expression_closure_provenance(value)
                } else {
                    ClosureProvenance::empty()
                };
                if !self.contains(name) {
                    self.define_local(name, actual, true, *span)?;
                    self.record_native_object_literal_binding(name, value, proof);
                    return self.set_closure_provenance(name, closure_provenance, *span);
                }
                self.reject_readonly_capture_assignment(name, *span)?;
                let binding = self.get_allow_moved(name, *span)?;
                if !binding.mutable {
                    return Err(KuError::runtime(
                        format!("cannot assign to immutable variable '{name}'"),
                        *span,
                    ));
                }
                if !type_matches(&binding.ty, &actual) {
                    return Err(type_error(*span, &binding.ty, &actual));
                }
                self.reject_closure_reference_cycle(name, &closure_provenance, *span)?;
                self.set_closure_provenance(name, closure_provenance, *span)?;
                self.update_function_value_binding_type(name, &actual);
                self.mark_initialized(name);
                Ok(())
            }
            Stmt::AssignTarget {
                target,
                value,
                span,
            } => {
                if let Some(name) = assign_target_root_name(target) {
                    self.reject_readonly_capture_assignment(name, *span)?;
                    if self.contains(name) {
                        reject_direct_closure_cycle(name, value, *span)?;
                    }
                }
                // Assignment evaluates its RHS before resolving the destination
                // (the interpreter and IR both follow this order). Consume first
                // so a later target read observes any move performed by the RHS:
                // `obj["self"] = obj` and `obj[key] = key` must not read a moved
                // receiver/key in native code.
                let actual = self.consume_expr(value)?;
                let closure_provenance = if self.type_may_contain_function_value(&actual) {
                    Some(self.expression_closure_provenance(value))
                } else {
                    None
                };
                let scalar_type = is_native_object_scalar(&actual).then_some(&actual);
                let expected = self.check_assign_target(target, *span, scalar_type)?;
                if !type_matches(&expected, &actual) {
                    return Err(type_error(*span, &expected, &actual));
                }
                if let Some(closure_provenance) = closure_provenance {
                    if let Some(name) = assign_target_root_name(target) {
                        self.reject_closure_reference_cycle(name, &closure_provenance, *span)?;
                        // Field/index writes update only one unknown slot. Without a
                        // path-sensitive container graph, retain the union of old and
                        // new edges; whole-variable assignment still replaces it and
                        // therefore clears stale edges precisely.
                        self.merge_closure_provenance(name, &closure_provenance, *span)?;
                    }
                }
                // Assigning a moved place re-initializes it (`user.name = x` after
                // `user.name` was moved makes it live again).
                if let Some(place) = self.assign_target_place(target) {
                    self.reinit_place(&place);
                }
                Ok(())
            }
            Stmt::CompoundAssign {
                target,
                op,
                value,
                span,
            } => {
                if let Some(name) = assign_target_root_name(target) {
                    self.reject_readonly_capture_assignment(name, *span)?;
                }
                // Compound assignment has the same RHS-before-target evaluation
                // order as ordinary projection assignment. Checking the target
                // after consuming the RHS lets the normal moved-place diagnostic
                // reject a receiver/key that the RHS just moved.
                let right = self.consume_expr(value)?;
                let left = self.check_assign_target(target, *span, None)?;
                if let (Some(facts), AssignTarget::Field { .. }) =
                    (&mut self.native_field_facts, target)
                {
                    if let Some(ty) = native_field_type(&left) {
                        facts
                            .compound_fields
                            .insert(std::ptr::from_ref(target) as usize, ty);
                    }
                }
                // `a += b` reads the target before writing it, so the target place
                // must still be live — a compound-assign to a moved field is a
                // use-after-move (`check_assign_target` only checks the base).
                if let Some(place) = self.assign_target_place(target) {
                    self.check_place_readable(&place, *span)?;
                }
                let actual = self.check_binary(*op, &left, &right, *span)?;
                if !type_matches(&left, &actual) {
                    return Err(type_error(*span, &left, &actual));
                }
                if let Some(place) = self.assign_target_place(target) {
                    self.reinit_place(&place);
                }
                Ok(())
            }
            Stmt::DestructureAssign {
                names,
                values,
                span,
            } => {
                if let Some(call) = input::destructure_call(values) {
                    if !self.contains(input::NAME) && !self.functions.contains_key(input::NAME) {
                        let args = input::direct_call(call).expect("direct input call");
                        if let [argument] = args {
                            if let Some(template) = input::template(argument)? {
                                return self.check_input_destructure(
                                    names,
                                    template,
                                    values[0].span,
                                );
                            }
                        }
                    }
                }
                if names.len() != values.len() {
                    return Err(KuError::runtime(
                        format!(
                            "destructuring assignment expects {} values but got {}",
                            names.len(),
                            values.len()
                        ),
                        *span,
                    ));
                }
                for (name, value) in names.iter().zip(values) {
                    if let Some(name) = name {
                        if self.contains(name) {
                            reject_direct_closure_cycle(name, value, *span)?;
                        }
                    }
                }
                let evaluated = values
                    .iter()
                    .map(|value| {
                        let actual = self.consume_expr(value)?;
                        // Preserve each evaluated value before the next RHS
                        // can replace a callable, but defer all destination stores.
                        let provenance = self.expression_closure_provenance(value);
                        Ok((actual, provenance))
                    })
                    .collect::<KuResult<Vec<_>>>()?;
                for (name, (actual, provenance)) in names.iter().zip(evaluated) {
                    let Some(name) = name else {
                        continue;
                    };
                    self.assign_or_define_destructured(name, actual, provenance, *span)?;
                }
                Ok(())
            }
            Stmt::ObjectDestructureAssign {
                bindings,
                rest,
                value,
                span,
            } => self.check_object_destructure_assign(bindings, rest.as_ref(), value, *span),
            Stmt::If {
                condition,
                then_branch,
                else_branch,
                span,
            } => {
                self.expect_condition(condition, *span)?;
                let before = self.scopes.clone();
                self.apply_nullable_condition(condition, true);
                self.check_block(then_branch)?;
                let then_scopes = self.scopes.clone();
                self.scopes = before.clone();
                self.apply_nullable_condition(condition, false);
                self.check_block(else_branch)?;
                let else_scopes = self.scopes.clone();
                let then_falls = !block_stops_fallthrough(then_branch);
                let else_falls = !block_stops_fallthrough(else_branch);
                self.scopes =
                    merge_if_scopes(before, then_scopes, else_scopes, then_falls, else_falls);
                Ok(())
            }
            Stmt::While {
                condition,
                body,
                span,
            } => {
                // A backedge reaches the condition, not the already-consumed
                // state after its first evaluation.
                let before = self.scopes.clone();
                let top = self.compute_loop_top(&before, Some(condition), body, None, *span);
                self.scopes = top;
                self.check_loop_analysis_budget()?;
                self.expect_condition(condition, *span)?;
                let condition_exit = self.scopes.clone();
                self.apply_nullable_condition(condition, true);
                self.loop_depth += 1;
                self.loop_break_states.push(Vec::new());
                self.loop_continue_states.push(Vec::new());
                let result = self.check_block(body);
                let breaks = self.loop_break_states.pop().unwrap_or_default();
                self.loop_continue_states.pop();
                self.loop_depth -= 1;
                result?;
                // Body fallthrough/continue first evaluates the condition again.
                // Its post-condition state covers the false edge; a body re-init
                // cannot make a value consumed by that last condition live.
                let mut exits = vec![condition_exit.clone()];
                exits.extend(breaks);
                self.scopes = merge_moved_scope_paths(condition_exit, &exits);
                Ok(())
            }
            Stmt::For {
                name,
                iterable,
                body,
                span,
            } => {
                if self.borrowed_expr_root(iterable).is_some() {
                    return Err(KuError::runtime(
                        "borrowed operation is not supported: for iteration; clone the array first",
                        iterable.span,
                    ));
                }
                let iterable_type = self.check_expr(iterable)?;
                let iterable_provenance = self.expression_closure_provenance(iterable);
                let element = match iterable_type {
                    Type::Array(element) => *element,
                    Type::Int => Type::Int,
                    Type::Unknown => Type::Unknown,
                    other => {
                        return Err(KuError::runtime(
                            format!(
                                "type error: for expects array or int but got {}",
                                type_name(&other)
                            ),
                            *span,
                        ));
                    }
                };
                let element_provenance = if self.type_may_contain_function_value(&element) {
                    iterable_provenance
                } else {
                    ClosureProvenance::empty()
                };
                let before = self.scopes.clone();
                let top = self.compute_loop_top(
                    &before,
                    None,
                    body,
                    Some((name, &element, &element_provenance)),
                    *span,
                );
                self.scopes = top;
                self.push_scope();
                self.loop_depth += 1;
                self.loop_break_states.push(Vec::new());
                self.loop_continue_states.push(Vec::new());
                let result = (|| -> KuResult<()> {
                    self.define(name.clone(), element, true, *span)?;
                    self.set_closure_provenance(name, element_provenance, *span)?;
                    for stmt in body {
                        self.check_stmt(stmt)?;
                    }
                    Ok(())
                })();
                let breaks = self.loop_break_states.pop().unwrap_or_default();
                self.loop_continue_states.pop();
                self.loop_depth -= 1;
                self.pop_scope();
                result?;
                self.scopes = self.after_loop_state(before, self.scopes.clone(), breaks);
                Ok(())
            }
            Stmt::Break { span } => {
                if self.loop_depth == 0 {
                    Err(KuError::runtime("break outside loop", *span))
                } else {
                    // Record the move state here: this state reaches the code after
                    // the loop, so a value moved before the break is moved after it.
                    if let Some(collector) = self.loop_break_states.last_mut() {
                        collector.push(self.scopes.clone());
                    }
                    Ok(())
                }
            }
            Stmt::Continue { span } => {
                if self.loop_depth == 0 {
                    Err(KuError::runtime("continue outside loop", *span))
                } else {
                    // A `continue` jumps to the top of the iteration, so the moves
                    // made before it are carried into the next one. `merge_if_scopes`
                    // drops this branch as diverging, so record it here instead.
                    if let Some(collector) = self.loop_continue_states.last_mut() {
                        collector.push(self.scopes.clone());
                    }
                    Ok(())
                }
            }
            Stmt::Function(function) => self.check_local_function(function),
            Stmt::Try {
                body,
                catch_name,
                catch_body,
                finally_body,
                span,
            } => {
                let before = self.scopes.clone();
                self.try_exit_collectors
                    .push(TryExitCollector::new(before.len()));
                self.recoverable_depth += 1;
                self.push_scope();
                let mut body_result = Ok(());
                for stmt in body {
                    body_result = self.check_stmt(stmt);
                    if body_result.is_err() {
                        break;
                    }
                    if stmt_stops_fallthrough(stmt) {
                        break;
                    }
                }
                self.pop_scope();
                self.recoverable_depth -= 1;
                if let Err(error) = body_result {
                    self.try_exit_collectors.pop();
                    self.scopes = before;
                    return Err(error);
                }
                let end_state = self.scopes.clone();
                let body_falls = !block_stops_fallthrough(body);
                let (mut pending_returns, body_throws) = self.take_current_try_exits();

                // These are the only paths that can reach code after the try if a
                // finally completes normally. Abrupt paths are kept separately so
                // an `if (...) { move; return }` does not poison ordinary
                // fallthrough, while still being validated by finally.
                let mut normal_paths = Vec::new();
                if body_falls {
                    normal_paths.push(end_state);
                }

                let mut pending_throws = Vec::new();
                if let Some(name) = catch_name {
                    // A catch begins at the join of the actual `fail` / `?` exit
                    // snapshots. In particular, do not merge the raw throw state
                    // into finally after a catch has re-initialized a value.
                    let catch_reachable = !body_throws.is_empty();
                    let dead_catch_evidence = if catch_reachable {
                        if let Some(evidence) = &mut self.anonymous_return_evidence {
                            evidence
                                .reachable_catches
                                .insert(stmt as *const Stmt as usize);
                        }
                        None
                    } else {
                        self.anonymous_return_evidence.take()
                    };
                    self.scopes = if catch_reachable {
                        merge_moved_scope_paths(before.clone(), &body_throws)
                    } else {
                        // Keep checking dead catch code for ordinary type/name
                        // errors, matching the checker’s existing behavior.
                        before.clone()
                    };
                    self.push_scope();
                    let catch_result = (|| -> KuResult<()> {
                        self.define(name.clone(), error_type(), false, *span)?;
                        // Flag the binding so its (struct-backed) fields stay movable,
                        // unlike a same-shaped user object literal.
                        if let Some(scope) = self.scopes.last_mut() {
                            if let Some(var) = scope.get_mut(name) {
                                var.struct_backed = true;
                            }
                        }
                        for stmt in catch_body {
                            self.check_stmt(stmt)?;
                            if stmt_stops_fallthrough(stmt) {
                                break;
                            }
                        }
                        Ok(())
                    })();
                    self.pop_scope();
                    if let Some(evidence) = dead_catch_evidence {
                        self.anonymous_return_evidence = Some(evidence);
                    }
                    let catch_end = self.scopes.clone();
                    if let Err(error) = catch_result {
                        self.try_exit_collectors.pop();
                        self.scopes = before;
                        return Err(error);
                    }
                    let (catch_returns, catch_throws) = self.take_current_try_exits();
                    if catch_reachable {
                        pending_returns.extend(catch_returns);
                        pending_throws = catch_throws;
                        if !block_stops_fallthrough(catch_body) {
                            normal_paths.push(catch_end);
                        }
                    }
                } else {
                    pending_throws = body_throws;
                }

                let normal_input = (!normal_paths.is_empty())
                    .then(|| merge_moved_scope_paths(before.clone(), &normal_paths));

                if finally_body.is_empty() {
                    self.scopes = normal_input.unwrap_or_else(|| before.clone());
                    self.try_exit_collectors.pop();
                    self.forward_try_exits(pending_returns, pending_throws);
                    return Ok(());
                }

                // Native lowering emits a normal, error and return copy of finally.
                // Check the same three path classes independently: every copy must
                // be safe, but a move on an exiting path must not leak into the
                // normal state after the try.
                let mut finally_paths = Vec::new();
                if let Some(state) = normal_input {
                    finally_paths.push((TryPathKind::Normal, state));
                }
                if !pending_returns.is_empty() {
                    finally_paths.push((
                        TryPathKind::Return,
                        merge_moved_scope_paths(before.clone(), &pending_returns),
                    ));
                }
                if !pending_throws.is_empty() {
                    finally_paths.push((
                        TryPathKind::Throw,
                        merge_moved_scope_paths(before.clone(), &pending_throws),
                    ));
                }
                // Unreachable finally code is still checked for type/name errors.
                if finally_paths.is_empty() {
                    finally_paths.push((TryPathKind::Normal, before.clone()));
                }

                let finally_falls = !block_stops_fallthrough(finally_body);
                let mut normal_after = None;
                let mut outgoing_returns = Vec::new();
                let mut outgoing_throws = Vec::new();
                for (path_kind, input) in finally_paths {
                    self.scopes = input;
                    let finally_result = self.check_block(finally_body);
                    if let Err(error) = finally_result {
                        self.try_exit_collectors.pop();
                        self.scopes = before;
                        return Err(error);
                    }
                    let finally_end = self.scopes.clone();
                    let (new_returns, new_throws) = self.take_current_try_exits();
                    outgoing_returns.extend(new_returns);
                    outgoing_throws.extend(new_throws);
                    if finally_falls {
                        match path_kind {
                            TryPathKind::Normal => normal_after = Some(finally_end),
                            TryPathKind::Return => outgoing_returns.push(finally_end),
                            TryPathKind::Throw => outgoing_throws.push(finally_end),
                        }
                    }
                }

                self.scopes = normal_after.unwrap_or_else(|| before.clone());
                self.try_exit_collectors.pop();
                self.forward_try_exits(outgoing_returns, outgoing_throws);
                Ok(())
            }
            Stmt::Fail { value, span } => {
                let actual = self.consume_expr(value)?;
                if actual != Type::String && !matches!(actual, Type::Object(_)) {
                    return Err(type_error(*span, &error_type(), &actual));
                }
                match &self.current_return {
                    Type::Result(_) => {
                        self.capture_try_exit(TryExitKind::Throw);
                        Ok(())
                    }
                    _ if self.recoverable_depth > 0 => {
                        self.capture_try_exit(TryExitKind::Throw);
                        Ok(())
                    }
                    other => Err(KuError::runtime(
                        format!(
                            "fail requires a Result return type or an enclosing try block, got {}",
                            type_name(other)
                        ),
                        *span,
                    )),
                }
            }
            Stmt::Panic { value, .. } => {
                self.check_expr(value)?;
                Ok(())
            }
            Stmt::Return { value, span } => {
                let expected = self.current_return.clone();
                let actual = match value {
                    Some(value) => self.consume_expr_expecting(value, Some(&expected))?,
                    None => Type::Void,
                };
                if !type_matches(&self.current_return, &actual) {
                    return Err(type_error(*span, &self.current_return, &actual));
                }
                self.observe_anonymous_return(&actual);
                self.capture_try_exit(TryExitKind::Return);
                Ok(())
            }
            Stmt::Print { value, .. } => {
                if let Some(facts) = &mut self.native_field_facts {
                    facts.record_display(value);
                }
                self.check_expr(value)?;
                Ok(())
            }
            Stmt::Expr { expr, .. } => {
                self.check_expr(expr)?;
                Ok(())
            }
        }
    }

    fn check_block(&mut self, body: &[Stmt]) -> KuResult<()> {
        self.push_scope();
        for stmt in body {
            self.check_stmt(stmt)?;
            if stmt_stops_fallthrough(stmt) {
                break;
            }
        }
        self.pop_scope();
        Ok(())
    }

    fn check_object_destructure_assign(
        &mut self,
        bindings: &[ObjectDestructureBinding],
        rest: Option<&ObjectDestructureRest>,
        value: &Expr,
        span: Span,
    ) -> KuResult<()> {
        let literal = self.native_pattern_source(value);
        let source_type = match self.check_object_destructure_source(value)? {
            Type::Struct(name) => {
                let structure = self.structs.get(&name).ok_or_else(|| {
                    KuError::runtime(format!("undefined struct '{name}'"), value.span)
                })?;
                Type::Object(structure.fields.clone())
            }
            other => other,
        };
        let source_provenance = self.expression_closure_provenance(value);
        let mut consumed = HashSet::new();
        match source_type {
            Type::Object(fields) => {
                for binding in bindings {
                    consumed.insert(binding.field.clone());
                    let actual = match fields.get(&binding.field) {
                        Some(ty) => ty.clone(),
                        None => match &binding.default {
                            Some(default) => self.consume_expr(default)?,
                            None => {
                                return Err(KuError::runtime(
                                    format!("object has no field '{}'", binding.field),
                                    binding.span,
                                ))
                            }
                        },
                    };
                    if let Some(facts) = &mut self.native_field_facts {
                        let id = std::ptr::from_ref(binding) as usize;
                        if let Some(ty) = native_field_type(&actual) {
                            facts.destructured.insert(id, ty);
                        } else {
                            facts.destructured.remove(&id);
                        }
                    }
                    if let Some(local) = &binding.local {
                        let provenance = if fields.contains_key(&binding.field) {
                            source_provenance.clone()
                        } else {
                            binding
                                .default
                                .as_ref()
                                .map_or_else(ClosureProvenance::empty, |default| {
                                    self.expression_closure_provenance(default)
                                })
                        };
                        let fresh_object = literal == Some(native_rest::LiteralSource::Tree)
                            && fields.contains_key(&binding.field)
                            && matches!(actual, Type::Object(_))
                            && !self.contains(local);
                        self.assign_or_define_destructured(
                            local,
                            actual,
                            provenance,
                            binding.span,
                        )?;
                        if fresh_object {
                            self.record_native_literal_site(
                                local,
                                binding,
                                native_rest::LiteralSource::Tree,
                            );
                        }
                    }
                }
                if let Some(rest) =
                    rest.and_then(|rest| rest.local.as_ref().map(|name| (rest, name)))
                {
                    let rest_fields = fields
                        .into_iter()
                        .filter(|(name, _)| !consumed.contains(name))
                        .collect::<HashMap<_, _>>();
                    let fresh = literal.filter(|_| !self.contains(rest.1));
                    self.assign_or_define_destructured(
                        rest.1,
                        Type::Object(rest_fields),
                        source_provenance.clone(),
                        rest.0.span,
                    )?;
                    if let Some(source) = fresh {
                        self.record_native_literal_site(rest.1, rest.0, source);
                    }
                }
                Ok(())
            }
            Type::DynamicObject | Type::StringMap | Type::Unknown => {
                for binding in bindings {
                    if let Some(default) = &binding.default {
                        self.consume_expr(default)?;
                    }
                    if let Some(local) = &binding.local {
                        let mut provenance = source_provenance.clone();
                        if let Some(default) = &binding.default {
                            provenance.merge(&self.expression_closure_provenance(default));
                        }
                        self.assign_or_define_destructured(
                            local,
                            Type::Unknown,
                            provenance,
                            binding.span,
                        )?;
                    }
                }
                if let Some(rest) =
                    rest.and_then(|rest| rest.local.as_ref().map(|name| (rest, name)))
                {
                    self.assign_or_define_destructured(
                        rest.1,
                        Type::DynamicObject,
                        source_provenance.clone(),
                        rest.0.span,
                    )?;
                }
                Ok(())
            }
            other => Err(KuError::runtime(
                format!(
                    "type error: object destructuring expects object but got {}",
                    type_name(&other)
                ),
                span,
            )),
        }
    }

    fn check_object_destructure_source(&mut self, value: &Expr) -> KuResult<Type> {
        if let ExprKind::Variable(module) = &value.kind {
            if metadata::is_std_module(module)
                && !self.contains(module)
                && self.std_modules.contains(module)
            {
                return std_module_object_type(module, value.span);
            }
        }
        self.consume_expr(value)
    }

    fn assign_or_define_destructured(
        &mut self,
        name: &str,
        actual: Type,
        mut provenance: ClosureProvenance,
        span: Span,
    ) -> KuResult<()> {
        if !self.type_may_contain_function_value(&actual) {
            provenance = ClosureProvenance::empty();
        }
        if !self.contains(name) {
            self.define_local(name, actual, true, span)?;
            return self.set_closure_provenance(name, provenance, span);
        }
        self.reject_readonly_capture_assignment(name, span)?;
        let binding = self.get_allow_moved(name, span)?;
        if !binding.mutable {
            return Err(KuError::runtime(
                format!("cannot assign to immutable variable '{name}'"),
                span,
            ));
        }
        if !type_matches(&binding.ty, &actual) {
            return Err(type_error(span, &binding.ty, &actual));
        }
        self.reject_closure_reference_cycle(name, &provenance, span)?;
        self.set_closure_provenance(name, provenance, span)?;
        self.update_function_value_binding_type(name, &actual);
        self.mark_initialized(name);
        Ok(())
    }

    fn check_expr(&mut self, expr: &Expr) -> KuResult<Type> {
        self.check_expr_with_field_receiver(expr, None, false)
    }

    fn optional_field_type(&self, target: &Type, name: &str, span: Span) -> KuResult<Type> {
        match target {
            Type::Null => Ok(Type::Null),
            Type::Struct(struct_name) => {
                let structure = self.structs.get(struct_name).ok_or_else(|| {
                    KuError::runtime(format!("undefined struct '{struct_name}'"), span)
                })?;
                Ok(structure.fields.get(name).cloned().unwrap_or(Type::Null))
            }
            Type::Object(fields) => Ok(fields.get(name).cloned().unwrap_or(Type::Null)),
            Type::Unknown => Ok(Type::Unknown),
            // A nullable receiver uses the same member type as its non-null
            // value. Preserve any null already present in the field itself.
            Type::Union(parts) if matches!(parts.as_slice(), [Type::Null, _] | [_, Type::Null]) => {
                let inner = if parts[0] == Type::Null {
                    &parts[1]
                } else {
                    &parts[0]
                };
                self.optional_field_type(inner, name, span)
                    .map(nullable::make_nullable)
            }
            other => Err(KuError::runtime(
                format!("type error: {} has no fields", type_name(other)),
                span,
            )),
        }
    }

    // Method dispatch and ordinary callable-field fallback share one receiver
    // evaluation. The memo belongs only to this Call expression, never another
    // visit, branch, statement or checker state. Field/place validation below
    // still runs; only the already-checked receiver's nested effects are reused.
    fn check_expr_with_field_receiver(
        &mut self,
        expr: &Expr,
        checked_receiver: Option<&Type>,
        plain_field_base: bool,
    ) -> KuResult<Type> {
        self.check_expression_context(expr, checked_receiver, plain_field_base, None)
    }

    fn check_expression_context(
        &mut self,
        expr: &Expr,
        checked_receiver: Option<&Type>,
        plain_field_base: bool,
        array_element: Option<&Type>,
    ) -> KuResult<Type> {
        self.completed_expression_provenance = None;
        let mut evaluated_provenance = None;
        self.check_depth += 1;
        if self.check_depth > MAX_CHECK_DEPTH {
            self.check_depth = self.check_depth.saturating_sub(1);
            return Err(KuError::runtime(
                "maximum check depth exceeded; expression is too deeply nested",
                expr.span,
            ));
        }
        let result = (|| -> KuResult<Type> {
            match &expr.kind {
                ExprKind::Literal(Literal::Int(_)) => Ok(Type::Int),
                ExprKind::Literal(Literal::Float(_)) => Ok(Type::Float),
                ExprKind::Literal(Literal::Bool(_)) => Ok(Type::Bool),
                ExprKind::Literal(Literal::String(_)) => Ok(Type::String),
                ExprKind::Literal(Literal::TemplateString(value)) => {
                    self.check_template_string(value, expr.span)?;
                    Ok(Type::String)
                }
                ExprKind::Literal(Literal::InputTemplate(_)) => Err(KuError::runtime(
                    "input placeholders require a direct call to the input builtin",
                    expr.span,
                )),
                ExprKind::Literal(Literal::Null) => Ok(Type::Null),
                ExprKind::Variable(name) => {
                    if !plain_field_base {
                        self.invalidate_native_object_binding(name);
                    }
                    if self.contains(name) {
                        let binding = self.get(name, expr.span)?;
                        if let Some(facts) = &mut self.native_field_facts {
                            if facts.displayed_local != Some(std::ptr::from_ref(expr) as usize) {
                                if let Some(origin) = facts.projected_locals.get(&binding.binding_id) {
                                    facts.typed_projections.insert(*origin);
                                }
                            }
                        }
                        return Ok(binding.ty);
                    }
                    if let Some(function) = self.functions.get(name) {
                        return function_value_type(name, function, expr.span);
                    }
                    Err(KuError::runtime(
                        format!("undefined variable '{name}'"),
                        expr.span,
                    ))
                }
                ExprKind::Unary { op, expr: right } => {
                    let right = self.check_expr(right)?;
                    match op {
                        UnaryOp::Negate if right == Type::Int || right == Type::Float => Ok(right),
                        UnaryOp::Not if right == Type::Bool => Ok(Type::Bool),
                        _ => Err(KuError::runtime(
                            format!("invalid unary operation for {}", type_name(&right)),
                            expr.span,
                        )),
                    }
                }
                ExprKind::Binary { left, op, right } => {
                    let mut left_type = self.check_expr(left)?;
                    let short_circuit = matches!(op, BinaryOp::And | BinaryOp::Or);
                    let facts = short_circuit.then(|| self.nullable_facts());
                    if short_circuit {
                        self.apply_nullable_condition(left, *op == BinaryOp::And);
                    }
                    let mut right_type = self.check_expr(right)?;
                    if let Some(facts) = facts {
                        self.join_nullable_facts(&facts);
                    }
                    if matches!(op, BinaryOp::Equal | BinaryOp::NotEqual) {
                        if matches!(right.kind, ExprKind::Literal(Literal::Null)) {
                            if let ExprKind::Variable(name) = &left.kind {
                                let declared = self.get_allow_moved(name, left.span)?.ty;
                                if nullable::contains_null(&declared) { left_type = declared; }
                            }
                        }
                        if matches!(left.kind, ExprKind::Literal(Literal::Null)) {
                            if let ExprKind::Variable(name) = &right.kind {
                                let declared = self.get_allow_moved(name, right.span)?.ty;
                                if nullable::contains_null(&declared) { right_type = declared; }
                            }
                        }
                    }
                    self.check_binary(*op, &left_type, &right_type, expr.span)
                }
                ExprKind::Call { callee, args } => {
                    let mut checked_receiver = None;
                    if let Some(ty) = self.check_array_map_call(callee, args, expr.span, &mut checked_receiver)? {
                        return Ok(ty);
                    }
                    if let Some(ty) = self.check_dotted_builtin_call(callee, args, expr.span)? {
                        return Ok(ty);
                    }
                    if let Some((enum_name, variant)) = enum_variant_path(callee) {
                        if self.enums.contains_key(&enum_name) {
                            return self
                                .check_enum_constructor(&enum_name, &variant, args, expr.span);
                        }
                    }
                    if let Some(ty) = self.check_std_method_call(callee, args, expr.span, &mut checked_receiver)? {
                        if self.type_may_contain_function_value(&ty) {
                            if let ExprKind::Field { target, name } = &callee.kind {
                                if name == "clone" && args.is_empty() {
                                    evaluated_provenance = Some(self.expression_closure_provenance(target));
                                }
                            }
                        }
                        return Ok(ty);
                    }
                    if let ExprKind::Variable(name) = &callee.kind {
                        if let Some(function) = (!self.contains(name)).then(|| self.functions.get(name).cloned()).flatten() {
                            if function.params.len() != args.len() {
                                return Err(KuError::runtime(
                                    format!(
                                        "function '{name}' expects {} arguments but got {}",
                                        function.params.len(),
                                        args.len()
                                    ),
                                    expr.span,
                                ));
                            }
                            let mut argument_provenance = Vec::with_capacity(args.len());
                            let mut generic_bindings = HashMap::new();
                            self.check_call_borrow_conflicts(args, &function.value_params, expr.span, None)?;
                            let mut actual_arg_types = Vec::with_capacity(args.len());
                            for (index, ((arg, expected), param)) in args.iter().zip(function.params.iter()).zip(&function.value_params).enumerate() {
                                let actual =
                                    self.check_arg_mode(arg, Some(expected), param.mode)?;
                                if !bind_generic_type(expected, &actual, &mut generic_bindings)
                                    || !type_matches(expected, &actual)
                                {
                                    return Err(argument_type_error(arg, expected, &actual, name, index, &param.name,
                                        (!name.starts_with("__ku_import")).then(|| function.parameter_spans[index])));
                                }
                                actual_arg_types.push(actual);
                                argument_provenance.push(self.expression_closure_provenance(arg));
                            }
                            if !function
                                .type_params
                                .iter()
                                .all(|name| generic_bindings.contains_key(name))
                            {
                                return Err(KuError::runtime(
                                    format!("function '{name}' could not infer generic type"),
                                    expr.span,
                                ));
                            }
                            let returns = substitute_generics(&function.returns, &generic_bindings);
                            if !function.type_params.is_empty() {
                                self.record_generic_call(name, &function, &generic_bindings, &actual_arg_types, expr.span)?;
                            }
                            let effect_params = function
                                .value_params
                                .iter()
                                .map(|param| FunctionValueParam {
                                    name: param.name.clone(),
                                    mode: param.mode,
                                    ty: param
                                        .ty
                                        .as_ref()
                                        .map(|ty| substitute_generics(ty, &generic_bindings)),
                                })
                                .collect::<Vec<_>>();
                            if self.readonly_capture.is_some() {
                                let audited_return = function.return_type.as_ref().map(|ty| {
                                    substitute_generics(ty, &generic_bindings)
                                });
                                self.with_http_lexical_scope(Some(function.body_id), &actual_arg_types, |checker| {
                                    checker.check_function_value_body(
                                        &effect_params,
                                        audited_return.as_ref(),
                                        &function.body,
                                        Some(function.body_id),
                                        &actual_arg_types,
                                        expr.span,
                                    )
                                })?;
                            }
                            self.apply_top_level_function_closure_effects(
                                &effect_params,
                                &function.body,
                                function.body_id,
                                &actual_arg_types,
                                &argument_provenance,
                                expr.span,
                            )?;
                            if self.type_may_contain_function_value(&returns) {
                                evaluated_provenance = Some(self.evaluated_call_return_provenance(
                                    &effect_params, &function.body, Some(function.body_id),
                                    &actual_arg_types, &argument_provenance,
                                    &ClosureProvenance::empty(),
                                ));
                            }
                            return Ok(if function.is_async {
                                Type::Task(Box::new(returns))
                            } else {
                                returns
                            });
                        }
                        if self.contains(name) {
                            // Like evaluation, retain the callable value before
                            // checking arguments that may replace its binding.
                            let callee_binding = self.get(name, callee.span)?;
                            let captured = callee_binding.closure_provenance;
                            let callee_type = callee_binding.ty;
                            if let Type::FunctionValue {
                                params,
                                return_type,
                                body,
                                body_id,
                                is_async,
                            } = callee_type
                            {
                                let (returns, actual_arg_types, argument_provenance) = self.check_function_value_call(
                                    FunctionValueBodyRef {
                                        params: &params,
                                        return_type: return_type.as_deref(),
                                        body: &body,
                                        body_id,
                                    },
                                    args,
                                    expr.span,
                                    Some(name),
                                    Some(callee),
                                )?;
                                if let Some(body_id) = body_id {
                                    self.apply_known_function_closure_effects(
                                        Some(name),
                                        &captured,
                                        ClosureBodyView {
                                            params: &params,
                                            body: &body,
                                            body_id,
                                        },
                                        &argument_provenance,
                                        &actual_arg_types,
                                        expr.span,
                                    )?;
                                } else {
                                    self.reject_erased_function_value_call_cycle(
                                        name,
                                        &params,
                                        &argument_provenance,
                                        expr.span,
                                    )?;
                                }
                                if self.type_may_contain_function_value(&returns) {
                                    evaluated_provenance = Some(self.evaluated_call_return_provenance(
                                        &params, &body, body_id, &actual_arg_types,
                                        &argument_provenance, &captured,
                                    ));
                                }
                                return Ok(if is_async {
                                    Type::Task(Box::new(returns))
                                } else {
                                    returns
                                });
                            }
                            return Err(KuError::runtime(
                                format!("cannot call {}", type_name(&callee_type)),
                                callee.span,
                            ));
                        }
                        if let Some(ty) = self.check_builtin_call(name, args, expr.span)? {
                            return Ok(ty);
                        }
                        Err(KuError::runtime(
                            format!("undefined function '{name}'"),
                            callee.span,
                        ))
                    } else {
                        if let Some(ty) =
                            self.check_http_service_method_call(callee, args, expr.span, &mut checked_receiver)?
                        {
                            return Ok(ty);
                        }
                        if let Some(ty) =
                            self.check_http_config_constructor_call(callee, args, expr.span)?
                        {
                            return Ok(ty);
                        }
                        let callee_root = expr_root_name(callee).map(str::to_string);
                        let callee_type = self.check_expr_with_field_receiver(callee, checked_receiver.as_ref(), false)?;
                        let captured = self.expression_closure_provenance(callee);
                        if let Type::FunctionValue {
                            params,
                            return_type,
                            body,
                            body_id,
                            is_async,
                        } = callee_type
                        {
                            let (returns, actual_arg_types, argument_provenance) = self.check_function_value_call(
                                FunctionValueBodyRef {
                                    params: &params,
                                    return_type: return_type.as_deref(),
                                    body: &body,
                                    body_id,
                                },
                                args,
                                expr.span,
                                None,
                                Some(callee),
                            )?;
                            if let Some(body_id) = body_id {
                                    self.apply_known_function_closure_effects(
                                        callee_root.as_deref(),
                                        &captured,
                                        ClosureBodyView {
                                            params: &params,
                                            body: &body,
                                            body_id,
                                        },
                                        &argument_provenance,
                                        &actual_arg_types,
                                        expr.span,
                                    )?;
                            } else {
                                self.reject_http_shared_unknown_call(&captured, expr.span)?;
                                for (param, argument) in params.iter().zip(&argument_provenance) {
                                    if param.ty.as_ref().is_none_or(|ty| self.type_may_contain_function_value(ty)) {
                                        self.reject_http_shared_unknown_call(argument, expr.span)?;
                                    }
                                }
                                if let Some(callee_root) = callee_root {
                                    self.reject_erased_function_value_call_cycle(
                                        &callee_root,
                                        &params,
                                        &argument_provenance,
                                        expr.span,
                                    )?;
                                }
                            }
                            if self.type_may_contain_function_value(&returns) {
                                evaluated_provenance = Some(self.evaluated_call_return_provenance(
                                    &params, &body, body_id, &actual_arg_types,
                                    &argument_provenance, &captured,
                                ));
                            }
                            Ok(if is_async {
                                Type::Task(Box::new(returns))
                            } else {
                                returns
                            })
                        } else {
                            Err(KuError::runtime(
                                format!("cannot call {}", type_name(&callee_type)),
                                callee.span,
                            ))
                        }
                    }
                }
                ExprKind::Array(values) => {
                    let mut element_type = array_element.cloned().unwrap_or(Type::Unknown);
                    let mut elements_provenance = ClosureProvenance::empty();
                    for value in values {
                        let actual = if matches!(array_element, Some(Type::Array(_))) && matches!(value.kind, ExprKind::Array(_)) {
                            self.consume_expr_expecting(value, array_element)?
                        } else {
                            self.consume_expr(value)?
                        };
                        if self.type_may_contain_function_value(&actual) {
                            elements_provenance.merge(&self.expression_closure_provenance(value));
                        }
                        if element_type == Type::Unknown {
                            element_type = actual;
                        } else if !type_matches(&element_type, &actual) {
                            return Err(type_error(value.span, &element_type, &actual));
                        }
                    }
                    if self.type_may_contain_function_value(&element_type) {
                        evaluated_provenance = Some(elements_provenance);
                    }
                    Ok(Type::Array(Box::new(element_type)))
                }
                ExprKind::Index { target, index } => {
                    let plain = matches!(index.kind, ExprKind::Literal(Literal::String(_)))
                        && self.plain_native_object(target);
                    let target_type = self.check_expr_with_field_receiver(target, None, plain)?;
                    let index_type = self.check_expr(index)?;
                    match target_type {
                        Type::Array(element) => {
                            if index_type != Type::Int {
                                return Err(type_error(index.span, &Type::Int, &index_type));
                            }
                            Ok(*element)
                        }
                        Type::String => {
                            if index_type != Type::Int {
                                return Err(type_error(index.span, &Type::Int, &index_type));
                            }
                            Ok(Type::String)
                        }
                        Type::Object(_) => {
                            if index_type != Type::String {
                                return Err(type_error(index.span, &Type::String, &index_type));
                            }
                            Ok(Type::Unknown)
                        }
                        Type::StringMap => {
                            if index_type != Type::String {
                                return Err(type_error(index.span, &Type::String, &index_type));
                            }
                            Ok(Type::String)
                        }
                        Type::DynamicObject => {
                            if index_type != Type::String {
                                return Err(type_error(index.span, &Type::String, &index_type));
                            }
                            Ok(Type::Unknown)
                        }
                        Type::Unknown => Ok(Type::Unknown),
                        other => Err(KuError::runtime(
                            format!("type error: cannot index {}", type_name(&other)),
                            target.span,
                        )),
                    }
                }
                ExprKind::Field { target, name } => {
                    if let ExprKind::Variable(module) = &target.kind {
                        if module == "http"
                            && !self.contains("http")
                            && self.std_modules.contains("http")
                        {
                            match name.as_str() {
                                "service" | "server" => {
                                    return Err(KuError::runtime(
                                        format!(
                                            "std module member 'http.{name}' is a function; call it as 'http.{name}()'"
                                        ),
                                        expr.span,
                                    ))
                                }
                                "status" => return Ok(http_status_type()),
                                "code" => return Ok(http_code_type()),
                                _ => {}
                            }
                        }
                        if let Some(enum_type) = self.enums.get(module) {
                            if let Some(payload) = enum_type.variants.get(name) {
                                if !payload.is_empty() {
                                    return Err(KuError::runtime(
                                        format!(
                                            "enum variant '{module}.{name}' has payload fields; variant constructors are not supported yet"
                                        ),
                                        expr.span,
                                    ));
                                }
                                return Ok(Type::Enum(module.clone()));
                            }
                            return Err(KuError::runtime(
                                format!("enum '{module}' has no variant '{name}'"),
                                expr.span,
                            ));
                        }
                    }
                    let target_type = match checked_receiver {
                        Some(ty) => ty.clone(),
                        None => self.check_expr_with_field_receiver(target, None, true)?,
                    };
                    // Reading a field whose place — or an ancestor of it — was moved
                    // out is a use-after-move. Only the exact path or an ancestor
                    // blocks; a moved *descendant* does not, so resolving an
                    // intermediate projection base (`config.user` on the way to
                    // `config.user.age`) stays legal even when a sibling under it
                    // was moved.
                    if let PlaceClass::Movable(place) = self.classify_place(expr) {
                        self.check_place_readable(&place, expr.span)?;
                    }
                    match target_type {
                        Type::Unknown => {
                            if let Some(facts) = &mut self.native_field_facts {
                                facts.object_fields.insert(
                                    std::ptr::from_ref(expr) as usize,
                                    TypeName::Custom("__ku_value".into()),
                                );
                            }
                            Ok(Type::Unknown)
                        }
                        Type::Struct(struct_name) => {
                            let Some(struct_type) = self.structs.get(&struct_name) else {
                                return Err(KuError::runtime(
                                    format!("undefined struct '{struct_name}'"),
                                    target.span,
                                ));
                            };
                            struct_type.fields.get(name).cloned().ok_or_else(|| {
                                unknown_struct_field_error(&struct_name, name, &struct_type.fields, field_name_span(expr.span, name))
                            })
                        }
                        Type::Object(fields) => {
                            let ty = fields.get(name).cloned().ok_or_else(|| {
                                KuError::runtime(format!("object has no field '{name}'"), expr.span)
                            })?;
                            self.record_native_object_field_type(expr, target, &ty);
                            Ok(ty)
                        }
                        Type::StringMap => Ok(Type::String),
                        Type::DynamicObject => Ok(Type::Unknown),
                        Type::Enum(enum_name) => {
                            let Some(enum_type) = self.enums.get(&enum_name) else {
                                return Err(KuError::runtime(
                                    format!("undefined enum '{enum_name}'"),
                                    target.span,
                                ));
                            };
                            if let Some(payload) = enum_type.variants.get(name) {
                                if !payload.is_empty() {
                                    return Err(KuError::runtime(
                                        format!(
                                            "enum variant '{enum_name}.{name}' has payload fields; variant constructors are not supported yet"
                                        ),
                                        expr.span,
                                    ));
                                }
                                Ok(Type::Enum(enum_name))
                            } else {
                                Err(KuError::runtime(
                                    format!("enum '{enum_name}' has no variant '{name}'"),
                                    expr.span,
                                ))
                            }
                        }
                        other => Err(KuError::runtime(
                            format!("type error: {} has no fields", type_name(&other)),
                            target.span,
                        )),
                    }
                }
                ExprKind::OptionalField { target, name } => {
                    let target_type = self.check_expr(target)?;
                    if let PlaceClass::Movable(mut place) = self.classify_place(target) {
                        // `?.` skips null receivers, but it still reads the
                        // selected place. A moved field is not a null state.
                        place.path.push(name.clone());
                        self.check_place_readable(&place, expr.span)?;
                    }
                    let ty = self.optional_field_type(&target_type, name, target.span)?;
                    self.record_native_optional_type(expr, &ty);
                    Ok(ty)
                }
                ExprKind::StructLiteral { name, fields } => {
                    let Some(struct_type) = self.structs.get(name).cloned() else {
                        return Err(KuError::runtime(
                            format!("undefined struct '{name}'"),
                            expr.span,
                        ));
                    };
                    let mut seen = HashSet::new();
                    let mut fields_provenance = ClosureProvenance::empty();
                    for (field_name, value) in fields {
                        if !seen.insert(field_name) {
                            return Err(KuError::runtime(
                                format!("duplicate field '{field_name}' in struct literal"),
                                value.span,
                            ));
                        }
                        let Some(expected) = struct_type.fields.get(field_name) else {
                            return Err(unknown_struct_field_error(name, field_name, &struct_type.fields, value.span));
                        };
                        let actual = self.consume_expr_expecting(value, Some(expected))?;
                        if self.type_may_contain_function_value(&actual) {
                            fields_provenance.merge(&self.expression_closure_provenance(value));
                        }
                        if !type_matches(expected, &actual) {
                            return Err(type_error(value.span, expected, &actual));
                        }
                    }
                    for field_name in struct_type.fields.keys() {
                        if !seen.contains(field_name) {
                            return Err(KuError::runtime(
                                format!("missing field '{field_name}' in struct literal '{name}'"),
                                expr.span,
                            ));
                        }
                    }
                    if self.type_may_contain_function_value(&Type::Struct(name.clone())) {
                        evaluated_provenance = Some(fields_provenance);
                    }
                    Ok(Type::Struct(name.clone()))
                }
                ExprKind::ObjectLiteral { fields } => {
                    let mut seen = HashSet::new();
                    let mut object_fields = HashMap::new();
                    let mut fields_provenance = ClosureProvenance::empty();
                    for (field_name, value) in fields {
                        if !seen.insert(field_name) {
                            return Err(KuError::runtime(
                                format!("duplicate field '{field_name}' in object literal"),
                                value.span,
                            ));
                        }
                        let actual = self.consume_expr(value)?;
                        if self.type_may_contain_function_value(&actual) {
                            fields_provenance.merge(&self.expression_closure_provenance(value));
                        }
                        object_fields.insert(field_name.clone(), actual);
                    }
                    if object_fields.values().any(|ty| self.type_may_contain_function_value(ty)) {
                        evaluated_provenance = Some(fields_provenance);
                    }
                    Ok(Type::Object(object_fields))
                }
                ExprKind::Match { value, arms } => self.check_match_expr(value, arms, expr.span),
                ExprKind::Await(task) => {
                    if self.async_depth == 0 {
                        return Err(KuError::runtime(
                            "await can only be used inside async fn",
                            expr.span,
                        ));
                    }
                    match self.consume_await_task_expr(task, expr.span)? {
                        Type::Task(value) => {
                            if self.type_may_contain_function_value(&value) {
                                evaluated_provenance = Some(self.expression_closure_provenance(task));
                            }
                            Ok(*value)
                        }
                        Type::Unknown => Ok(Type::Unknown),
                        other => Err(KuError::runtime(
                            format!("await expects task but got {}", type_name(&other)),
                            expr.span,
                        )),
                    }
                }
                ExprKind::TryUnwrap { expr: inner } => {
                    if let ExprKind::Index { target, index } = &inner.kind {
                        if self.borrowed_expr_root(target).is_some() {
                            return Err(KuError::runtime("borrowed operation is not supported: fallible object lookup; clone the object first", inner.span));
                        }
                        let target_type = self.check_expr(target)?;
                        if matches!(
                            target_type,
                            Type::Object(_) | Type::StringMap | Type::DynamicObject | Type::KuValue
                        ) {
                            let index_type = self.check_expr(index)?;
                            // A KuValue index accepts a str key (object member) or
                            // an int key (array element); concrete objects/maps
                            // require str keys.
                            let key_ok = if target_type == Type::KuValue {
                                index_type == Type::String || index_type == Type::Int
                            } else {
                                index_type == Type::String
                            };
                            if !key_ok {
                                return Err(type_error(index.span, &Type::String, &index_type));
                            }
                            // `obj[key]?` yields a KuValue — a first-class tagged
                            // dynamic value, not the concrete field type. A
                            // StringMap is homogeneous str, so it unwraps to str.
                            let value_type = match target_type {
                                Type::StringMap => Type::String,
                                _ => Type::KuValue,
                            };
                            // `obj[key]?` unwraps a Result(missing_key): it needs a
                            // Result return type or an enclosing try, and yields the
                            // unwrapped value type (not a nullable).
                            self.check_result_propagation(expr.span)?;
                            return Ok(value_type);
                        }
                    }
                    match self.consume_expr(inner)? {
                        Type::Result(value) => {
                            if self.type_may_contain_function_value(&value) {
                                evaluated_provenance = Some(self.expression_closure_provenance(inner));
                            }
                            // `inner` has already been consumed, but the statement
                            // containing this `?` has not yet run its store/re-init.
                            // This is the precise error edge for ownership flow.
                            self.check_result_propagation(expr.span)?;
                            Ok(*value)
                        }
                        other => Err(KuError::runtime(
                            format!("'?' expects Result but got {}", type_name(&other)),
                            expr.span,
                        )),
                    }
                }
                ExprKind::Function {
                    params,
                    return_type,
                    body,
                } => {
                    self.check_closure_literal(params, return_type.as_ref(), body, expr.span, None)
                }
            }
        })()
        .and_then(|ty| {
            self.reject_readonly_http_native_capture_read(expr, &ty)?;
            if matches!(&expr.kind, ExprKind::Await(_))
                || matches!(&expr.kind, ExprKind::Call { callee, .. } if self.nullable_call_may_mutate(callee))
            {
                self.invalidate_captured_nullable_facts();
            }
            Ok(ty)
        });
        // Publish only this successful expression. Nested body checking and
        // argument evaluation may have overwritten the slot; none is this
        // expression's result. A later check/statement clears it before reuse.
        self.completed_expression_provenance = match (&result, evaluated_provenance) {
            (Ok(_), Some(provenance)) => {
                Some((expr as *const Expr as usize, expr.span, provenance))
            }
            _ => None,
        };
        self.check_depth = self.check_depth.saturating_sub(1);
        result
    }

    /// Check a closure literal against an optional expected function type drawn
    /// from context (a typed binding, a function-typed parameter, a `return`
    /// position, or a struct field). The expected type only ever fills in
    /// unannotated parameters and is validated against any explicit annotation:
    ///
    /// * rule 4 — with no expected function type, every parameter must be
    ///   explicitly annotated, otherwise it is rejected;
    /// * rule 6 — the expected type's parameter count must match exactly;
    /// * rule 7 — an explicit annotation must agree with the expected type.
    ///
    /// Inference never looks at how the body uses a parameter.
    fn check_closure_literal(
        &mut self,
        params: &[FunctionParam],
        return_type: Option<&TypeName>,
        body: &[Stmt],
        span: Span,
        expected: Option<&Type>,
    ) -> KuResult<Type> {
        reject_duplicate_function_value_params(params)?;

        // Only a non-async function type from context supplies expected params.
        let expected_fn = match expected {
            Some(Type::FunctionValue {
                params,
                is_async: false,
                ..
            }) => Some(params.as_slice()),
            _ => None,
        };

        // rule 6: the expected function type's arity must match exactly.
        if let Some(expected_params) = expected_fn {
            if expected_params.len() != params.len() {
                return Err(KuError::runtime(
                    format!(
                        "closure has {} parameter(s) but the expected function type takes {}",
                        params.len(),
                        expected_params.len()
                    ),
                    span,
                ));
            }
        }

        let mut resolved_params = Vec::with_capacity(params.len());
        for (index, param) in params.iter().enumerate() {
            if expected_fn
                .and_then(|params| params.get(index))
                .is_some_and(|expected| expected.mode != param.mode)
            {
                return Err(KuError::runtime(
                    "callable parameter mode mismatch",
                    param.span,
                ));
            }
            let expected_param = expected_fn
                .and_then(|expected_params| expected_params.get(index))
                .and_then(|param| param.ty.clone());
            let ty = match &param.ty {
                Some(annotation) => {
                    let annotated = self.resolve_type_name(annotation, param.span)?;
                    // rule 7: an explicit annotation must match the expected type.
                    if let Some(expected_param) = &expected_param {
                        if !type_matches(expected_param, &annotated) {
                            return Err(type_error(param.span, expected_param, &annotated));
                        }
                    }
                    Some(annotated)
                }
                None => match expected_param {
                    Some(ty) => Some(ty),
                    // rule 4: no annotation and no expected type from context.
                    None => {
                        return Err(KuError::runtime(
                            "closure parameter needs a type annotation or an expected function type from context",
                            param.span,
                        ));
                    }
                },
            };
            resolved_params.push(FunctionValueParam {
                name: param.name.clone(),
                mode: param.mode,
                ty,
            });
        }

        let own_return = return_type
            .map(|ty| self.resolve_type_name(ty, span).map(Box::new))
            .transpose()?;

        let arg_types = resolved_params
            .iter()
            .map(|param| param.ty.clone().unwrap_or(Type::Unknown))
            .collect::<Vec<_>>();

        let saved_async_depth = self.async_depth;
        self.async_depth = 0;
        let body_id = self.fresh_function_body_id();
        let visible_names = self
            .visible_binding_ids()
            .into_keys()
            .collect::<HashSet<_>>();
        let captured_names = checker_closure_capture_names(params, body, &visible_names);
        self.reject_borrowed_captures(&captured_names, span)?;
        self.record_function_body_outer_bindings(body_id, &captured_names);
        let inferred = self.check_function_value_body_impl(
            FunctionValueBodyRef {
                params: &resolved_params,
                return_type: own_return.as_deref(),
                body,
                body_id: Some(body_id),
            },
            &arg_types,
            span,
            own_return.is_none(),
        );
        self.async_depth = saved_async_depth;
        let inferred = inferred?;

        // The resulting function value's return type: an explicit annotation
        // wins; otherwise always fold in the body-inferred return type. Inferring
        // the *return* type from the body is legitimate and always done (rule 5
        // only forbids reverse-inferring *parameter* types from the body). This
        // lets `f = () => { return 5 }` resolve to `fn(): int`, which is what an
        // owned function value needs to be stored, cloned, or compared.
        let result_return = match own_return {
            Some(return_type) => Some(return_type),
            None => Some(Box::new(inferred)),
        };

        Ok(Type::FunctionValue {
            params: resolved_params,
            return_type: result_return,
            body: body.to_vec(),
            body_id: Some(body_id),
            is_async: false,
        })
    }

    /// Like [`check_expr`], but when `expr` is a closure literal the expected
    /// function type from context is threaded into the closure check.
    fn check_expr_expecting(&mut self, expr: &Expr, expected: Option<&Type>) -> KuResult<Type> {
        // Keep the ordinary homogeneous inference rule. Only an explicitly
        // declared sum supplies a common element type to a mixed literal.
        if let (ExprKind::Array(_), Some(Type::Array(element))) = (&expr.kind, expected) {
            // A direct call must retain the declared depth of nested empty
            // literals. Otherwise [unknown] reaches generic binding, which
            // rejects it before checking a concrete array parameter. Check
            // every nonempty sibling against the same concrete shape; never
            // fill an unbound generic from its own signature.
            let mut leaf = element.as_ref();
            while let Type::Array(inner) = leaf {
                leaf = inner.as_ref();
            }
            if matches!(element.as_ref(), Type::Union(_))
                || (matches!(element.as_ref(), Type::Array(_))
                    && matches!(leaf, Type::Int | Type::Bool | Type::String))
            {
                return self.check_expression_context(expr, None, false, Some(element));
            }
        }
        if let ExprKind::Function {
            params,
            return_type,
            body,
        } = &expr.kind
        {
            self.completed_expression_provenance = None;
            return self.check_closure_literal(
                params,
                return_type.as_ref(),
                body,
                expr.span,
                expected,
            );
        }
        self.check_expr(expr)
    }

    /// Like [`consume_expr`], but threads an expected function type into a
    /// closure literal. A closure literal is a fresh value, so the ownership
    /// move-tracking done by `consume_expr` never applies to it.
    fn consume_expr_expecting(&mut self, expr: &Expr, expected: Option<&Type>) -> KuResult<Type> {
        if matches!(expr.kind, ExprKind::Function { .. }) {
            return self.check_expr_expecting(expr, expected);
        }
        if matches!(expr.kind, ExprKind::Array(_)) {
            let actual = self.check_expr_expecting(expr, expected)?;
            return self.consume_checked_expr(expr, actual);
        }
        self.consume_expr(expr)
    }

    /// Argument ownership is declared by the callee, including function values.
    /// Invoking a function value itself remains a non-consuming read.
    fn check_arg_mode(
        &mut self,
        expr: &Expr,
        expected: Option<&Type>,
        mode: ParamMode,
    ) -> KuResult<Type> {
        let ty = self.check_expr_expecting(expr, expected)?;
        self.check_checked_arg_mode(expr, ty, mode)
    }

    fn check_checked_arg_mode(&mut self, expr: &Expr, ty: Type, mode: ParamMode) -> KuResult<Type> {
        if mode == ParamMode::View {
            return Ok(ty);
        }
        if let Some(root) = self.borrowed_expr_root(expr) {
            if self.is_owned_type(&ty) || matches!(ty, Type::Generic(_) | Type::Unknown) {
                return Err(KuError::runtime(format!("cannot pass borrowed value rooted at '{root}' to owning parameter; use '.clone()' to create an owned value"), expr.span));
            }
        }
        self.consume_checked_expr(expr, ty)
    }

    fn check_binary(&self, op: BinaryOp, left: &Type, right: &Type, span: Span) -> KuResult<Type> {
        match op {
            BinaryOp::Add if self.template_mode && can_template_concat(left, right) => {
                Ok(Type::String)
            }
            BinaryOp::Add if left == &Type::String && right == &Type::String => Ok(Type::String),
            BinaryOp::Equal | BinaryOp::NotEqual if type_matches(left, right) => Ok(Type::Bool),
            BinaryOp::Equal | BinaryOp::NotEqual
                if (left == &Type::Null && nullable::contains_null(right))
                    || (right == &Type::Null && nullable::contains_null(left)) =>
            {
                Ok(Type::Bool)
            }
            // A KuValue is a first-class tagged value: `==` / `!=` compare it
            // against anything (by tag + value); arithmetic stays rejected.
            BinaryOp::Equal | BinaryOp::NotEqual
                if left == &Type::KuValue || right == &Type::KuValue =>
            {
                Ok(Type::Bool)
            }
            _ if left == &Type::Unknown || right == &Type::Unknown => Ok(Type::Unknown),
            BinaryOp::Add
            | BinaryOp::Subtract
            | BinaryOp::Multiply
            | BinaryOp::Divide
            | BinaryOp::Remainder => numeric_result(op, left, right, span),
            BinaryOp::Less | BinaryOp::LessEqual | BinaryOp::Greater | BinaryOp::GreaterEqual
                if is_numeric(left) && is_numeric(right) =>
            {
                Ok(Type::Bool)
            }
            BinaryOp::And | BinaryOp::Or if left == &Type::Bool && right == &Type::Bool => {
                Ok(Type::Bool)
            }
            _ => Err(KuError::runtime(
                format!(
                    "type error: cannot apply operator to {} and {}",
                    type_name(left),
                    type_name(right)
                ),
                span,
            )),
        }
    }

    fn check_template_string(&mut self, raw: &str, span: Span) -> KuResult<()> {
        // Validate the separately parsed AST before the regular type-checking
        // pass. Capture analysis and checking must share the same resource bound.
        let interpolations = template_interpolations(raw, span)?;
        let mut validated = 0;
        crate::runtime::interpreter::visit_template_capture_expressions(raw, span, |_| {
            validated += 1;
            Ok(())
        })
        .map_err(|mut error| {
            if matches!(
                error.kind,
                crate::error::KuErrorKind::Lex | crate::error::KuErrorKind::Parse
            ) && !error.message.starts_with("capture analysis limit:")
            {
                if let Some(interpolation) = interpolations.get(validated) {
                    return map_template_error(error, interpolation);
                }
            }
            // Capture-budget errors (including the parser token budget) already
            // carry the enclosing template span, unlike snippet parse errors.
            // Do not rebase them as if those positions were snippet-relative.
            error.span = span;
            error
        })?;
        for interpolation in interpolations {
            let mut tokens = crate::lexer::Lexer::new(&interpolation.source)
                .tokenize()
                .map_err(|err| map_template_error(err, &interpolation))?;
            for token in &mut tokens {
                token.span = Span::new(
                    template_position(interpolation.span.start, token.span.start),
                    template_position(interpolation.span.start, token.span.end),
                );
            }
            let expr = crate::parser::Parser::new(tokens).parse_expression_only()?;
            let saved = self.template_mode;
            self.template_mode = true;
            let result = self.check_expr(&expr);
            self.template_mode = saved;
            result?;
        }
        Ok(())
    }

    fn check_builtin_call(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
    ) -> KuResult<Option<Type>> {
        if let Some(kind) = crate::interop::ReturnKind::for_bound(name) {
            self.check_interop_arguments(args, span)?;
            return Ok(Some(Type::Result(Box::new(match kind {
                crate::interop::ReturnKind::Null => Type::Null,
                crate::interop::ReturnKind::Int => Type::Int,
                crate::interop::ReturnKind::Str => Type::String,
                crate::interop::ReturnKind::Bool => Type::Bool,
            }))));
        }
        if name == input::NAME {
            return self.check_input(args, span).map(Some);
        }
        let Some(signature) = metadata::builtin_signature(name) else {
            return Ok(None);
        };
        if let ("println", [value], Some(facts)) = (name, args, &mut self.native_field_facts) {
            facts.record_display(value);
        }
        Ok(Some(self.apply_stdlib_signature(&signature, args, span)?))
    }

    fn check_interop_arguments(&mut self, args: &[Expr], span: Span) -> KuResult<()> {
        crate::interop::binding_arguments(args, span)?;
        if self.async_depth != 0 || self.readonly_capture.is_some() {
            return Err(KuError::runtime(
                "interop bridge calls may block and require synchronous CLI execution",
                span,
            ));
        }
        let args = &args[2..];
        let modes = vec![ParamMode::View; args.len()];
        self.check_argument_modes_conflicts(args, &modes, span)?;
        for argument in args {
            let ty = self.check_expr(argument)?;
            if !matches!(ty, Type::Int | Type::Bool | Type::String | Type::Null) {
                return Err(KuError::runtime(
                    "interop arguments must be int, bool, str or null",
                    argument.span,
                ));
            }
        }
        Ok(())
    }

    fn check_result_propagation(&mut self, span: Span) -> KuResult<()> {
        if !matches!(self.current_return, Type::Result(_)) && self.recoverable_depth == 0 {
            return Err(KuError::runtime(
                "'?' requires a Result return type or an enclosing try block",
                span,
            ));
        }
        self.capture_try_exit(TryExitKind::Throw);
        Ok(())
    }

    fn check_assign_target(
        &mut self,
        target: &AssignTarget,
        span: Span,
        scalar_type: Option<&Type>,
    ) -> KuResult<Type> {
        // This exemption only covers one fixed field on the original binding.
        // The RHS was checked first, so any escape or capture has already
        // invalidated the binding. The new value must keep the exact scalar tag.
        let direct_scalar_field = self.native_field_facts.is_some()
            && scalar_type.is_some()
            && matches!(target, AssignTarget::Field { target, .. }
                if matches!(target.kind, ExprKind::Variable(_)));
        let expected = match target {
            AssignTarget::Variable(name) => {
                let binding = self.get(name, span)?;
                if !binding.mutable {
                    return Err(KuError::runtime(
                        format!("cannot assign to immutable variable '{name}'"),
                        span,
                    ));
                }
                Ok(binding.ty)
            }
            AssignTarget::Index { target, index } => {
                let target_type = self.check_expr(target)?;
                let index_type = self.check_expr(index)?;
                // A store can retain a new string key. Borrowed storage must
                // not escape the call. Existing owned keys remain reusable.
                if index_type == Type::String
                    && matches!(
                        target_type,
                        Type::Object(_) | Type::DynamicObject | Type::StringMap
                    )
                    && self.borrowed_expr_root(index).is_some()
                {
                    return Err(KuError::runtime(
                        "borrowed operation is not supported: object key assignment; clone the key first",
                        index.span,
                    ));
                }
                match target_type {
                    Type::Array(element) => {
                        if index_type != Type::Int {
                            return Err(type_error(index.span, &Type::Int, &index_type));
                        }
                        Ok(*element)
                    }
                    Type::Unknown => Ok(Type::Unknown),
                    Type::Object(_) => {
                        if index_type != Type::String {
                            return Err(type_error(index.span, &Type::String, &index_type));
                        }
                        Ok(Type::Unknown)
                    }
                    Type::StringMap => {
                        if index_type != Type::String {
                            return Err(type_error(index.span, &Type::String, &index_type));
                        }
                        Ok(Type::String)
                    }
                    Type::DynamicObject => {
                        if index_type != Type::String {
                            return Err(type_error(index.span, &Type::String, &index_type));
                        }
                        Ok(Type::Unknown)
                    }
                    other => Err(KuError::runtime(
                        format!("type error: cannot index {}", type_name(&other)),
                        target.span,
                    )),
                }
            }
            AssignTarget::Field { target, name } => {
                match self.check_expr_with_field_receiver(target, None, direct_scalar_field)? {
                    Type::Struct(struct_name) => {
                        let Some(struct_type) = self.structs.get(&struct_name) else {
                            return Err(KuError::runtime(
                                format!("undefined struct '{struct_name}'"),
                                target.span,
                            ));
                        };
                        struct_type.fields.get(name).cloned().ok_or_else(|| {
                            unknown_struct_field_error(
                                &struct_name,
                                name,
                                &struct_type.fields,
                                span,
                            )
                        })
                    }
                    Type::Object(fields) => fields.get(name).cloned().ok_or_else(|| {
                        KuError::runtime(format!("object has no field '{name}'"), span)
                    }),
                    Type::StringMap => Ok(Type::String),
                    Type::DynamicObject => Ok(Type::Unknown),
                    other => Err(KuError::runtime(
                        format!("type error: {} has no fields", type_name(&other)),
                        target.span,
                    )),
                }
            }
        }?;
        if let Some(name) = assign_target_root_name(target) {
            // Check the resolved root after the normal move and type checks.
            let binding = self.scopes.iter().rev().find_map(|scope| scope.get(name));
            if binding.is_some_and(|binding| binding.source_constant) {
                return Err(KuError::runtime(
                    format!("cannot assign to immutable variable '{name}'"),
                    span,
                ));
            }
            if self.native_field_facts.is_some()
                && (!direct_scalar_field || scalar_type != Some(&expected))
            {
                self.invalidate_native_object_binding(name);
            }
        }
        Ok(expected)
    }

    fn check_http_service_method_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: Span,
        checked_receiver: &mut Option<Type>,
    ) -> KuResult<Option<Type>> {
        let ExprKind::Field { target, name } = &callee.kind else {
            return Ok(None);
        };
        if !matches!(
            name.as_str(),
            "get" | "post" | "put" | "del" | "listen" | "bind" | "run" | "close"
        ) {
            return Ok(None);
        }
        let target_type = self.check_method_receiver(target, checked_receiver)?;
        if (name == "run" || name == "close") && is_http_listener_type(&target_type) {
            self.reject_http_handler_control_call(target, &target_type, name, span)?;
            if !args.is_empty() {
                return Err(KuError::runtime(
                    format!(
                        "http listener {name} expects 0 arguments but got {}",
                        args.len()
                    ),
                    span,
                ));
            }
            return Ok(Some(Type::Result(Box::new(Type::Null))));
        }
        if !is_http_service_type(&target_type) {
            return Ok(None);
        }
        if name == "run" || name == "close" {
            return Ok(None);
        }
        self.reject_http_handler_control_call(target, &target_type, name, span)?;
        if name == "listen" || name == "bind" {
            if args.len() != 1 {
                return Err(KuError::runtime(
                    format!(
                        "http service {name} expects 1 argument but got {}",
                        args.len()
                    ),
                    span,
                ));
            }
            let address = self.check_expr(&args[0])?;
            if !type_matches(&Type::String, &address) {
                return Err(type_error(args[0].span, &Type::String, &address));
            }
            if name == "listen" {
                // Native listen owns and frees the server on every return path.
                // Model that ownership transfer so a caught listen error cannot
                // reuse a dangling server pointer.
                self.consume_checked_expr(target, target_type)?;
            }
            return Ok(Some(if name == "bind" {
                Type::Result(Box::new(http_listener_type()))
            } else {
                Type::Result(Box::new(Type::Null))
            }));
        }
        if args.len() != 2 {
            return Err(KuError::runtime(
                format!(
                    "http service {name} expects 2 arguments but got {}",
                    args.len()
                ),
                span,
            ));
        }
        let path_type = self.check_expr(&args[0])?;
        if !type_matches(&Type::String, &path_type) {
            return Err(type_error(args[0].span, &Type::String, &path_type));
        }
        let handler_arg = &args[1];
        // A factory call may replace a callable while evaluating its arguments.
        // Audit/freeze the value actually returned, not pre-evaluation evidence.
        // Inline handlers retain their HTTP-specific parameter inference below.
        let handler_type = if matches!(handler_arg.kind, ExprKind::Function { .. }) {
            None
        } else {
            Some(self.check_expr(handler_arg)?)
        };
        let async_handler = matches!(
            &handler_type,
            Some(Type::FunctionValue { is_async: true, .. })
        );
        let handler_provenance = self.expression_closure_provenance(handler_arg);
        if handler_provenance.http_callable_body_uncertain {
            return Err(KuError::runtime(
                "cannot prove HTTP-shared function binding safety after an indirect replacement with an unproven body",
                handler_arg.span,
            ).with_diagnostic_id(DiagnosticId::HttpSharedCallableReassignment));
        }
        if !self.closure_capture_boundaries.is_empty()
            && !handler_provenance.dependencies.is_empty()
        {
            return Err(KuError::runtime(
                "cannot prove HTTP-shared function binding registration order inside a deferred closure; register the capturing route directly in its owning scope",
                span,
            ).with_diagnostic_id(DiagnosticId::HttpSharedCallableReassignment));
        }
        if let ExprKind::Function {
            params,
            return_type,
            body,
        } = &handler_arg.kind
        {
            reject_duplicate_function_value_params(params)?;
            let captures = checker_closure_capture_names(
                params,
                body,
                &self.visible_binding_ids().into_keys().collect(),
            );
            let params = params
                .iter()
                .map(|param| {
                    Ok(FunctionValueParam {
                        name: param.name.clone(),
                        mode: param.mode,
                        ty: param
                            .ty
                            .as_ref()
                            .map(|ty| self.resolve_type_name(ty, param.span))
                            .transpose()?,
                    })
                })
                .collect::<KuResult<Vec<_>>>()?;
            let return_type = return_type
                .as_ref()
                .map(|ty| self.resolve_type_name(ty, handler_arg.span).map(Box::new))
                .transpose()?;
            let body_id = self.fresh_function_body_id();
            self.record_function_body_outer_bindings(body_id, &captures);
            self.check_http_handler(
                name,
                &params,
                return_type.as_deref(),
                body,
                Some(body_id),
                handler_arg.span,
            )?;
        } else {
            match handler_type.expect("non-inline HTTP handler was checked above") {
                Type::FunctionValue {
                    params,
                    return_type,
                    body,
                    body_id,
                    is_async,
                } => {
                    let saved_async_depth = self.async_depth;
                    self.async_depth = usize::from(is_async);
                    let checked = self.check_http_handler(
                        name,
                        &params,
                        return_type.as_deref(),
                        &body,
                        body_id,
                        handler_arg.span,
                    );
                    self.async_depth = saved_async_depth;
                    checked?;
                }
                Type::Unknown => {
                    return Err(KuError::runtime(
                        "http handler cannot prove a function value is read-only because its type or body is unavailable",
                        handler_arg.span,
                    ));
                }
                _ => {
                    return Err(KuError::runtime(
                        format!("http service {name} handler must be a function"),
                        handler_arg.span,
                    ));
                }
            }
        }
        // Route registration mutates the named service in place. Returning the
        // service would create an untracked second owner of native's raw pointer.
        self.freeze_http_shared_callables(&handler_provenance, span, async_handler)?;
        Ok(Some(Type::Null))
    }

    fn check_http_config_constructor_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: Span,
    ) -> KuResult<Option<Type>> {
        let ExprKind::Field { target, name } = &callee.kind else {
            return Ok(None);
        };
        if !matches!(name.as_str(), "client" | "service" | "server") {
            return Ok(None);
        }
        let ExprKind::Variable(module) = &target.kind else {
            return Ok(None);
        };
        if module != "http" || self.contains("http") || !self.std_modules.contains("http") {
            return Ok(None);
        }
        if args.len() > 1 {
            return Err(KuError::runtime(
                format!(
                    "http.{name} expects 0 or 1 arguments but got {}",
                    args.len()
                ),
                span,
            ));
        }
        if let Some(config) = args.first() {
            let config_type = self.check_expr(config)?;
            if !matches!(
                config_type,
                Type::Object(_) | Type::DynamicObject | Type::Unknown
            ) {
                return Err(type_error(
                    config.span,
                    &Type::Object(HashMap::new()),
                    &config_type,
                ));
            }
            let allowed = if name == "client" {
                &HTTP_CLIENT_CONFIG_FIELDS[..]
            } else {
                &HTTP_SERVICE_CONFIG_FIELDS[..]
            };
            validate_http_config_fields(&config_type, allowed, config.span)?;
        }
        Ok(Some(if name == "client" {
            http_client_type()
        } else {
            http_service_type()
        }))
    }

    fn apply_http_config_constructor_signature(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
    ) -> KuResult<Type> {
        if args.len() > 1 {
            return Err(KuError::runtime(
                format!(
                    "function '{name}' expects 0 or 1 arguments but got {}",
                    args.len()
                ),
                span,
            ));
        }
        if let Some(config) = args.first() {
            let config_type = self.check_expr(config)?;
            if !matches!(
                config_type,
                Type::Object(_) | Type::DynamicObject | Type::Unknown
            ) {
                return Err(type_error(
                    config.span,
                    &Type::Object(HashMap::new()),
                    &config_type,
                ));
            }
            let allowed = if name == "http.client" {
                &HTTP_CLIENT_CONFIG_FIELDS[..]
            } else {
                &HTTP_SERVICE_CONFIG_FIELDS[..]
            };
            validate_http_config_fields(&config_type, allowed, config.span)?;
        }
        Ok(if name == "http.client" {
            http_client_type()
        } else {
            http_service_type()
        })
    }

    fn apply_redis_client_constructor_signature(
        &mut self,
        args: &[Expr],
        span: Span,
    ) -> KuResult<Type> {
        expect_arg_count("redis.client", args.len(), 1, span)?;
        let config = &args[0];
        let config_type = self.check_expr(config)?;
        if !matches!(
            config_type,
            Type::Object(_) | Type::DynamicObject | Type::Unknown
        ) {
            return Err(type_error(
                config.span,
                &Type::Object(HashMap::new()),
                &config_type,
            ));
        }
        validate_redis_client_config(&config_type, config.span)?;
        Ok(Type::Result(Box::new(Type::Native(
            metadata::REDIS_CLIENT.to_string(),
        ))))
    }

    fn apply_net_client_constructor_signature(
        &mut self,
        args: &[Expr],
        span: Span,
    ) -> KuResult<Type> {
        expect_arg_count("net.client", args.len(), 1, span)?;
        let config = &args[0];
        let config_type = self.check_expr(config)?;
        if !matches!(
            config_type,
            Type::Object(_) | Type::DynamicObject | Type::Unknown
        ) {
            return Err(type_error(
                config.span,
                &Type::Object(HashMap::new()),
                &config_type,
            ));
        }
        validate_net_client_config(&config_type, config.span)?;
        validate_net_tls_literal(config)?;
        Ok(Type::Result(Box::new(Type::Native(
            metadata::NET_CLIENT.to_string(),
        ))))
    }

    fn apply_mysql_client_constructor_signature(
        &mut self,
        args: &[Expr],
        span: Span,
    ) -> KuResult<Type> {
        expect_arg_count("mysql.client", args.len(), 1, span)?;
        let config = &args[0];
        let config_type = self.check_expr(config)?;
        if !matches!(
            config_type,
            Type::Object(_) | Type::DynamicObject | Type::Unknown
        ) {
            return Err(type_error(
                config.span,
                &Type::Object(HashMap::new()),
                &config_type,
            ));
        }
        validate_mysql_client_config(&config_type, config.span)?;
        Ok(Type::Result(Box::new(Type::Native(
            metadata::MYSQL_CLIENT.to_string(),
        ))))
    }

    fn apply_pg_client_signature(&mut self, args: &[Expr], span: Span) -> KuResult<Type> {
        expect_arg_count("pg.client", args.len(), 1, span)?;
        let config_type = self.check_expr(&args[0])?;
        match &config_type {
            Type::Object(fields) => {
                const ALLOWED: [&str; 6] = [
                    "conninfo",
                    "max_connections",
                    "max_waiters",
                    "connect_timeout_ms",
                    "acquire_timeout_ms",
                    "query_timeout_ms",
                ];
                let mut unknown = fields
                    .keys()
                    .filter(|key| !ALLOWED.contains(&key.as_str()))
                    .collect::<Vec<_>>();
                unknown.sort();
                if let Some(key) = unknown.first() {
                    return Err(KuError::runtime(
                        format!("unknown pg client config field '{key}'"),
                        args[0].span,
                    ));
                }
                let Some(conninfo) = fields.get("conninfo") else {
                    return Err(KuError::runtime(
                        "pg.client config requires string field 'conninfo'",
                        args[0].span,
                    ));
                };
                if !type_matches(&Type::String, conninfo) {
                    return Err(KuError::runtime(
                        "pg.client config field 'conninfo' must be str",
                        args[0].span,
                    ));
                }
                for field in ALLOWED.iter().skip(1) {
                    if let Some(actual) = fields.get(*field) {
                        if !type_matches(&Type::Int, actual) {
                            return Err(KuError::runtime(
                                format!("pg.client config field '{field}' must be int"),
                                args[0].span,
                            ));
                        }
                    }
                }
            }
            Type::DynamicObject | Type::Unknown => {}
            actual => {
                return Err(type_error(
                    args[0].span,
                    &Type::Object(HashMap::new()),
                    actual,
                ));
            }
        }
        Ok(Type::Result(Box::new(Type::Native(
            metadata::PG_CLIENT.to_string(),
        ))))
    }

    fn apply_pg_client_query_signature(
        &mut self,
        args: &[Expr],
        span: Span,
        checked_receiver: Option<&Type>,
    ) -> KuResult<Type> {
        if args.len() != 3 {
            return Err(KuError::runtime(
                "PostgreSQL client query requires query(sql, params); pass [] when there are no parameters",
                span,
            ));
        }
        let client = match checked_receiver {
            Some(ty) => ty.clone(),
            None => self.check_expr(&args[0])?,
        };
        let expected_client = Type::Native(metadata::PG_CLIENT.to_string());
        if client != expected_client {
            return Err(type_error(args[0].span, &expected_client, &client));
        }
        let sql = self.check_expr(&args[1])?;
        if sql != Type::String {
            return Err(type_error(args[1].span, &Type::String, &sql));
        }
        let params = self.check_expr(&args[2])?;
        let empty_literal = matches!(&args[2].kind, ExprKind::Array(values) if values.is_empty());
        let expected_params = Type::Array(Box::new(Type::String));
        if params != expected_params && !empty_literal {
            return Err(type_error(args[2].span, &expected_params, &params));
        }
        self.reject_effectful_args_on_captured_native_receiver(
            &args[0],
            &client,
            &args[1..],
            span,
        )?;
        Ok(Type::Result(Box::new(Type::Native(
            metadata::PG_RESULT.to_string(),
        ))))
    }

    fn apply_pg_client_query_one_typed_signature(
        &mut self,
        args: &[Expr],
        span: Span,
        checked_receiver: Option<&Type>,
    ) -> KuResult<Type> {
        expect_arg_count("pg_client.query_one_typed", args.len(), 5, span)?;
        let client = match checked_receiver {
            Some(ty) => ty.clone(),
            None => self.check_expr(&args[0])?,
        };
        let expected_client = Type::Native(metadata::PG_CLIENT.to_string());
        if client != expected_client {
            return Err(type_error(args[0].span, &expected_client, &client));
        }
        let sql = self.check_expr(&args[1])?;
        if sql != Type::String {
            return Err(type_error(args[1].span, &Type::String, &sql));
        }
        // Contextual boxing belongs only to this API. Each expression is
        // checked once, in source order; ordinary mixed arrays stay unchanged.
        let expected_params = Type::Array(Box::new(Type::KuValue));
        if let ExprKind::Array(elements) = &args[2].kind {
            for element in elements {
                let actual = self.consume_expr(element)?;
                if !matches!(
                    actual,
                    Type::Int | Type::Bool | Type::Null | Type::String | Type::KuValue
                ) {
                    return Err(KuError::runtime("typed PostgreSQL parameters accept only int, bool, str, null or a checked KuValue", element.span));
                }
            }
        } else {
            let actual = self.check_expr(&args[2])?;
            if actual != expected_params {
                return Err(type_error(args[2].span, &expected_params, &actual));
            }
        }
        for schema in &args[3..] {
            let actual = self.check_expr(schema)?;
            let expected = Type::Array(Box::new(Type::String));
            if actual != expected
                && !matches!(&schema.kind, ExprKind::Array(elements) if elements.is_empty())
            {
                return Err(type_error(schema.span, &expected, &actual));
            }
        }
        self.reject_effectful_args_on_captured_native_receiver(
            &args[0],
            &client,
            &args[1..],
            span,
        )?;
        Ok(Type::Result(Box::new(Type::Native(
            metadata::PG_RESULT.to_string(),
        ))))
    }

    fn check_http_handler(
        &mut self,
        method: &str,
        params: &[FunctionValueParam],
        return_type: Option<&Type>,
        body: &[Stmt],
        body_id: Option<FunctionBodyId>,
        span: Span,
    ) -> KuResult<()> {
        if params.len() > 1 {
            return Err(KuError::runtime(
                format!(
                    "ordinary HTTP route handler for {method} accepts fn() or fn(req); fn(req, res) is not allowed"
                ),
                span,
            ));
        }
        if body.is_empty() || body_id.is_none() {
            return Err(KuError::runtime(
                "http handler cannot prove a function value is read-only because its body is unavailable",
                span,
            ));
        }
        let arg_types = if let Some(param) = params.first() {
            if matches!(param.name.as_str(), "res" | "writer") {
                return Err(KuError::runtime(
                    "http handler parameter must be named req, or _req when an adapter requires an unused request parameter; res/writer parameters are not allowed in ordinary handlers",
                    span,
                ));
            }
            if param.name != "req" && param.name != "_req" {
                return Err(KuError::runtime(
                    format!(
                        "http handler parameter must be named req, or _req when an adapter requires an unused request parameter; got '{}'",
                        param.name
                    ),
                    span,
                ));
            }
            if param.name == "req" && !function_body_uses_name(body, "req") {
                return Err(KuError::runtime(
                    "http handler parameter 'req' is unused; write fn() when the route does not need the request",
                    span,
                ));
            }
            vec![http_request_type()]
        } else {
            Vec::new()
        };
        reject_http_side_effect_response_calls(body, span)?;
        let response = http_response_type();
        let result_response = Type::Result(Box::new(response.clone()));
        let allowed = union_or_single(vec![response.clone(), result_response.clone()]);
        if let Some(return_type) = return_type {
            if !type_matches(&allowed, return_type) {
                return Err(http_handler_return_error(span, return_type));
            }
        }
        if !block_may_return(body, matches!(return_type, Some(Type::Result(_)))) {
            return Err(http_handler_return_error(span, &Type::Null));
        }
        let actual = self.with_http_lexical_scope(body_id, &arg_types, |checker| {
            checker.check_function_value_call_with_types_readonly_captures(
                FunctionValueBodyRef {
                    params,
                    return_type,
                    body,
                    body_id,
                },
                &arg_types,
                span,
            )
        })?;
        if !type_matches(&allowed, &actual) {
            return Err(http_handler_return_error(span, &actual));
        }
        Ok(())
    }

    fn check_enum_constructor(
        &mut self,
        enum_name: &str,
        variant: &str,
        args: &[Expr],
        span: Span,
    ) -> KuResult<Type> {
        let Some(enum_type) = self.enums.get(enum_name) else {
            return Err(KuError::runtime(
                format!("undefined enum '{enum_name}'"),
                span,
            ));
        };
        let Some(expected_fields) = enum_type.variants.get(variant).cloned() else {
            return Err(KuError::runtime(
                format!("enum '{enum_name}' has no variant '{variant}'"),
                span,
            ));
        };
        if expected_fields.len() != args.len() {
            return Err(KuError::runtime(
                format!(
                    "enum variant '{enum_name}.{variant}' expects {} arguments but got {}",
                    expected_fields.len(),
                    args.len()
                ),
                span,
            ));
        }
        for (arg, expected) in args.iter().zip(expected_fields.iter()) {
            let actual = self.consume_expr(arg)?;
            if !type_matches(expected, &actual) {
                return Err(type_error(arg.span, expected, &actual));
            }
        }
        Ok(Type::Enum(enum_name.to_string()))
    }

    fn check_match_expr(&mut self, value: &Expr, arms: &[MatchArm], span: Span) -> KuResult<Type> {
        if arms.is_empty() {
            return Err(KuError::runtime("match requires at least one arm", span));
        }
        let value_type = self.check_expr(value)?;
        // Binding an owned enum payload MOVES it out of the scrutinee (the backend
        // clears the slot), so a match that binds one consumes the scrutinee.
        // Record that move after the arms are checked, so later uses (a second
        // match, a clone, passing it on) are rejected instead of silently reading
        // an emptied payload.
        // Task-containing match input is itself an owning read. Otherwise a
        // binding arm could transfer its handle while the original name remained
        // available for a second await (including through a container wrapper).
        let consumes_scrutinee = self.match_consumes_scrutinee(&value_type, arms)
            || self.match_guard_type_contains_task(&value_type);
        if consumes_scrutinee && self.borrowed_expr_root(value).is_some() {
            return Err(KuError::runtime("borrowed operation is not supported: match with owned payload binding; clone the scrutinee first", value.span));
        }
        let has_final_wildcard = arms.last().is_some_and(|arm| {
            arm.guard.is_none() && matches!(&arm.pattern, MatchPattern::Wildcard)
        });
        let unit_variant_count = match &value_type {
            Type::Enum(name) => self
                .enums
                .get(name)
                .filter(|layout| {
                    layout.variants.values().all(Vec::is_empty)
                        && arms[..arms.len() - usize::from(has_final_wildcard)]
                            .iter()
                            .all(|arm| {
                                matches!(&arm.pattern, MatchPattern::EnumVariant { fields, .. }
                                    if fields.is_empty())
                            })
                })
                .map(|layout| layout.variants.len()),
            _ => None,
        };
        let before_arms = self.scopes.clone();
        let mut guard_fallthrough = HashMap::new();
        let mut arm_scopes = Vec::with_capacity(arms.len());
        let mut result_type = Type::Unknown;
        let mut saw_unguarded_catch_all = false;
        let mut covered_full_variants = HashSet::new();
        let mut covered_patterns = HashSet::new();
        for arm in arms {
            let unit_variant = match &arm.pattern {
                MatchPattern::EnumVariant { variant, .. } if unit_variant_count.is_some() => {
                    Some(variant.as_str())
                }
                _ => None,
            };
            self.scopes = match (unit_variant, unit_variant_count) {
                (Some(variant), _) => guard_fallthrough
                    .remove(variant)
                    .unwrap_or_else(|| before_arms.clone()),
                (None, Some(count))
                    if matches!(&arm.pattern, MatchPattern::Wildcard)
                        && !guard_fallthrough.is_empty() =>
                {
                    // An unguarded variant removed its snapshot when it selected
                    // its arm. Remaining snapshots are false guards on tags that
                    // can still reach the wildcard. Unseen tags share the baseline.
                    let mut paths = std::mem::take(&mut guard_fallthrough)
                        .into_values()
                        .collect::<Vec<_>>();
                    if paths.len() + covered_full_variants.len() < count {
                        paths.push(before_arms.clone());
                    }
                    merge_moved_scope_paths(before_arms.clone(), &paths)
                }
                _ => before_arms.clone(),
            };
            if saw_unguarded_catch_all {
                return Err(KuError::runtime(
                    "match arm after catch-all pattern is unreachable",
                    arm.span,
                ));
            }
            self.push_scope();
            if let Err(err) = self.check_match_pattern(&arm.pattern, &value_type, arm.span) {
                self.pop_scope();
                return Err(err);
            }
            if let MatchPattern::EnumVariant {
                enum_name, variant, ..
            } = &arm.pattern
            {
                if covered_full_variants.contains(variant) {
                    self.pop_scope();
                    return Err(KuError::runtime(
                        format!("match arm for '{enum_name}.{variant}' is unreachable"),
                        arm.span,
                    ));
                }
            }
            if arm.guard.is_none() {
                if pattern_is_catch_all(&arm.pattern) {
                    saw_unguarded_catch_all = true;
                }
                if let MatchPattern::EnumVariant { variant, .. } = &arm.pattern {
                    if enum_pattern_covers_all_payload(&arm.pattern) {
                        covered_full_variants.insert(variant.clone());
                    }
                }
                let key = pattern_key(&arm.pattern);
                if covered_patterns.contains(&key) {
                    self.pop_scope();
                    return Err(KuError::runtime(
                        "match arm pattern is unreachable",
                        arm.span,
                    ));
                }
                covered_patterns.insert(key);
            }
            if let Some(guard) = &arm.guard {
                // A guard probes this arm; failure must leave its Task payloads
                // available to later arms. Track only the newly bound pattern
                // variables, so creating/awaiting an unrelated Task stays legal.
                let tentative_tasks = self
                    .scopes
                    .last()
                    .expect("match arm scope")
                    .iter()
                    .filter(|(_, binding)| self.match_guard_type_contains_task(&binding.ty))
                    .map(|(name, binding)| {
                        (name.clone(), binding.binding_id, binding.moves.clone())
                    })
                    .collect::<Vec<_>>();
                let guard_type = self.check_expr(guard)?;
                if guard_type != Type::Bool {
                    self.pop_scope();
                    return Err(type_error(guard.span, &Type::Bool, &guard_type));
                }
                for (name, id, previous_moves) in tentative_tasks {
                    let changed = self
                        .scopes
                        .last()
                        .and_then(|scope| scope.get(&name))
                        .is_some_and(|binding| {
                            binding.binding_id == id && binding.moves != previous_moves
                        });
                    if changed {
                        self.pop_scope();
                        return Err(KuError::runtime(
                            format!("cannot consume tentative Task binding '{name}' in a match guard; await or move it only in the selected arm"),
                            guard.span,
                        ).with_diagnostic_id(crate::error::DiagnosticId::TaskGuardMove));
                    }
                }
                if let Some(variant) = unit_variant {
                    // A false guard leaves its outer moves in effect. A different
                    // tag skips this guard, and the arm's own bindings expire here.
                    guard_fallthrough.insert(variant, self.scopes[..before_arms.len()].to_vec());
                }
            }
            let actual = self.consume_expr(&arm.value);
            self.pop_scope();
            let actual = actual?;
            arm_scopes.push(self.scopes.clone());
            if result_type == Type::Unknown {
                result_type = actual;
            } else if !type_matches(&result_type, &actual) {
                return Err(type_error(arm.value.span, &result_type, &actual));
            }
        }
        self.scopes = merge_moved_scope_paths(before_arms, &arm_scopes);
        if !saw_unguarded_catch_all {
            if let Type::Enum(enum_name) = &value_type {
                let Some(enum_type) = self.enums.get(enum_name) else {
                    return Err(KuError::runtime(
                        format!("undefined enum '{enum_name}'"),
                        span,
                    ));
                };
                let missing = enum_type
                    .variants
                    .keys()
                    .filter(|variant| !covered_full_variants.contains(*variant))
                    .cloned()
                    .collect::<Vec<_>>();
                if !missing.is_empty() {
                    return Err(KuError::runtime(
                        format!(
                            "match on enum '{enum_name}' is not exhaustive; missing {}",
                            missing.join(", ")
                        ),
                        span,
                    ));
                }
            }
        }
        if consumes_scrutinee {
            // Record a move from the checked place without replaying a subject's await or calls.
            self.consume_checked_expr(value, value_type)?;
        }
        Ok(result_type)
    }

    fn match_guard_type_contains_task(&self, root: &Type) -> bool {
        let mut pending = vec![root];
        let mut structs = HashSet::new();
        let mut enums = HashSet::new();
        while let Some(ty) = pending.pop() {
            match ty {
                Type::Task(_) => return true,
                Type::Array(inner) | Type::Result(inner) => pending.push(inner),
                Type::Union(types) => pending.extend(types),
                Type::Object(fields) => pending.extend(fields.values()),
                Type::Struct(name) if structs.insert(name.as_str()) => {
                    if let Some(layout) = self.structs.get(name) {
                        pending.extend(layout.fields.values());
                    }
                }
                Type::Enum(name) if enums.insert(name.as_str()) => {
                    if let Some(layout) = self.enums.get(name) {
                        pending.extend(layout.variants.values().flatten());
                    }
                }
                // Function signatures do not own their parameter/return types;
                // captures have their own existing move checks.
                _ => {}
            }
        }
        false
    }

    /// True when matching `value` binds an owned enum payload — the backend moves
    /// that payload out of the scrutinee, so the match consumes it.
    fn match_consumes_scrutinee(&self, value_type: &Type, arms: &[MatchArm]) -> bool {
        let Type::Enum(enum_name) = value_type else {
            return false;
        };
        let Some(enum_type) = self.enums.get(enum_name) else {
            return false;
        };
        arms.iter().any(|arm| {
            let MatchPattern::EnumVariant {
                variant, fields, ..
            } = &arm.pattern
            else {
                return false;
            };
            let Some(field_types) = enum_type.variants.get(variant) else {
                return false;
            };
            fields
                .iter()
                .zip(field_types)
                .any(|(pat, ty)| matches!(pat, MatchPattern::Binding(_)) && self.is_owned_type(ty))
        })
    }

    fn check_match_pattern(
        &mut self,
        pattern: &MatchPattern,
        expected: &Type,
        span: Span,
    ) -> KuResult<()> {
        // Each ancestor retains a cursor over siblings, rather than a Rust call
        // frame or one pending entry per field. Keep the original preorder so
        // definitions and the first diagnostic still follow source order.
        let mut ancestors: Vec<
            std::iter::Zip<std::slice::Iter<'_, MatchPattern>, std::vec::IntoIter<Type>>,
        > = Vec::new();
        let mut current = Some((pattern, std::borrow::Cow::Borrowed(expected)));
        while let Some((pattern, expected)) = current.take() {
            match pattern {
                MatchPattern::Wildcard => {}
                MatchPattern::Binding(name) => {
                    self.define(name.clone(), expected.as_ref().clone(), false, span)?;
                }
                MatchPattern::Literal(literal) => {
                    let actual = type_of_literal(literal);
                    if !type_matches(expected.as_ref(), &actual) {
                        return Err(type_error(span, expected.as_ref(), &actual));
                    }
                }
                MatchPattern::EnumVariant {
                    enum_name,
                    variant,
                    fields,
                } => {
                    let expected_enum = Type::Enum(enum_name.clone());
                    if !type_matches(expected.as_ref(), &expected_enum) {
                        return Err(type_error(span, expected.as_ref(), &expected_enum));
                    }
                    let Some(enum_type) = self.enums.get(enum_name) else {
                        return Err(KuError::runtime(
                            format!("undefined enum '{enum_name}'"),
                            span,
                        ));
                    };
                    let Some(payload) = enum_type.variants.get(variant).cloned() else {
                        return Err(KuError::runtime(
                            format!("enum '{enum_name}' has no variant '{variant}'"),
                            span,
                        ));
                    };
                    if payload.len() != fields.len() {
                        return Err(KuError::runtime(
                            format!(
                                "match pattern '{enum_name}.{variant}' expects {} fields but got {}",
                                payload.len(),
                                fields.len()
                            ),
                            span,
                        ));
                    }
                    let mut children = fields.iter().zip(payload);
                    if let Some((field, ty)) = children.next() {
                        ancestors.push(children);
                        current = Some((field, std::borrow::Cow::Owned(ty)));
                        continue;
                    }
                }
            }
            while let Some(children) = ancestors.last_mut() {
                if let Some((field, ty)) = children.next() {
                    current = Some((field, std::borrow::Cow::Owned(ty)));
                    break;
                }
                ancestors.pop();
            }
        }
        Ok(())
    }

    fn check_dotted_builtin_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: Span,
    ) -> KuResult<Option<Type>> {
        let Some((module, function)) = dotted_name(callee) else {
            return Ok(None);
        };
        if self.contains(&module) {
            return Ok(None);
        }
        if module == "time" {
            return Ok(Some(self.check_time_call(&function, args, span)?));
        }
        if module == "pg" && function != "client" {
            return Err(KuError::runtime(
                format!(
                    "PostgreSQL module API 'pg.{function}' is not public; construct one pooled client with 'pg.client(config)?' and call receiver methods"
                ),
                span,
            ));
        }
        if matches!(module.as_str(), "pg_client" | "pg_result") {
            return Err(KuError::runtime(
                format!(
                    "PostgreSQL compiler-internal API '{module}.{function}' is not public; call the receiver method instead"
                ),
                span,
            ));
        }
        let Some(signature) = metadata::dotted_signature(&module, &function) else {
            if metadata::is_std_module(&module) && self.std_modules.contains(&module) {
                return Err(KuError::runtime(
                    format!("unknown stdlib function '{module}.{function}'"),
                    span,
                ));
            }
            return Ok(None);
        };
        if metadata::module_requires_import(&module) && !self.std_modules.contains(&module) {
            return Err(KuError::runtime(
                format!("std module '{module}' must be imported before use"),
                span,
            ));
        }
        Ok(Some(self.apply_stdlib_signature(&signature, args, span)?))
    }

    fn check_time_call(&mut self, function: &str, args: &[Expr], span: Span) -> KuResult<Type> {
        let actuals = args
            .iter()
            .map(|arg| self.check_expr(arg))
            .collect::<KuResult<Vec<_>>>()?;
        match function {
            "steady_millis" => {
                expect_arg_count("time.steady_millis", args.len(), 0, span)?;
                Ok(Type::Int)
            }
            "now" => {
                expect_arg_count("time.now", args.len(), 0, span)?;
                Ok(Type::Int)
            }
            "instant" => {
                expect_arg_count("time.instant", args.len(), 0, span)?;
                Ok(Type::DynamicObject)
            }
            "elapsed" => {
                expect_arg_count("time.elapsed", args.len(), 1, span)?;
                expect_dynamic_object_arg("time.elapsed", &actuals[0], args[0].span)?;
                Ok(Type::Int)
            }
            "unix" => {
                expect_arg_count_range("time.unix", args.len(), 0, 1, span)?;
                if let Some(actual) = actuals.first() {
                    expect_dynamic_object_arg("time.unix", actual, args[0].span)?;
                }
                Ok(Type::Int)
            }
            "millis" => {
                expect_arg_count_range("time.millis", args.len(), 0, 1, span)?;
                if let Some(actual) = actuals.first() {
                    expect_dynamic_object_arg("time.millis", actual, args[0].span)?;
                }
                Ok(Type::Int)
            }
            "from_unix" | "from_millis" => {
                expect_arg_count(&format!("time.{function}"), args.len(), 1, span)?;
                expect_type_arg(&actuals[0], &Type::Int, args[0].span)?;
                Ok(Type::DynamicObject)
            }
            "date" => match args.len() {
                0 => Ok(calendar_date_type()),
                1 => {
                    expect_dynamic_object_arg("time.date", &actuals[0], args[0].span)?;
                    Ok(Type::Result(Box::new(calendar_date_type())))
                }
                2 => {
                    expect_dynamic_object_arg("time.date", &actuals[0], args[0].span)?;
                    expect_type_arg(&actuals[1], &Type::String, args[1].span)?;
                    Ok(Type::Result(Box::new(calendar_date_type())))
                }
                3 => {
                    for (actual, arg) in actuals.iter().zip(args) {
                        expect_type_arg(actual, &Type::Int, arg.span)?;
                    }
                    Ok(Type::Result(Box::new(calendar_date_type())))
                }
                _ => Err(KuError::runtime(
                    format!(
                        "function 'time.date' expects 0, 1, 2, or 3 arguments but got {}",
                        args.len()
                    ),
                    span,
                )),
            },
            "datetime" => {
                if args.len() != 6 && args.len() != 7 {
                    return Err(KuError::runtime(
                        format!(
                            "function 'time.datetime' expects 6 or 7 arguments but got {}",
                            args.len()
                        ),
                        span,
                    ));
                }
                for (index, actual) in actuals.iter().enumerate() {
                    let expected = if index == 6 { Type::String } else { Type::Int };
                    expect_type_arg(actual, &expected, args[index].span)?;
                }
                Ok(Type::Result(Box::new(Type::DynamicObject)))
            }
            "format" => match args.len() {
                1 => {
                    expect_dynamic_object_arg("time.format", &actuals[0], args[0].span)?;
                    Ok(Type::String)
                }
                2 | 3 => {
                    expect_dynamic_object_arg("time.format", &actuals[0], args[0].span)?;
                    expect_type_arg(&actuals[1], &Type::String, args[1].span)?;
                    if args.len() == 3 {
                        expect_type_arg(&actuals[2], &Type::String, args[2].span)?;
                    }
                    Ok(Type::Result(Box::new(Type::String)))
                }
                _ => Err(KuError::runtime(
                    format!(
                        "function 'time.format' expects 1, 2, or 3 arguments but got {}",
                        args.len()
                    ),
                    span,
                )),
            },
            "parse" => {
                if args.is_empty() || args.len() > 3 {
                    return Err(KuError::runtime(
                        format!(
                            "function 'time.parse' expects 1, 2, or 3 arguments but got {}",
                            args.len()
                        ),
                        span,
                    ));
                }
                for (actual, arg) in actuals.iter().zip(args) {
                    expect_type_arg(actual, &Type::String, arg.span)?;
                }
                Ok(Type::Result(Box::new(Type::DynamicObject)))
            }
            "duration" => {
                if args.len() != 1 && args.len() != 2 {
                    return Err(KuError::runtime(
                        format!(
                            "function 'time.duration' expects 1 or 2 arguments but got {}",
                            args.len()
                        ),
                        span,
                    ));
                }
                expect_type_arg(&actuals[0], &Type::Int, args[0].span)?;
                if args.len() == 2 {
                    expect_type_arg(&actuals[1], &Type::String, args[1].span)?;
                }
                Ok(Type::Result(Box::new(Type::DynamicObject)))
            }
            "add" | "sub" | "diff" | "compare" => {
                expect_arg_count(&format!("time.{function}"), args.len(), 2, span)?;
                expect_dynamic_object_arg(&format!("time.{function}"), &actuals[0], args[0].span)?;
                expect_dynamic_object_arg(&format!("time.{function}"), &actuals[1], args[1].span)?;
                Ok(match function {
                    "compare" => Type::Int,
                    "diff" => Type::DynamicObject,
                    _ => Type::DynamicObject,
                })
            }
            "parts" => match args.len() {
                1 => {
                    expect_dynamic_object_arg("time.parts", &actuals[0], args[0].span)?;
                    Ok(calendar_parts_type())
                }
                2 => {
                    expect_dynamic_object_arg("time.parts", &actuals[0], args[0].span)?;
                    expect_type_arg(&actuals[1], &Type::String, args[1].span)?;
                    Ok(Type::Result(Box::new(calendar_parts_type())))
                }
                _ => Err(KuError::runtime(
                    format!(
                        "function 'time.parts' expects 1 or 2 arguments but got {}",
                        args.len()
                    ),
                    span,
                )),
            },
            "weekday" => match args.len() {
                1 => {
                    expect_dynamic_object_arg("time.weekday", &actuals[0], args[0].span)?;
                    Ok(Type::Int)
                }
                2 => {
                    expect_dynamic_object_arg("time.weekday", &actuals[0], args[0].span)?;
                    expect_type_arg(&actuals[1], &Type::String, args[1].span)?;
                    Ok(Type::Result(Box::new(Type::Int)))
                }
                _ => Err(KuError::runtime(
                    format!(
                        "function 'time.weekday' expects 1 or 2 arguments but got {}",
                        args.len()
                    ),
                    span,
                )),
            },
            "is_leap" => {
                expect_arg_count("time.is_leap", args.len(), 1, span)?;
                expect_type_arg(&actuals[0], &Type::Int, args[0].span)?;
                Ok(Type::Bool)
            }
            "days_in_month" => {
                expect_arg_count("time.days_in_month", args.len(), 2, span)?;
                expect_type_arg(&actuals[0], &Type::Int, args[0].span)?;
                expect_type_arg(&actuals[1], &Type::Int, args[1].span)?;
                Ok(Type::Result(Box::new(Type::Int)))
            }
            "sleep" => {
                expect_arg_count("time.sleep", args.len(), 1, span)?;
                if actuals[0] != Type::Int
                    && !matches!(actuals[0], Type::DynamicObject | Type::Object(_))
                {
                    return Err(type_error(args[0].span, &Type::Int, &actuals[0]));
                }
                Ok(Type::Result(Box::new(Type::Null)))
            }
            _ => Err(KuError::runtime(
                format!("unknown stdlib function 'time.{function}'"),
                span,
            )),
        }
    }

    fn check_method_receiver(
        &mut self,
        target: &Expr,
        checked_receiver: &mut Option<Type>,
    ) -> KuResult<Type> {
        if let Some(ty) = checked_receiver {
            return Ok(ty.clone());
        }
        let ty = self.check_expr(target)?;
        *checked_receiver = Some(ty.clone());
        Ok(ty)
    }

    fn check_std_method_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: Span,
        checked_receiver: &mut Option<Type>,
    ) -> KuResult<Option<Type>> {
        let ExprKind::Field { target, name } = &callee.kind else {
            return Ok(None);
        };
        if checked_receiver.is_none()
            && Self::plain_native_read_method(name, args)
            && (self.plain_native_object(target)
                || (name == "clone"
                    && matches!(target.kind, ExprKind::Variable(_))
                    && self.native_pattern_source(target)
                        == Some(native_rest::LiteralSource::Tree)))
        {
            *checked_receiver = Some(self.check_expr_with_field_receiver(target, None, true)?);
        }
        let target_type = self.check_method_receiver(target, checked_receiver)?;
        if matches!(name.as_str(), "as_int" | "as_str") && target_type != Type::KuValue {
            return Err(KuError::runtime(
                format!(
                    "{name}() is reserved for KuValue conversion; bind a callable field to a variable before calling it"
                ),
                span,
            ));
        }
        if name == "clone" {
            expect_arg_count("clone", args.len(), 0, span)?;
            if is_http_service_type(&target_type) {
                return Err(KuError::runtime(
                    "http service values cannot be cloned",
                    span,
                ));
            }
            if contains_task_type(&target_type) {
                return Err(KuError::runtime("task values cannot be cloned", span));
            }
            // `obj["key"]` erases its element type, so resolve the declared one —
            // otherwise the clone the index rule tells the user to add is itself
            // rejected, leaving no legal way to read an owned element.
            let target_type = match target_type {
                Type::Unknown => self
                    .static_index_element_type(target)
                    .unwrap_or(Type::Unknown),
                other => other,
            };
            // Native values own process-external resources (sockets, database
            // connections/results, pools, ...).  They are move-only: the native
            // backends deliberately have no meaningful clone operation.  Letting
            // this reach code generation used to turn otherwise valid Ku source
            // into an unconditional process exit at runtime.
            if self.type_contains_native_resource(&target_type) {
                return Err(KuError::runtime(
                    "native resource handles cannot be cloned",
                    span,
                ));
            }
            // Generic code can request an independent value for both owned
            // and Copy elements. Scalar specializations need no allocation.
            if self.is_owned_type(&target_type)
                || matches!(
                    target_type,
                    Type::Generic(_) | Type::Int | Type::Float | Type::Bool
                )
            {
                // Cloning reads the WHOLE value, so it must be fully live: a
                // partially-moved struct would clone an already-emptied field.
                if let PlaceClass::Movable(place) = self.classify_place(target) {
                    self.check_place_fully_live(&place, span)?;
                }
                return Ok(Some(target_type));
            }
            return Err(KuError::runtime(
                format!(
                    "clone() is only available on owned values, got {}",
                    type_name(&target_type)
                ),
                span,
            ));
        }
        let is_database_resource = matches!(
            &target_type,
            Type::Native(native)
                if native == metadata::PG_CLIENT
                    || native == metadata::PG_RESULT
                    || native == metadata::REDIS_CLIENT
                    || native == metadata::MYSQL_CLIENT
                    || native == metadata::MYSQL_RESULT
        );
        if is_database_resource && !matches!(self.classify_place(target), PlaceClass::Movable(_)) {
            return Err(KuError::runtime(
                "database client/result method receivers must be assigned to a binding before use",
                span,
            ));
        }
        if matches!(&target_type, Type::Native(native) if native == metadata::NET_CLIENT)
            && !matches!(self.classify_place(target), PlaceClass::Movable(_))
        {
            return Err(KuError::runtime(
                "net client method receivers must be assigned to a binding before use",
                span,
            ));
        }
        if matches!(&target_type, Type::Native(native) if native == metadata::BYTES)
            && !matches!(self.classify_place(target), PlaceClass::Movable(_))
        {
            return Err(KuError::runtime(
                "bytes method receivers must be assigned to a binding before use",
                span,
            ));
        }
        self.reject_effectful_args_on_captured_native_receiver(target, &target_type, args, span)?;
        if let Type::Array(element) = &target_type {
            // These APIs return a fresh element/array or pass an element by value,
            // so native lowering must clone the element. Move-only handles have no
            // valid clone operation; reject the source instead of reaching the
            // backend's defensive forbidden-clone trap.
            if matches!(
                name.as_str(),
                "first" | "last" | "try_get" | "push" | "concat"
            ) && self.type_contains_native_resource(element)
            {
                return Err(KuError::runtime(
                    format!("array.{name} cannot clone move-only native resource elements"),
                    span,
                ));
            }
        }
        if matches!(&target_type, Type::Native(native) if native == metadata::REDIS_CLIENT) {
            let Some(signature) = metadata::redis_client_method_signature(name) else {
                return Ok(None);
            };
            let mut method_args = Vec::with_capacity(args.len() + 1);
            method_args.push((**target).clone());
            method_args.extend(args.iter().cloned());
            return self
                .apply_stdlib_signature_with_receiver(
                    &signature,
                    &method_args,
                    span,
                    Some(&target_type),
                )
                .map(Some);
        }
        if let Type::Native(native) = &target_type {
            if native == metadata::BYTES {
                let Some(signature) = metadata::bytes_method_signature(name) else {
                    return Ok(None);
                };
                let mut method_args = Vec::with_capacity(args.len() + 1);
                method_args.push((**target).clone());
                method_args.extend(args.iter().cloned());
                return self
                    .apply_stdlib_signature_with_receiver(
                        &signature,
                        &method_args,
                        span,
                        Some(&target_type),
                    )
                    .map(Some);
            }
            if native == metadata::NET_CLIENT {
                let Some(signature) = metadata::net_client_method_signature(name) else {
                    return Ok(None);
                };
                let mut method_args = Vec::with_capacity(args.len() + 1);
                method_args.push((**target).clone());
                method_args.extend(args.iter().cloned());
                return self
                    .apply_stdlib_signature_with_receiver(
                        &signature,
                        &method_args,
                        span,
                        Some(&target_type),
                    )
                    .map(Some);
            }
            if native == metadata::MYSQL_CLIENT || native == metadata::MYSQL_RESULT {
                let Some(signature) = metadata::mysql_method_signature(native, name) else {
                    return Ok(None);
                };
                let mut method_args = Vec::with_capacity(args.len() + 1);
                method_args.push((**target).clone());
                method_args.extend(args.iter().cloned());
                return self
                    .apply_stdlib_signature_with_receiver(
                        &signature,
                        &method_args,
                        span,
                        Some(&target_type),
                    )
                    .map(Some);
            }
        }
        if let Type::Task(value) = target_type {
            let _ = value;
            return match name.as_str() {
                "status" => {
                    expect_arg_count("task.status", args.len(), 0, span)?;
                    Err(KuError::runtime(
                        "task handles can only be awaited; status() is not part of Ku's user task API",
                        span,
                    ))
                }
                "cancel" => {
                    expect_arg_count("task.cancel", args.len(), 0, span)?;
                    Err(KuError::runtime(
                        "task handles can only be awaited; cancel() is not part of Ku's user task API",
                        span,
                    ))
                }
                "await_timeout" => {
                    expect_arg_count("task.await_timeout", args.len(), 1, span)?;
                    let timeout = self.check_expr(&args[0])?;
                    if timeout != Type::Int {
                        return Err(type_error(args[0].span, &Type::Int, &timeout));
                    }
                    Err(KuError::runtime(
                        "task handles can only be awaited; await_timeout() is not part of Ku's user task API",
                        span,
                    ))
                }
                _ => Ok(None),
            };
        }
        let module = match &target_type {
            Type::String => "string",
            Type::Array(_) if name != "map" => "array",
            Type::Object(_) | Type::StringMap | Type::DynamicObject if name == "get_or" => "object",
            Type::KuValue if matches!(name.as_str(), "as_int" | "as_str" | "take") => "kuvalue",
            Type::Native(native)
                if native == metadata::PG_CLIENT
                    && matches!(name.as_str(), "query" | "query_one_typed" | "close") =>
            {
                "pg_client"
            }
            Type::Native(native)
                if native == metadata::PG_RESULT
                    && matches!(
                        name.as_str(),
                        "rows" | "cols" | "value" | "value_int" | "value_bool" | "is_null"
                    ) =>
            {
                "pg_result"
            }
            _ => return Ok(None),
        };
        let Some(signature) = metadata::dotted_signature(module, name) else {
            return Ok(None);
        };
        let mut method_args = Vec::with_capacity(args.len() + 1);
        method_args.push((**target).clone());
        method_args.extend(args.iter().cloned());
        self.apply_stdlib_signature_with_receiver(
            &signature,
            &method_args,
            span,
            Some(&target_type),
        )
        .map(Some)
    }

    fn apply_stdlib_signature(
        &mut self,
        signature: &Signature,
        args: &[Expr],
        span: Span,
    ) -> KuResult<Type> {
        self.apply_stdlib_signature_with_receiver(signature, args, span, None)
    }

    fn apply_stdlib_signature_with_receiver(
        &mut self,
        signature: &Signature,
        args: &[Expr],
        span: Span,
        checked_receiver: Option<&Type>,
    ) -> KuResult<Type> {
        // CLI inputs belong to the synchronous entry thread, not a Task worker.
        // Check the resolved intrinsic, leaving ordinary user methods untouched.
        if matches!(signature.name.as_str(), "cli.args" | "cli.env")
            && (self.async_depth != 0 || self.readonly_capture.is_some())
        {
            return Err(KuError::runtime(
                format!(
                    "{} requires synchronous CLI setup; read it before starting a Task or HTTP handler and pass the required values explicitly",
                    signature.name
                ),
                span,
            ));
        }
        if !metadata::supports_borrowed_call(&signature.name) {
            for (index, (arg, mode)) in args
                .iter()
                .zip(metadata::argument_modes(&signature.name, args.len()))
                .enumerate()
            {
                if mode == ParamMode::View && self.borrowed_expr_root(arg).is_some() {
                    let ty = match checked_receiver.filter(|_| index == 0) {
                        Some(ty) => ty.clone(),
                        None => self.check_expr(arg)?,
                    };
                    if self.is_owned_type(&ty) || matches!(ty, Type::Generic(_) | Type::Unknown) {
                        return Err(KuError::runtime(
                            format!(
                                "borrowed operation is not supported: {}; clone the argument first",
                                signature.name
                            ),
                            arg.span,
                        ));
                    }
                }
            }
        }
        // Only migrated APIs establish call-scoped loans. Other stdlib paths
        // retain their existing snapshot/evaluation semantics (notably push).
        if metadata::supports_borrowed_call(&signature.name) {
            self.check_argument_modes_conflicts(
                args,
                &metadata::argument_modes(&signature.name, args.len()),
                span,
            )?;
        }
        if matches!(
            signature.name.as_str(),
            "http.client" | "http.service" | "http.server"
        ) {
            return self.apply_http_config_constructor_signature(&signature.name, args, span);
        }
        if signature.name == "http.request" {
            expect_arg_count("http.request", args.len(), 1, span)?;
            let config_type = self.check_expr(&args[0])?;
            if !matches!(
                config_type,
                Type::Object(_) | Type::StringMap | Type::DynamicObject
            ) {
                return Err(type_error(args[0].span, &Type::DynamicObject, &config_type));
            }
            validate_http_config_fields(&config_type, &HTTP_REQUEST_CONFIG_FIELDS, args[0].span)?;
            return Ok(Type::Result(Box::new(http_response_type())));
        }
        if signature.name == "redis.client" {
            return self.apply_redis_client_constructor_signature(args, span);
        }
        if signature.name == "net.client" {
            return self.apply_net_client_constructor_signature(args, span);
        }
        if signature.name == "mysql.client" {
            return self.apply_mysql_client_constructor_signature(args, span);
        }
        if signature.name == "pg.client" {
            return self.apply_pg_client_signature(args, span);
        }
        if signature.name == "pg_client.query_one_typed" {
            return self.apply_pg_client_query_one_typed_signature(args, span, checked_receiver);
        }
        if signature.name == "pg_client.query" {
            return self.apply_pg_client_query_signature(args, span, checked_receiver);
        }
        if matches!(
            signature.name.as_str(),
            "http.text"
                | "http.html"
                | "http.json"
                | "http.empty"
                | "http.redirect"
                | "http.statusText"
        ) {
            return self.apply_http_response_helper_signature(&signature.name, args, span);
        }
        if signature.name == "object.get_or" {
            return self.apply_object_get_or_signature(args, span, checked_receiver);
        }
        expect_arg_count(&signature.name, args.len(), signature.args.len(), span)?;
        let actuals = args
            .iter()
            .zip(&signature.arg_modes)
            .enumerate()
            .map(
                |(index, (arg, mode))| match checked_receiver.filter(|_| index == 0) {
                    Some(ty) => self.check_checked_arg_mode(arg, ty.clone(), *mode),
                    None => self.check_arg_mode(arg, None, *mode),
                },
            )
            .collect::<KuResult<Vec<_>>>()?;
        if let Some(receiver_type) = actuals.first() {
            self.reject_effectful_args_on_captured_native_receiver(
                &args[0],
                receiver_type,
                &args[1..],
                span,
            )?;
        }
        for (index, rule) in signature.args.iter().enumerate() {
            self.check_stdlib_arg(rule, index, args, &actuals)?;
        }
        Self::stdlib_pattern_to_type(&signature.returns, &actuals, span)
    }

    fn check_stdlib_arg(
        &self,
        rule: &ArgRule,
        index: usize,
        args: &[Expr],
        actuals: &[Type],
    ) -> KuResult<()> {
        match rule {
            ArgRule::Is(pattern) => {
                if Self::type_matches_pattern(&actuals[index], pattern) {
                    Ok(())
                } else {
                    Err(type_error(
                        args[index].span,
                        &Self::pattern_expected_type(pattern),
                        &actuals[index],
                    ))
                }
            }
            ArgRule::MatchesArrayElement { array_arg } => {
                let Type::Array(element) = &actuals[*array_arg] else {
                    return Err(type_error(
                        args[*array_arg].span,
                        &Type::Array(Box::new(Type::Unknown)),
                        &actuals[*array_arg],
                    ));
                };
                if type_matches(element, &actuals[index]) {
                    Ok(())
                } else {
                    Err(type_error(args[index].span, element, &actuals[index]))
                }
            }
            ArgRule::MatchesArrayArg { array_arg } => match (&actuals[*array_arg], &actuals[index])
            {
                (Type::Array(left), Type::Array(right)) if type_matches(left, right) => Ok(()),
                (Type::Array(_), Type::Array(_)) => Err(type_error(
                    args[index].span,
                    &actuals[*array_arg],
                    &actuals[index],
                )),
                _ => Err(type_error(
                    args[index].span,
                    &Type::Array(Box::new(Type::Unknown)),
                    &actuals[index],
                )),
            },
        }
    }

    fn apply_http_response_helper_signature(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
    ) -> KuResult<Type> {
        match name {
            "http.text" | "http.html" => {
                if args.len() == 1 {
                    let body = self.consume_expr(&args[0])?;
                    if body == Type::String {
                        Ok(http_response_type())
                    } else {
                        Err(type_error(args[0].span, &Type::String, &body))
                    }
                } else if args.len() == 2 {
                    self.check_http_status_arg(&args[0])?;
                    let body = self.consume_expr(&args[1])?;
                    if body == Type::String {
                        Ok(http_response_type())
                    } else {
                        Err(type_error(args[1].span, &Type::String, &body))
                    }
                } else {
                    Err(KuError::runtime(
                        format!("{name} expects 1 or 2 arguments but got {}", args.len()),
                        span,
                    ))
                }
            }
            "http.json" => {
                if args.len() == 1 {
                    self.consume_expr(&args[0])?;
                    Ok(http_response_type())
                } else if args.len() == 2 {
                    self.check_http_status_arg(&args[0])?;
                    self.consume_expr(&args[1])?;
                    Ok(http_response_type())
                } else {
                    Err(KuError::runtime(
                        format!("{name} expects 1 or 2 arguments but got {}", args.len()),
                        span,
                    ))
                }
            }
            "http.empty" => {
                if args.len() > 1 {
                    return Err(KuError::runtime(
                        format!("{name} expects 0 or 1 arguments but got {}", args.len()),
                        span,
                    ));
                }
                if let Some(status) = args.first() {
                    self.check_http_status_arg(status)?;
                }
                Ok(http_response_type())
            }
            "http.redirect" => {
                if args.len() == 1 {
                    let location = self.consume_expr(&args[0])?;
                    if location == Type::String {
                        Ok(http_response_type())
                    } else {
                        Err(type_error(args[0].span, &Type::String, &location))
                    }
                } else if args.len() == 2 {
                    self.check_http_status_arg(&args[0])?;
                    let location = self.consume_expr(&args[1])?;
                    if location == Type::String {
                        Ok(http_response_type())
                    } else {
                        Err(type_error(args[1].span, &Type::String, &location))
                    }
                } else {
                    Err(KuError::runtime(
                        format!("{name} expects 1 or 2 arguments but got {}", args.len()),
                        span,
                    ))
                }
            }
            "http.statusText" => {
                expect_arg_count(name, args.len(), 1, span)?;
                self.check_http_status_arg(&args[0])?;
                Ok(Type::String)
            }
            _ => Err(KuError::runtime("invalid http helper signature", span)),
        }
    }

    fn apply_object_get_or_signature(
        &mut self,
        args: &[Expr],
        span: Span,
        checked_receiver: Option<&Type>,
    ) -> KuResult<Type> {
        expect_arg_count("object.get_or", args.len(), 3, span)?;
        let object_type = match checked_receiver {
            Some(ty) => ty.clone(),
            None => self.check_expr(&args[0])?,
        };
        let key_type = self.check_expr(&args[1])?;
        if !type_matches(&Type::String, &key_type) {
            return Err(type_error(args[1].span, &Type::String, &key_type));
        }
        // The default is stored into the returned value, so it is consumed.
        let default_type = self.consume_expr(&args[2])?;
        match object_type {
            // get_or on a dynamic object yields a KuValue (first-class tagged
            // value); a StringMap is homogeneous str.
            Type::Object(_) | Type::DynamicObject | Type::Unknown => Ok(Type::KuValue),
            Type::StringMap => Ok(union_or_single(vec![Type::String, default_type])),
            actual => Err(type_error(args[0].span, &Type::DynamicObject, &actual)),
        }
    }

    fn check_http_status_arg(&mut self, expr: &Expr) -> KuResult<()> {
        let actual = self.check_expr(expr)?;
        if actual == Type::Int || actual == Type::Unknown {
            Ok(())
        } else {
            Err(type_error(expr.span, &Type::Int, &actual))
        }
    }

    fn type_matches_pattern(actual: &Type, pattern: &TypePattern) -> bool {
        if let Type::Union(types) = actual {
            return types
                .iter()
                .all(|actual| Self::type_matches_pattern(actual, pattern));
        }
        match pattern {
            TypePattern::Int => actual == &Type::Int,
            TypePattern::Float => actual == &Type::Float,
            TypePattern::Bool => actual == &Type::Bool,
            TypePattern::String => actual == &Type::String,
            TypePattern::Null => actual == &Type::Null,
            TypePattern::Unknown | TypePattern::Any => true,
            TypePattern::KuValue => actual == &Type::KuValue,
            TypePattern::ArrayAny => matches!(actual, Type::Array(_)),
            TypePattern::ObjectAny => matches!(
                actual,
                Type::Object(_) | Type::StringMap | Type::DynamicObject
            ),
            TypePattern::ObjectFields(fields) => match actual {
                Type::Object(actual_fields) => fields.iter().all(|(name, pattern)| {
                    actual_fields
                        .get(name)
                        .is_some_and(|actual| Self::type_matches_pattern(actual, pattern))
                }),
                _ => false,
            },
            TypePattern::StringOrStringArray => {
                actual == &Type::String || actual == &Type::Array(Box::new(Type::String))
            }
            TypePattern::ArrayOf(inner) => match actual {
                Type::Array(element) if **element == Type::Unknown => true,
                Type::Array(element) => Self::type_matches_pattern(element, inner),
                _ => false,
            },
            TypePattern::Native(name) => matches!(actual, Type::Native(n) if n == name),
            TypePattern::ArrayElementOfArg(_)
            | TypePattern::NullableOf(_)
            | TypePattern::ResultOf(_)
            | TypePattern::SameAsArg(_) => true,
        }
    }

    fn pattern_expected_type(pattern: &TypePattern) -> Type {
        match pattern {
            TypePattern::Int => Type::Int,
            TypePattern::Float => Type::Float,
            TypePattern::Bool => Type::Bool,
            TypePattern::String => Type::String,
            TypePattern::Null => Type::Null,
            TypePattern::ArrayAny => Type::Array(Box::new(Type::Unknown)),
            TypePattern::ObjectAny => Type::DynamicObject,
            TypePattern::ObjectFields(fields) => Type::Object(
                fields
                    .iter()
                    .map(|(name, pattern)| (name.clone(), Self::pattern_expected_type(pattern)))
                    .collect(),
            ),
            TypePattern::ArrayOf(inner) => {
                Type::Array(Box::new(Self::pattern_expected_type(inner)))
            }
            TypePattern::StringOrStringArray => Type::String,
            TypePattern::KuValue => Type::KuValue,
            TypePattern::Native(name) => Type::Native(name.to_string()),
            TypePattern::Unknown
            | TypePattern::Any
            | TypePattern::ArrayElementOfArg(_)
            | TypePattern::NullableOf(_)
            | TypePattern::ResultOf(_)
            | TypePattern::SameAsArg(_) => Type::Unknown,
        }
    }

    fn stdlib_pattern_to_type(
        pattern: &TypePattern,
        actuals: &[Type],
        span: Span,
    ) -> KuResult<Type> {
        match pattern {
            TypePattern::Int => Ok(Type::Int),
            TypePattern::Float => Ok(Type::Float),
            TypePattern::Bool => Ok(Type::Bool),
            TypePattern::String => Ok(Type::String),
            TypePattern::Null => Ok(Type::Null),
            TypePattern::KuValue => Ok(Type::KuValue),
            TypePattern::Native(name) => Ok(Type::Native(name.to_string())),
            TypePattern::Unknown | TypePattern::Any => Ok(Type::Unknown),
            TypePattern::ArrayAny => Ok(Type::Array(Box::new(Type::Unknown))),
            TypePattern::ObjectAny => Ok(Type::DynamicObject),
            TypePattern::ObjectFields(fields) => Ok(Type::Object(
                fields
                    .iter()
                    .map(|(name, pattern)| {
                        Ok((
                            name.clone(),
                            Self::stdlib_pattern_to_type(pattern, actuals, span)?,
                        ))
                    })
                    .collect::<KuResult<HashMap<_, _>>>()?,
            )),
            TypePattern::ArrayOf(inner) => Ok(Type::Array(Box::new(Self::stdlib_pattern_to_type(
                inner, actuals, span,
            )?))),
            TypePattern::StringOrStringArray => Ok(Type::String),
            TypePattern::ArrayElementOfArg(index) => match actuals.get(*index) {
                Some(Type::Array(element)) => Ok(*element.clone()),
                Some(actual) => Err(type_error(
                    span,
                    &Type::Array(Box::new(Type::Unknown)),
                    actual,
                )),
                None => Err(KuError::runtime("invalid stdlib signature", span)),
            },
            TypePattern::ResultOf(inner) => Ok(Type::Result(Box::new(
                Self::stdlib_pattern_to_type(inner, actuals, span)?,
            ))),
            TypePattern::NullableOf(inner) => Ok(nullable::make_nullable(
                Self::stdlib_pattern_to_type(inner, actuals, span)?,
            )),
            TypePattern::SameAsArg(index) => actuals
                .get(*index)
                .cloned()
                .ok_or_else(|| KuError::runtime("invalid stdlib signature", span)),
        }
    }

    fn check_array_map_call(
        &mut self,
        callee: &Expr,
        args: &[Expr],
        span: Span,
        checked_receiver: &mut Option<Type>,
    ) -> KuResult<Option<Type>> {
        let ExprKind::Field { target, name } = &callee.kind else {
            return Ok(None);
        };
        if name != "map" {
            return Ok(None);
        }
        let Type::Array(element) = self.check_method_receiver(target, checked_receiver)? else {
            return Ok(None);
        };
        if self.borrowed_expr_root(target).is_some() {
            return Err(KuError::runtime(
                "borrowed operation is not supported: array.map; clone the array first",
                target.span,
            ));
        }
        expect_arg_count("array.map", args.len(), 1, span)?;
        if self.type_contains_native_resource(&element) {
            return Err(KuError::runtime(
                "array.map cannot clone move-only native resource elements",
                span,
            ));
        }
        // The mapper is called with one element, so an unannotated closure
        // parameter is filled from the array's element type (the HOF context).
        let expected_mapper = Type::FunctionValue {
            params: vec![FunctionValueParam {
                name: "arg0".to_string(),
                mode: ParamMode::Owned,
                ty: Some((*element).clone()),
            }],
            return_type: None,
            body: Vec::new(),
            body_id: None,
            is_async: false,
        };
        let mapper_type = self.check_expr_expecting(&args[0], Some(&expected_mapper))?;
        let Type::FunctionValue {
            params,
            return_type,
            body,
            body_id,
            ..
        } = mapper_type
        else {
            return Err(KuError::runtime(
                format!(
                    "type error: array.map expects function but got {}",
                    type_name(&mapper_type)
                ),
                args[0].span,
            ));
        };
        let mapped = self.check_function_value_call_with_types(
            FunctionValueBodyRef {
                params: &params,
                return_type: return_type.as_deref(),
                body: &body,
                body_id,
            },
            &[*element],
            span,
        )?;
        Ok(Some(Type::Array(Box::new(mapped))))
    }

    /// A captured binding is backed by a shared cell. Evaluating a callback
    /// argument can replace that cell after the receiver expression has been
    /// selected but before the native call executes. Copying the raw owning
    /// pointer is not a snapshot, and cloning it would duplicate ownership, so
    /// conservatively reject effectful arguments on captured move-only native
    /// receivers. Pure literals/paths remain valid.
    fn reject_effectful_args_on_captured_native_receiver(
        &self,
        target: &Expr,
        target_type: &Type,
        args: &[Expr],
        span: Span,
    ) -> KuResult<()> {
        if !matches!(target_type, Type::Native(name) if name != metadata::BYTES)
            || !args.iter().any(|arg| !is_pure_append_argument(arg, ""))
        {
            return Ok(());
        }
        let PlaceClass::Movable(place) = self.classify_place(target) else {
            return Ok(());
        };
        let captured = self
            .scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(&place.root))
            .is_some_and(|binding| binding.captured);
        if !captured {
            return Ok(());
        }
        Err(KuError::runtime(
            format!(
                "cannot call a move-only native receiver rooted at '{}' with an effectful argument after that binding was captured; evaluate the argument into a local first",
                place.root
            ),
            span,
        ))
    }

    fn check_function_value_call(
        &mut self,
        function: FunctionValueBodyRef<'_>,
        args: &[Expr],
        span: Span,
        name: Option<&str>,
        callee: Option<&Expr>,
    ) -> KuResult<(Type, Vec<Type>, Vec<ClosureProvenance>)> {
        if function.params.len() != args.len() {
            let subject = name
                .map(|name| format!("function value '{name}'"))
                .unwrap_or_else(|| "function value".to_string());
            return Err(KuError::runtime(
                format!(
                    "{subject} expects {} arguments but got {}",
                    function.params.len(),
                    args.len()
                ),
                span,
            ));
        }
        self.check_call_borrow_conflicts(args, function.params, span, callee)?;
        let mut actual_arg_types = Vec::with_capacity(args.len());
        let mut argument_provenance = Vec::with_capacity(args.len());
        for (arg, param) in args.iter().zip(function.params) {
            actual_arg_types.push(self.check_arg_mode(arg, param.ty.as_ref(), param.mode)?);
            // Snapshot each evaluated value in order, not all bindings before
            // the first argument or after the last one's possible writes.
            argument_provenance.push(self.expression_closure_provenance(arg));
        }
        let mut arg_types = Vec::new();
        for (index, ((param, actual), arg)) in function
            .params
            .iter()
            .zip(actual_arg_types.iter())
            .zip(args.iter())
            .enumerate()
        {
            if let Some(expected) = &param.ty {
                if !type_matches(expected, actual) {
                    return Err(argument_type_error(
                        arg,
                        expected,
                        actual,
                        name.unwrap_or("function value"),
                        index,
                        &param.name,
                        None,
                    ));
                }
                if self.readonly_capture.is_some() && matches!(actual, Type::FunctionValue { .. }) {
                    // Preserve the concrete body through a typed higher-order
                    // parameter so the handler audit can follow the call instead
                    // of seeing only the annotation's empty signature body.
                    arg_types.push(actual.clone());
                } else {
                    arg_types.push(expected.clone());
                }
            } else {
                arg_types.push(actual.clone());
            }
        }
        let returns = self.check_function_value_call_with_types(function, &arg_types, span)?;
        Ok((returns, actual_arg_types, argument_provenance))
    }

    fn check_function_value_call_with_types(
        &mut self,
        function: FunctionValueBodyRef<'_>,
        arg_types: &[Type],
        span: Span,
    ) -> KuResult<Type> {
        self.check_function_value_call_with_types_inner(function, arg_types, span, None)
    }

    fn check_function_value_call_with_types_readonly_captures(
        &mut self,
        function: FunctionValueBodyRef<'_>,
        arg_types: &[Type],
        span: Span,
    ) -> KuResult<Type> {
        self.check_function_value_call_with_types_inner(
            function,
            arg_types,
            span,
            Some("http handler"),
        )
    }

    fn check_function_value_call_with_types_inner(
        &mut self,
        function: FunctionValueBodyRef<'_>,
        arg_types: &[Type],
        span: Span,
        readonly_capture_owner: Option<&'static str>,
    ) -> KuResult<Type> {
        if function.params.len() != arg_types.len() {
            return Err(KuError::runtime(
                format!(
                    "function value expects {} arguments but got {}",
                    function.params.len(),
                    arg_types.len()
                ),
                span,
            ));
        }
        for (param, actual) in function.params.iter().zip(arg_types.iter()) {
            if let Some(expected) = &param.ty {
                if !type_matches(expected, actual) {
                    return Err(type_error(span, expected, actual));
                }
            }
        }
        if let Some(owner) = readonly_capture_owner {
            self.check_function_value_body_readonly_captures(function, arg_types, span, owner)
        } else {
            // An annotated FunctionValue is normally already checked. When a
            // read-only handler/task audit is active, its body must still be
            // traversed because it may mutate bindings captured outside the
            // outer execution boundary.
            if self.readonly_capture.is_none() {
                if let Some(return_type) = function.return_type {
                    return Ok(return_type.clone());
                }
            }
            self.check_function_value_body(
                function.params,
                function.return_type,
                function.body,
                function.body_id,
                arg_types,
                span,
            )
        }
    }

    fn check_function_value_body(
        &mut self,
        params: &[FunctionValueParam],
        return_type: Option<&Type>,
        body: &[Stmt],
        body_id: Option<FunctionBodyId>,
        arg_types: &[Type],
        span: Span,
    ) -> KuResult<Type> {
        self.check_function_value_body_impl(
            FunctionValueBodyRef {
                params,
                return_type,
                body,
                body_id,
            },
            arg_types,
            span,
            false,
        )
    }

    // A top-level declaration has no lexical caller. A handler audit replays
    // it with concrete parameter types, but must not turn its local assignments
    // into writes to a same-named caller binding. Preserve the scope depth for
    // capture boundaries. Higher-order arguments still need the original
    // binding identities for transitive capture and mutation checks.
    fn with_http_lexical_scope<T>(
        &mut self,
        id: Option<FunctionBodyId>,
        args: &[Type],
        audit: impl FnOnce(&mut Self) -> KuResult<T>,
    ) -> KuResult<T> {
        if self
            .readonly_capture
            .is_some_and(|c| c.owner != "http handler")
            || !id.is_some_and(|id| self.functions.values().any(|f| f.body_id == id))
            || args
                .iter()
                .any(|ty| self.type_may_contain_function_value(ty))
        {
            return audit(self);
        }
        let depth = self.scopes.len();
        let saved = std::mem::replace(&mut self.scopes, vec![HashMap::new(); depth]);
        let result = audit(self);
        self.scopes = saved;
        result
    }

    fn check_function_value_body_impl(
        &mut self,
        function: FunctionValueBodyRef<'_>,
        arg_types: &[Type],
        span: Span,
        infer_anonymous_nullable: bool,
    ) -> KuResult<Type> {
        let FunctionValueBodyRef {
            params,
            return_type,
            body,
            body_id,
        } = function;
        let guard_inference = return_type.is_none();
        if guard_inference {
            let Some(body_id) = body_id else {
                return Ok(Type::Unknown);
            };
            if self.function_value_inference_stack.contains(&body_id) {
                return Ok(Type::Unknown);
            }
        }
        let readonly_body_key = if let Some(capture) = self.readonly_capture {
            if capture.owner == "http handler" && (body.is_empty() || body_id.is_none()) {
                return Err(KuError::runtime(
                    "http handler cannot prove a captured function value is read-only because its body is unavailable",
                    span,
                ));
            }
            if let Some(body_id) = body_id {
                if self.readonly_function_body_stack.contains(&body_id) {
                    return Ok(return_type.cloned().unwrap_or(Type::Unknown));
                }
                Some(body_id)
            } else {
                None
            }
        } else {
            None
        };
        // Re-auditing a captured helper must not resolve its lexical captures
        // through same-named locals introduced by the HTTP caller.
        let replay_scope = if self
            .readonly_capture
            .is_some_and(|capture| capture.owner == "http handler")
        {
            self.http_capture_replay_scope(body_id, span)?
        } else {
            None
        };
        if let Some(body_id) = readonly_body_key {
            self.readonly_function_body_stack.push(body_id);
        }
        let inference_body_key = guard_inference.then_some(body_id).flatten();
        if let Some(body_id) = inference_body_key {
            self.function_value_inference_stack.push(body_id);
        }
        let saved_return = self.current_return.clone();
        let saved_anonymous_return = std::mem::replace(
            &mut self.anonymous_return_evidence,
            infer_anonymous_nullable.then(AnonymousReturnEvidence::default),
        );
        let saved_loop_depth = self.loop_depth;
        let saved_recoverable_depth = self.recoverable_depth;
        // A closure executes later; its return/fail/? edges do not enter a try
        // surrounding the closure literal's creation.
        let saved_try_exit_collectors = std::mem::take(&mut self.try_exit_collectors);
        let saved_nullable_facts = self.nullable_facts();
        self.clear_nullable_facts();
        self.current_return = return_type.cloned().unwrap_or(Type::Unknown);
        self.loop_depth = 0;
        self.recoverable_depth = 0;
        let replayed_captures = replay_scope.is_some();
        if let Some(scope) = replay_scope {
            self.scopes.push(scope);
        }
        self.push_scope();
        // Stage 6c-str: everything defined at or above this scope index is local to
        // the closure body; anything below it is captured from an enclosing scope
        // and may not be moved out (E0904).
        self.closure_capture_boundaries.push(self.scopes.len() - 1);

        let result = (|| -> KuResult<Type> {
            for (param, ty) in params.iter().zip(arg_types.iter()) {
                self.define(param.name.clone(), ty.clone(), false, span)?;
                self.set_parameter_mode(&param.name, param.mode);
            }

            let mut inferred_return = Type::Null;
            let mut reachable = true;
            for stmt in body {
                if let Some(return_type) =
                    self.check_stmt_and_infer_return_on_path(stmt, reachable)?
                {
                    inferred_return = merge_return_types(&inferred_return, &return_type, span)?;
                }
                if let Some(evidence) = &self.anonymous_return_evidence {
                    reachable &= evidence.stmt_falls_through(stmt);
                }
            }
            if let Some(expected) = return_type {
                if expected != &Type::Void
                    && !block_may_return(body, matches!(expected, Type::Result(_)))
                {
                    return Err(KuError::runtime(
                        format!("function value must return {}", type_name(expected)),
                        span,
                    ));
                }
                if inferred_return != Type::Null && !type_matches(expected, &inferred_return) {
                    return Err(type_error(span, expected, &inferred_return));
                }
            }
            Ok(self
                .anonymous_return_evidence
                .take()
                .and_then(|evidence| evidence.nullable_type(reachable))
                .or_else(|| {
                    return_type
                        .filter(|ty| has_scalar_nullable_payload(ty))
                        .cloned()
                })
                .unwrap_or(inferred_return))
        })();

        // Every enclosing binding this closure reads is boxed into a shared cell
        // that the closure loads from on each call. Moving such a binding in the
        // outer scope empties the cell (the backend moves out of `(cell)->value`),
        // so mark them and let `record_move` require an explicit clone instead.
        if let Some(&boundary) = self.closure_capture_boundaries.last() {
            let lexical_capture_ids = self
                .readonly_capture
                .filter(|capture| capture.owner == "http handler")
                .and(body_id)
                .and_then(|body_id| self.function_body_outer_bindings.get(&body_id))
                .map(|bindings| bindings.values().copied().collect::<HashSet<_>>());
            if let Some(captured_ids) = lexical_capture_ids {
                // Mark both a replay copy and its original binding, but not a
                // caller-local homonym or a same-named function parameter.
                for scope in self.scopes[..boundary].iter_mut() {
                    for var in scope.values_mut() {
                        if captured_ids.contains(&var.binding_id) {
                            var.captured = true;
                            if let Some(facts) = &mut self.native_field_facts {
                                facts.invalidate_object_binding(var.binding_id);
                            }
                        }
                    }
                }
            } else {
                // Every formal is bound before the first body statement. Even
                // without a replay map, a use of that spelling cannot capture
                // the caller's binding. Keep other potential captures live.
                let captured: Vec<String> = self.scopes[..boundary]
                    .iter()
                    .flat_map(|scope| scope.keys().cloned())
                    .filter(|name| params.iter().all(|param| &param.name != name))
                    .filter(|name| function_body_uses_name(body, name))
                    .collect();
                for scope in self.scopes[..boundary].iter_mut() {
                    for name in &captured {
                        if let Some(var) = scope.get_mut(name) {
                            var.captured = true;
                            if let Some(facts) = &mut self.native_field_facts {
                                facts.invalidate_object_binding(var.binding_id);
                            }
                        }
                    }
                }
            }
        }
        self.closure_capture_boundaries.pop();
        self.pop_scope();
        if replayed_captures {
            self.pop_scope();
        }
        self.current_return = saved_return;
        self.anonymous_return_evidence = saved_anonymous_return;
        self.loop_depth = saved_loop_depth;
        self.recoverable_depth = saved_recoverable_depth;
        self.try_exit_collectors = saved_try_exit_collectors;
        self.restore_nullable_facts(&saved_nullable_facts);
        if inference_body_key.is_some() {
            self.function_value_inference_stack.pop();
        }
        if let Some(expected_key) = readonly_body_key {
            let popped = self.readonly_function_body_stack.pop();
            debug_assert_eq!(popped, Some(expected_key));
        }
        result
    }

    /// Reuse the creation-time capture identities used by effect summaries.
    /// Only shadowed captures need an overlay; parameters and body locals are
    /// defined in the function scope above it and retain ordinary shadowing.
    /// A stale/missing lexical identity is not permission to use a homonym.
    fn http_capture_replay_scope(
        &self,
        body_id: Option<FunctionBodyId>,
        span: Span,
    ) -> KuResult<Option<HashMap<String, VarType>>> {
        let Some(captures) =
            body_id.and_then(|body_id| self.function_body_outer_bindings.get(&body_id))
        else {
            return Ok(None);
        };
        let mut names = captures.keys().collect::<Vec<_>>();
        names.sort();
        let mut replay = HashMap::new();
        for name in names {
            let binding_id = captures[name];
            let visible = self.scopes.iter().rev().find_map(|scope| scope.get(name));
            if visible.is_some_and(|binding| binding.binding_id == binding_id) {
                continue;
            }
            let binding = self.binding_by_id(binding_id).ok_or_else(|| {
                KuError::runtime(
                    format!(
                        "http handler cannot prove captured variable '{name}' is read-only because its lexical binding is unavailable"
                    ),
                    span,
                )
            })?;
            replay.insert(name.clone(), binding.clone());
        }
        Ok((!replay.is_empty()).then_some(replay))
    }

    fn check_function_value_body_readonly_captures(
        &mut self,
        function: FunctionValueBodyRef<'_>,
        arg_types: &[Type],
        span: Span,
        owner: &'static str,
    ) -> KuResult<Type> {
        let saved_capture = self.readonly_capture;
        let effective_capture = saved_capture.unwrap_or(ReadonlyCapture {
            // This is the index of the function scope pushed below. If a
            // boundary already exists, keep it so nested bodies inherit the
            // outermost handler/task execution boundary.
            boundary: self.scopes.len(),
            owner,
        });
        if effective_capture.owner == "http handler"
            && (function.body.is_empty() || function.body_id.is_none())
        {
            return Err(KuError::runtime(
                "http handler cannot prove a function value is read-only because its body is unavailable",
                span,
            ));
        }
        if let Some(body_id) = function.body_id {
            if self.readonly_function_body_stack.contains(&body_id) {
                return Ok(function.return_type.cloned().unwrap_or(Type::Unknown));
            }
        }
        let replay_scope = if effective_capture.owner == "http handler" {
            self.http_capture_replay_scope(function.body_id, span)?
        } else {
            None
        };
        if let Some(body_id) = function.body_id {
            self.readonly_function_body_stack.push(body_id);
        }
        let replayed_captures = replay_scope.is_some();
        if let Some(scope) = replay_scope {
            self.scopes.push(scope);
        }
        self.push_scope();
        self.readonly_capture = Some(effective_capture);
        let saved_return = self.current_return.clone();
        let saved_anonymous_return = self.anonymous_return_evidence.take();
        let saved_loop_depth = self.loop_depth;
        let saved_recoverable_depth = self.recoverable_depth;
        // Handler/async bodies are separate executions too; do not report their
        // abrupt exits to a try active where the function value is checked.
        let saved_try_exit_collectors = std::mem::take(&mut self.try_exit_collectors);
        let saved_nullable_facts = self.nullable_facts();
        self.clear_nullable_facts();
        self.current_return = function.return_type.cloned().unwrap_or(Type::Unknown);
        self.loop_depth = 0;
        self.recoverable_depth = 0;

        let result = (|| -> KuResult<Type> {
            for (param, ty) in function.params.iter().zip(arg_types.iter()) {
                self.define(param.name.clone(), ty.clone(), false, span)?;
                self.set_parameter_mode(&param.name, param.mode);
                // An HTTP handler's request is a native struct in the IR, so its
                // fields are movable individually -- `http.text(req.body)` is the
                // idiomatic handler body. Keying on `owner` keeps a user object of
                // the same shape (passed to an async task) out of this.
                if owner == "http handler" && *ty == http_request_type() {
                    if let Some(scope) = self.scopes.last_mut() {
                        if let Some(var) = scope.get_mut(&param.name) {
                            var.struct_backed = true;
                        }
                    }
                }
            }

            let mut inferred_return = Type::Null;
            for stmt in function.body {
                if let Some(return_type) = self.check_stmt_and_infer_return(stmt)? {
                    inferred_return = merge_return_types(&inferred_return, &return_type, span)?;
                }
            }
            if let Some(expected) = function.return_type {
                if expected != &Type::Void
                    && !block_may_return(function.body, matches!(expected, Type::Result(_)))
                {
                    return Err(KuError::runtime(
                        format!("function value must return {}", type_name(expected)),
                        span,
                    ));
                }
                if inferred_return != Type::Null && !type_matches(expected, &inferred_return) {
                    return Err(type_error(span, expected, &inferred_return));
                }
            }
            Ok(function
                .return_type
                .filter(|ty| has_scalar_nullable_payload(ty))
                .cloned()
                .unwrap_or(inferred_return))
        })();

        self.current_return = saved_return;
        self.anonymous_return_evidence = saved_anonymous_return;
        self.loop_depth = saved_loop_depth;
        self.recoverable_depth = saved_recoverable_depth;
        self.try_exit_collectors = saved_try_exit_collectors;
        self.readonly_capture = saved_capture;
        self.pop_scope();
        if replayed_captures {
            self.pop_scope();
        }
        self.restore_nullable_facts(&saved_nullable_facts);
        if let Some(expected_body_id) = function.body_id {
            let popped = self.readonly_function_body_stack.pop();
            debug_assert_eq!(popped, Some(expected_body_id));
        }
        result
    }

    fn check_local_function(&mut self, function: &FnDecl) -> KuResult<()> {
        reject_duplicate_params(function)?;
        reject_async_borrowed_params(function)?;
        let is_async = function.is_async;
        if is_async {
            self.require_async_result_return(function)?;
        }
        let params = function
            .params
            .iter()
            .map(|param| {
                Ok(FunctionValueParam {
                    name: param.name.clone(),
                    mode: param.mode,
                    ty: param
                        .ty
                        .as_ref()
                        .map(|ty| {
                            self.resolve_type_name_with_generics(
                                ty,
                                param.span,
                                &function.type_params,
                            )
                        })
                        .transpose()?,
                })
            })
            .collect::<KuResult<Vec<_>>>()?;
        let return_type = function
            .return_type
            .as_ref()
            .map(|ty| {
                self.resolve_type_name_with_generics(ty, function.span, &function.type_params)
            })
            .transpose()?;
        let body_id = self.fresh_function_body_id();
        let visible_names = self
            .visible_binding_ids()
            .into_keys()
            .collect::<HashSet<_>>();
        let captured_names = checker_local_function_capture_names(function, &visible_names);
        self.reject_borrowed_captures(&captured_names, function.span)?;
        self.record_function_body_outer_bindings(body_id, &captured_names);
        self.define(
            function.name.clone(),
            Type::FunctionValue {
                params: params.clone(),
                return_type: return_type.clone().map(Box::new),
                body: function.body.clone(),
                body_id: Some(body_id),
                is_async,
            },
            false,
            function.span,
        )?;
        let mut closure_provenance = ClosureProvenance::empty();
        for binding_id in self
            .function_body_outer_bindings
            .get(&body_id)
            .into_iter()
            .flat_map(|bindings| bindings.values())
        {
            closure_provenance.dependencies.insert(*binding_id);
            if let Some(binding) = self.binding_by_id(*binding_id) {
                closure_provenance
                    .http_shared
                    .extend(binding.closure_provenance.http_shared.clone());
            }
        }
        self.set_closure_provenance(&function.name, closure_provenance, function.span)?;
        let arg_types = params
            .iter()
            .map(|param| param.ty.clone().unwrap_or(Type::Unknown))
            .collect::<Vec<_>>();
        let saved_async_depth = self.async_depth;
        self.async_depth = usize::from(is_async);
        let result = if is_async {
            self.check_function_value_body_readonly_captures(
                FunctionValueBodyRef {
                    params: &params,
                    return_type: return_type.as_ref(),
                    body: &function.body,
                    body_id: Some(body_id),
                },
                &arg_types,
                function.span,
                "async task",
            )
        } else {
            self.check_function_value_body(
                &params,
                return_type.as_ref(),
                &function.body,
                Some(body_id),
                &arg_types,
                function.span,
            )
        };
        self.async_depth = saved_async_depth;
        result.map(|_| ())
    }

    fn require_async_result_return(&self, function: &FnDecl) -> KuResult<()> {
        let Some(return_type) = &function.return_type else {
            return Err(KuError::runtime(
                format!(
                    "async fn '{}' must explicitly declare a Result return type such as T!",
                    function.name
                ),
                function.span,
            ));
        };
        let resolved = self.resolve_type_name_with_generics(
            return_type,
            function.span,
            &function.type_params,
        )?;
        if !matches!(resolved, Type::Result(_)) {
            return Err(KuError::runtime(
                format!(
                    "async fn '{}' must return T!, got {}",
                    function.name,
                    type_name(&resolved)
                ),
                function.span,
            ));
        }
        Ok(())
    }

    fn check_stmt_and_infer_return(&mut self, stmt: &Stmt) -> KuResult<Option<Type>> {
        self.check_loop_analysis_budget()?;
        if self.loop_analysis_depth != 0 {
            self.charge_loop_analysis(stmt_span(stmt))?;
        }
        match stmt {
            Stmt::Return { value, span } => {
                let expected = self.current_return.clone();
                let actual = match value {
                    // Returning an owned value moves it out; consuming here lets the
                    // closure-body move checks (e.g. E0904 for a captured owned
                    // value) fire, matching the top-level `return` path.
                    Some(value) => self.consume_expr_expecting(value, Some(&expected))?,
                    None if self.current_return == Type::Void => Type::Void,
                    None => Type::Null,
                };
                if !type_matches(&self.current_return, &actual) {
                    return Err(type_error(*span, &self.current_return, &actual));
                }
                self.observe_anonymous_return(&actual);
                self.capture_try_exit(TryExitKind::Return);
                // Each branch has already been checked against its declaration.
                // Merging two different valid arms as if the first were the
                // entire declared result would reject a real sum-returning fn.
                Ok(Some(if matches!(expected, Type::Union(_)) {
                    expected
                } else {
                    actual
                }))
            }
            Stmt::Fail { value, span } => {
                let actual = self.consume_expr(value)?;
                if actual != Type::String && !matches!(actual, Type::Object(_)) {
                    return Err(type_error(*span, &error_type(), &actual));
                }
                if !matches!(self.current_return, Type::Result(_)) {
                    if self.recoverable_depth > 0 {
                        self.capture_try_exit(TryExitKind::Throw);
                        return Ok(None);
                    }
                    return Err(KuError::runtime(
                        format!(
                            "fail requires a Result return type or an enclosing try block, got {}",
                            type_name(&self.current_return)
                        ),
                        *span,
                    ));
                }
                self.capture_try_exit(TryExitKind::Throw);
                Ok(Some(self.current_return.clone()))
            }
            Stmt::If {
                condition,
                then_branch,
                else_branch,
                span,
            } => {
                self.expect_condition(condition, *span)?;
                // Check each branch from the pre-if move state, then merge the two
                // resulting states per field path (`join_move_marks`). Without this
                // the then-branch's moves would leak into the else-branch and past
                // the `if`, and a path moved on only one branch would look
                // definitely-moved instead of `MaybeMoved`.
                let before = self.scopes.clone();
                self.apply_nullable_condition(condition, true);
                let then_return = self.check_block_and_infer_return(then_branch)?;
                let then_scopes = self.scopes.clone();
                self.scopes = before.clone();
                self.apply_nullable_condition(condition, false);
                let else_return = self.check_block_and_infer_return(else_branch)?;
                let else_scopes = self.scopes.clone();
                let then_falls = !block_stops_fallthrough(then_branch);
                let else_falls = !block_stops_fallthrough(else_branch);
                self.scopes =
                    merge_if_scopes(before, then_scopes, else_scopes, then_falls, else_falls);
                match (then_return, else_return) {
                    (Some(left), Some(right)) => {
                        Ok(Some(merge_return_types(&left, &right, *span)?))
                    }
                    (Some(left), None) | (None, Some(left)) => Ok(Some(left)),
                    (None, None) => Ok(None),
                }
            }
            Stmt::Try { .. } => {
                // check_stmt already validates every return and merges the
                // move/throw paths. Do not replay the block for inference.
                self.check_stmt(stmt)?;
                let declared = !matches!(self.current_return, Type::Unknown | Type::Void);
                Ok((declared
                    && stmt_may_return(stmt, matches!(self.current_return, Type::Result(_))))
                .then(|| self.current_return.clone()))
            }
            Stmt::Break { span } => {
                if self.loop_depth == 0 {
                    Err(KuError::runtime("break outside loop", *span))
                } else {
                    Ok(None)
                }
            }
            Stmt::Continue { span } => {
                if self.loop_depth == 0 {
                    Err(KuError::runtime("continue outside loop", *span))
                } else {
                    Ok(None)
                }
            }
            _ => {
                self.check_stmt(stmt)?;
                Ok(None)
            }
        }
    }

    fn check_block_and_infer_return(&mut self, body: &[Stmt]) -> KuResult<Option<Type>> {
        self.push_scope();
        let mut inferred = None;
        let mut reachable = true;
        for stmt in body {
            if let Some(return_type) = self.check_stmt_and_infer_return_on_path(stmt, reachable)? {
                inferred = Some(match inferred {
                    Some(existing) => merge_return_types(&existing, &return_type, stmt_span(stmt))?,
                    None => return_type,
                });
            }
            if let Some(evidence) = &self.anonymous_return_evidence {
                reachable &= evidence.stmt_falls_through(stmt);
            }
        }
        self.pop_scope();
        Ok(inferred)
    }

    fn observe_anonymous_return(&mut self, actual: &Type) {
        if self.loop_analysis_depth == 0 {
            if let Some(evidence) = &mut self.anonymous_return_evidence {
                evidence.observe(actual);
            }
        }
    }

    fn check_stmt_and_infer_return_on_path(
        &mut self,
        stmt: &Stmt,
        reachable: bool,
    ) -> KuResult<Option<Type>> {
        if reachable {
            return self.check_stmt_and_infer_return(stmt);
        }
        // Keep diagnostics for dead statements from the existing checker. Only
        // their contribution to the anonymous callable's ABI is suppressed.
        let saved = self.anonymous_return_evidence.take();
        let result = self.check_stmt_and_infer_return(stmt);
        self.anonymous_return_evidence = saved;
        result
    }

    fn expect_condition(&mut self, expr: &Expr, span: Span) -> KuResult<()> {
        let ty = self.check_expr(expr)?;
        if ty == Type::Bool {
            Ok(())
        } else {
            Err(KuError::runtime(
                format!(
                    "type error: condition must be bool but got {}",
                    type_name(&ty)
                ),
                span,
            ))
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn define_local(&mut self, name: &str, ty: Type, mutable: bool, span: Span) -> KuResult<()> {
        let constant = is_constant_name(name);
        self.define(name.to_owned(), ty, mutable && !constant, span)?;
        if constant {
            self.scopes
                .last_mut()
                .and_then(|scope| scope.get_mut(name))
                .expect("define inserted this local")
                .source_constant = true;
        }
        Ok(())
    }

    fn define(&mut self, name: String, ty: Type, mutable: bool, span: Span) -> KuResult<()> {
        reject_reserved_name(&name, span)?;
        if self
            .scopes
            .last()
            .expect("checker always has a scope")
            .contains_key(&name)
        {
            return Err(KuError::runtime(
                format!("variable '{name}' is already defined in this scope"),
                span,
            ));
        }
        let binding_id = self.fresh_binding_id();
        self.scopes
            .last_mut()
            .expect("checker always has a scope")
            .insert(
                name,
                VarType::live(binding_id, ty, mutable, ClosureProvenance::unknown()),
            );
        Ok(())
    }

    fn contains(&self, name: &str) -> bool {
        self.scopes
            .iter()
            .rev()
            .any(|scope| scope.contains_key(name))
    }

    fn get(&self, name: &str, span: Span) -> KuResult<VarType> {
        for scope in self.scopes.iter().rev() {
            if let Some(var) = scope.get(name) {
                // Whole-variable move only. A partially-moved variable can still be
                // projected into for its live fields (`user.age` after `user.name`
                // moved), so the partial read-block is enforced at the value node,
                // not here where field-projection bases are also resolved.
                if var.whole_move().is_some() {
                    return Err(var.with_move_origin(KuError::runtime(
                        format!(
                            "use of moved value '{name}'; call '{name}.clone()' before moving when an explicit copy is required"
                        ),
                        span,
                    ), &[]));
                }
                let mut readable = var.clone();
                if let Some(narrowed) = &var.narrowed_type {
                    readable.ty = narrowed.clone();
                }
                return Ok(readable);
            }
        }
        Err(KuError::runtime(
            format!("undefined variable '{name}'"),
            span,
        ))
    }

    fn get_allow_moved(&self, name: &str, span: Span) -> KuResult<VarType> {
        for scope in self.scopes.iter().rev() {
            if let Some(var) = scope.get(name) {
                return Ok(var.clone());
            }
        }
        Err(KuError::runtime(
            format!("undefined variable '{name}'"),
            span,
        ))
    }

    fn set_closure_provenance(
        &mut self,
        name: &str,
        provenance: ClosureProvenance,
        span: Span,
    ) -> KuResult<()> {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(var) = scope.get_mut(name) {
                var.closure_provenance = provenance;
                return Ok(());
            }
        }
        Err(KuError::runtime(
            format!("undefined variable '{name}'"),
            span,
        ))
    }

    fn merge_closure_provenance(
        &mut self,
        name: &str,
        provenance: &ClosureProvenance,
        span: Span,
    ) -> KuResult<()> {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(var) = scope.get_mut(name) {
                var.closure_provenance.merge(provenance);
                return Ok(());
            }
        }
        Err(KuError::runtime(
            format!("undefined variable '{name}'"),
            span,
        ))
    }

    fn update_function_value_binding_type(&mut self, name: &str, actual: &Type) {
        if !matches!(actual, Type::FunctionValue { .. }) {
            return;
        }
        for scope in self.scopes.iter_mut().rev() {
            if let Some(var) = scope.get_mut(name) {
                if matches!(var.ty, Type::FunctionValue { .. }) {
                    var.ty = actual.clone();
                }
                return;
            }
        }
    }

    fn binding_by_id(&self, binding_id: BindingId) -> Option<&VarType> {
        self.scopes
            .iter()
            .flat_map(|scope| scope.values())
            .find(|var| var.binding_id == binding_id)
    }

    fn mark_http_callable_body_uncertain(&mut self, target: BindingId) {
        for binding in self.scopes.iter_mut().flat_map(|scope| scope.values_mut()) {
            if binding.binding_id == target && matches!(binding.ty, Type::FunctionValue { .. }) {
                binding.closure_provenance.http_callable_body_uncertain = true;
            }
        }
    }

    /// This deliberately small exact transfer is ordered and unconditional.
    /// An unordered may-write summary cannot prove the last assigned body on
    /// branches/loops. Only one assignment of a non-shadowed top-level function
    /// or a proven captured function's explicit clone, followed by a literal
    /// null return, can recover a concrete identity here.
    fn straight_line_callable_replacement(
        &self,
        params: &[FunctionValueParam],
        body: &[Stmt],
        body_id: FunctionBodyId,
    ) -> Option<(BindingId, Type)> {
        let [Stmt::Assign { name, value, .. }, Stmt::Return {
            value: Some(returned),
            ..
        }] = body
        else {
            return None;
        };
        if !matches!(returned.kind, ExprKind::Literal(Literal::Null)) {
            return None;
        }
        let bindings = self.function_body_outer_bindings.get(&body_id)?;
        if params.iter().any(|param| &param.name == name) {
            return None;
        }
        let target = *bindings.get(name)?;
        if let ExprKind::Call { callee, args } = &value.kind {
            let ExprKind::Field {
                target: source,
                name: method,
            } = &callee.kind
            else {
                return None;
            };
            let ExprKind::Variable(source) = &source.kind else {
                return None;
            };
            if method != "clone"
                || !args.is_empty()
                || params.iter().any(|param| &param.name == source)
            {
                return None;
            }
            let binding = self.binding_by_id(*bindings.get(source)?)?;
            if binding.closure_provenance.complete
                && !binding.closure_provenance.http_callable_body_uncertain
                && matches!(
                    binding.ty,
                    Type::FunctionValue {
                        body_id: Some(_),
                        ..
                    }
                )
            {
                return Some((target, binding.ty.clone()));
            }
            return None;
        }
        let ExprKind::Variable(replacement) = &value.kind else {
            return None;
        };
        if params
            .iter()
            .any(|param| &param.name == replacement || &param.name == name)
            || bindings.contains_key(replacement)
        {
            return None;
        }
        Some((
            target,
            function_value_type(replacement, self.functions.get(replacement)?, value.span).ok()?,
        ))
    }

    fn reject_closure_reference_cycle(
        &self,
        target: &str,
        provenance: &ClosureProvenance,
        span: Span,
    ) -> KuResult<()> {
        let target_binding = self.get_allow_moved(target, span)?;
        let mut visited = HashSet::new();
        let creates_cycle = provenance.dependencies.iter().copied().any(|dependency| {
            self.closure_dependency_reaches(dependency, target_binding.binding_id, &mut visited)
        });
        if creates_cycle {
            return Err(KuError::runtime(
                format!(
                    "E0904 cannot create closure reference cycle involving '{target}'; use a named local function for recursion or break the captured ownership path"
                ),
                span,
            ));
        }
        Ok(())
    }

    fn closure_dependency_reaches(
        &self,
        current: BindingId,
        target: BindingId,
        visited: &mut HashSet<BindingId>,
    ) -> bool {
        if current == target {
            return true;
        }
        if !visited.insert(current) {
            return false;
        }
        self.binding_by_id(current).is_some_and(|binding| {
            binding
                .closure_provenance
                .dependencies
                .iter()
                .copied()
                .any(|dependency| self.closure_dependency_reaches(dependency, target, visited))
        })
    }

    fn expression_closure_provenance(&self, expr: &Expr) -> ClosureProvenance {
        if let Some((identity, span, provenance)) = &self.completed_expression_provenance {
            if *identity == expr as *const Expr as usize && *span == expr.span {
                return provenance.clone();
            }
        }
        self.expression_closure_provenance_inner(
            expr,
            &HashMap::new(),
            &mut ClosureSummaryContext::new(),
            true,
        )
    }

    fn evaluated_call_return_provenance(
        &self,
        params: &[FunctionValueParam],
        body: &[Stmt],
        body_id: Option<FunctionBodyId>,
        argument_types: &[Type],
        arguments: &[ClosureProvenance],
        captured: &ClosureProvenance,
    ) -> ClosureProvenance {
        if let Some(body_id) = body_id.filter(|_| !captured.http_callable_body_uncertain) {
            return self.known_function_body_return_provenance(
                ClosureBodyView {
                    params,
                    body,
                    body_id,
                },
                argument_types,
                arguments,
                captured,
                &mut ClosureSummaryContext::new(),
            );
        }
        let mut result = captured.clone();
        for (ty, argument) in argument_types.iter().zip(arguments) {
            if self.type_may_contain_function_value(ty) {
                result.merge(argument);
            }
        }
        result.complete = false;
        result
    }

    fn expression_closure_provenance_inner(
        &self,
        expr: &Expr,
        symbolic: &HashMap<String, ClosureProvenance>,
        summaries: &mut ClosureSummaryContext,
        allow_checker_bindings: bool,
    ) -> ClosureProvenance {
        match &expr.kind {
            ExprKind::Literal(_) | ExprKind::Unary { .. } | ExprKind::Binary { .. } => {
                ClosureProvenance::empty()
            }
            ExprKind::Variable(name) => {
                if let Some(provenance) = symbolic.get(name) {
                    return provenance.clone();
                }
                if allow_checker_bindings {
                    if let Ok(binding) = self.get_allow_moved(name, expr.span) {
                        return binding.closure_provenance;
                    }
                }
                if self.functions.contains_key(name) {
                    return ClosureProvenance::empty();
                }
                ClosureProvenance::unknown()
            }
            ExprKind::Function { params, body, .. } => {
                let mut provenance = ClosureProvenance::empty();
                let mut visible_names = symbolic.keys().cloned().collect::<HashSet<_>>();
                if allow_checker_bindings {
                    visible_names.extend(self.visible_binding_ids().into_keys());
                }
                for name in checker_closure_capture_names(params, body, &visible_names) {
                    if let Some(captured) = symbolic.get(&name) {
                        provenance.merge(captured);
                    } else if allow_checker_bindings {
                        if let Ok(binding) = self.get_allow_moved(&name, expr.span) {
                            provenance.dependencies.insert(binding.binding_id);
                            provenance
                                .http_shared
                                .extend(binding.closure_provenance.http_shared);
                        } else if !self.functions.contains_key(&name) {
                            provenance.complete = false;
                        }
                    } else if !self.functions.contains_key(&name) {
                        provenance.complete = false;
                    }
                }
                provenance
            }
            ExprKind::Array(values) => {
                let mut provenance = ClosureProvenance::empty();
                for value in values {
                    provenance.merge(&self.expression_closure_provenance_inner(
                        value,
                        symbolic,
                        summaries,
                        allow_checker_bindings,
                    ));
                }
                provenance
            }
            ExprKind::StructLiteral { fields, .. } | ExprKind::ObjectLiteral { fields } => {
                let mut provenance = ClosureProvenance::empty();
                for (_, value) in fields {
                    provenance.merge(&self.expression_closure_provenance_inner(
                        value,
                        symbolic,
                        summaries,
                        allow_checker_bindings,
                    ));
                }
                provenance
            }
            ExprKind::TryUnwrap { expr } | ExprKind::Await(expr) => self
                .expression_closure_provenance_inner(
                    expr,
                    symbolic,
                    summaries,
                    allow_checker_bindings,
                ),
            ExprKind::Match { value, arms } => {
                let selected = self.expression_closure_provenance_inner(
                    value,
                    symbolic,
                    summaries,
                    allow_checker_bindings,
                );
                let mut provenance = ClosureProvenance::empty();
                for arm in arms {
                    let mut arm_symbolic = symbolic.clone();
                    bind_match_pattern_closure_provenance(
                        &arm.pattern,
                        &selected,
                        &mut arm_symbolic,
                    );
                    provenance.merge(&self.expression_closure_provenance_inner(
                        &arm.value,
                        &arm_symbolic,
                        summaries,
                        allow_checker_bindings,
                    ));
                }
                provenance
            }
            ExprKind::Call { callee, args } => {
                if let ExprKind::Field { target, name } = &callee.kind {
                    if name == "clone" && args.is_empty() {
                        return self.expression_closure_provenance_inner(
                            target,
                            symbolic,
                            summaries,
                            allow_checker_bindings,
                        );
                    }
                }
                let argument_provenance = args
                    .iter()
                    .map(|arg| {
                        self.expression_closure_provenance_inner(
                            arg,
                            symbolic,
                            summaries,
                            allow_checker_bindings,
                        )
                    })
                    .collect::<Vec<_>>();
                if let ExprKind::Variable(name) = &callee.kind {
                    if let Some(function) = self.functions.get(name).filter(|_| {
                        !symbolic.contains_key(name)
                            && (!allow_checker_bindings || !self.contains(name))
                    }) {
                        return self.known_function_body_return_provenance(
                            ClosureBodyView {
                                params: &function.value_params,
                                body: &function.body,
                                body_id: function.body_id,
                            },
                            &function.params,
                            &argument_provenance,
                            &ClosureProvenance::empty(),
                            summaries,
                        );
                    }
                    if allow_checker_bindings && !symbolic.contains_key(name) {
                        if let Ok(binding) = self.get_allow_moved(name, callee.span) {
                            if let Type::FunctionValue {
                                params,
                                body,
                                body_id: Some(body_id),
                                ..
                            } = &binding.ty
                            {
                                if !body.is_empty()
                                    && !binding.closure_provenance.http_callable_body_uncertain
                                {
                                    let parameter_types = params
                                        .iter()
                                        .map(|param| param.ty.clone().unwrap_or(Type::Unknown))
                                        .collect::<Vec<_>>();
                                    return self.known_function_body_return_provenance(
                                        ClosureBodyView {
                                            params,
                                            body,
                                            body_id: *body_id,
                                        },
                                        &parameter_types,
                                        &argument_provenance,
                                        &binding.closure_provenance,
                                        summaries,
                                    );
                                }
                            }
                        }
                    }
                }
                let mut unknown = self.expression_closure_provenance_inner(
                    callee,
                    symbolic,
                    summaries,
                    allow_checker_bindings,
                );
                for argument in &argument_provenance {
                    unknown.merge(argument);
                }
                unknown.complete = false;
                unknown
            }
            // Until provenance is field/index-sensitive, preserve every known
            // container dependency when selecting a member. Mark it incomplete so
            // callers do not mistake the union for an exact selected-field value.
            ExprKind::Index { target, .. }
            | ExprKind::Field { target, .. }
            | ExprKind::OptionalField { target, .. } => {
                let mut provenance = self.expression_closure_provenance_inner(
                    target,
                    symbolic,
                    summaries,
                    allow_checker_bindings,
                );
                provenance.complete = false;
                provenance
            }
        }
    }

    fn known_function_body_return_provenance(
        &self,
        function: ClosureBodyView<'_>,
        parameter_types: &[Type],
        arguments: &[ClosureProvenance],
        captured_environment: &ClosureProvenance,
        summaries: &mut ClosureSummaryContext,
    ) -> ClosureProvenance {
        let ClosureBodyView {
            params,
            body,
            body_id,
        } = function;
        if params.len() != arguments.len() {
            return ClosureProvenance::unknown();
        }

        let key = ClosureReturnSummaryKey {
            body_id,
            captured_environment: captured_environment.into(),
            arguments: arguments.iter().map(Into::into).collect(),
        };
        if let Some(cached) = summaries.return_cache.get(&key) {
            return cached.clone();
        }

        let conservative = || {
            let mut unknown = captured_environment.clone();
            for (parameter_type, argument) in parameter_types.iter().zip(arguments) {
                if self.type_may_contain_function_value(parameter_type) {
                    unknown.merge(argument);
                }
            }
            unknown.complete = false;
            unknown
        };
        if summaries.remaining_states == 0 || !summaries.active_bodies.insert(body_id) {
            return conservative();
        }
        summaries.remaining_states -= 1;

        // A concrete local FunctionValue carries an environment. Seed every
        // lexically-free name with that environment's aggregate dependency set;
        // parameters then override it. This preserves returned closures that
        // capture an outer binding, and remains valid when the function value was
        // cloned or passed through an alias whose original lexical cells are no
        // longer present in the checker's current scope.
        let mut symbolic = self
            .function_body_outer_bindings
            .get(&body_id)
            .into_iter()
            .flat_map(|bindings| bindings.keys().cloned())
            .map(|name| (name, captured_environment.clone()))
            .collect::<HashMap<_, _>>();
        symbolic.extend(
            params
                .iter()
                .zip(arguments)
                .map(|(param, provenance)| (param.name.clone(), provenance.clone())),
        );
        let flow = self.function_return_provenance_flow(body, symbolic, summaries);
        summaries.active_bodies.remove(&body_id);
        let had_return = flow.returned.is_some();
        let mut result = flow.returned.unwrap_or_else(ClosureProvenance::unknown);
        let fully_proven =
            flow.complete && flow.fallthrough.is_none() && had_return && result.complete;
        if !fully_proven {
            // An incomplete concrete summary is not treated as empty. Preserve
            // every function-owning argument as a possible returned dependency;
            // a proven straight-line Discard remains complete and avoids this.
            for (parameter_type, argument) in parameter_types.iter().zip(arguments) {
                if self.type_may_contain_function_value(parameter_type) {
                    result.merge(argument);
                }
            }
            result.merge(captured_environment);
            result.complete = false;
        }
        summaries.return_cache.insert(key, result.clone());
        result
    }

    fn function_return_provenance_flow(
        &self,
        body: &[Stmt],
        mut symbolic: HashMap<String, ClosureProvenance>,
        summaries: &mut ClosureSummaryContext,
    ) -> ClosureReturnFlow {
        let mut returned = None;
        let mut complete = true;
        for stmt in body {
            match stmt {
                Stmt::VarDecl { name, value, .. } => {
                    let provenance = self
                        .expression_closure_provenance_inner(value, &symbolic, summaries, false);
                    symbolic.insert(name.clone(), provenance);
                }
                Stmt::Assign { name, value, .. } => {
                    if symbolic.contains_key(name) {
                        let provenance = self.expression_closure_provenance_inner(
                            value, &symbolic, summaries, false,
                        );
                        symbolic.insert(name.clone(), provenance);
                    } else {
                        complete = false;
                    }
                }
                Stmt::Return { value, .. } => {
                    let provenance =
                        value
                            .as_ref()
                            .map_or_else(ClosureProvenance::empty, |value| {
                                self.expression_closure_provenance_inner(
                                    value, &symbolic, summaries, false,
                                )
                            });
                    merge_optional_closure_provenance(&mut returned, Some(provenance));
                    return ClosureReturnFlow {
                        returned,
                        fallthrough: None,
                        complete,
                    };
                }
                Stmt::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    let then_flow = restore_symbolic_block_scope(
                        self.function_return_provenance_flow(
                            then_branch,
                            symbolic.clone(),
                            summaries,
                        ),
                        &symbolic,
                        then_branch,
                    );
                    let else_flow = if else_branch.is_empty() {
                        ClosureReturnFlow {
                            returned: None,
                            fallthrough: Some(symbolic.clone()),
                            complete: true,
                        }
                    } else {
                        restore_symbolic_block_scope(
                            self.function_return_provenance_flow(
                                else_branch,
                                symbolic.clone(),
                                summaries,
                            ),
                            &symbolic,
                            else_branch,
                        )
                    };
                    merge_optional_closure_provenance(&mut returned, then_flow.returned);
                    merge_optional_closure_provenance(&mut returned, else_flow.returned);
                    complete &= then_flow.complete && else_flow.complete;
                    match merge_symbolic_fallthrough(then_flow.fallthrough, else_flow.fallthrough) {
                        Some(merged) => symbolic = merged,
                        None => {
                            return ClosureReturnFlow {
                                returned,
                                fallthrough: None,
                                complete,
                            };
                        }
                    }
                }
                Stmt::Expr { expr, .. } if expr_may_call_function(expr) => complete = false,
                Stmt::Print { value, .. } if expr_may_call_function(value) => complete = false,
                Stmt::Expr { .. } | Stmt::Print { .. } => {}
                Stmt::Fail { .. }
                | Stmt::Panic { .. }
                | Stmt::Break { .. }
                | Stmt::Continue { .. } => {
                    return ClosureReturnFlow {
                        returned,
                        fallthrough: None,
                        complete,
                    };
                }
                // Loops, try/finally and mutation through projections need a
                // richer flow model. Mark the summary incomplete so the caller
                // conservatively propagates function-owning arguments.
                _ => complete = false,
            }
        }
        ClosureReturnFlow {
            returned,
            fallthrough: Some(symbolic),
            complete,
        }
    }

    fn apply_known_function_closure_effects(
        &mut self,
        callee_name: Option<&str>,
        captured: &ClosureProvenance,
        function: ClosureBodyView<'_>,
        arguments: &[ClosureProvenance],
        argument_types: &[Type],
        span: Span,
    ) -> KuResult<()> {
        let ClosureBodyView {
            params,
            body,
            body_id,
        } = function;
        if captured.http_callable_body_uncertain {
            self.reject_http_shared_unknown_call(captured, span)?;
        }
        if params.len() != arguments.len()
            || params.len() != argument_types.len()
            || body.is_empty()
        {
            return Ok(());
        }
        let replacement = self.straight_line_callable_replacement(params, body, body_id);
        let mut summaries = ClosureSummaryContext::new();
        let mut summary = self.known_function_body_effect_summary(
            ClosureBodyView {
                params,
                body,
                body_id,
            },
            arguments,
            argument_types,
            captured,
            &mut summaries,
        );
        summary.complete &= !captured.http_callable_body_uncertain;
        if !summary.complete {
            self.reject_http_shared_unknown_call(captured, span)?;
            for (ty, argument) in argument_types.iter().zip(arguments) {
                if self.type_may_contain_function_value(ty) {
                    self.reject_http_shared_unknown_call(argument, span)?;
                }
            }
            // Unsupported calls/loops must never erase known ownership. Retain
            // the callee environment and every function-capable argument as a
            // possible write to each captured function-capable cell.
            let mut conservative = captured.clone();
            for (param, argument) in params.iter().zip(arguments) {
                if param
                    .ty
                    .as_ref()
                    .is_none_or(|ty| self.type_may_contain_function_value(ty))
                {
                    conservative.merge(argument);
                }
            }
            conservative.complete = false;
            let data_only_arguments = argument_types
                .iter()
                .zip(arguments)
                .all(|(ty, provenance)| self.is_closed_capture_data(ty, provenance));
            for target in self
                .function_body_outer_bindings
                .get(&body_id)
                .into_iter()
                .flat_map(|bindings| bindings.values().copied())
            {
                self.reject_http_shared_write(target, span)?;
                if self.binding_by_id(target).is_some_and(|binding| {
                    self.type_may_contain_function_value(&binding.ty)
                        && !(data_only_arguments
                            && self.is_immutable_callable_with_data_captures(binding))
                }) {
                    let mut provenance = conservative.clone();
                    // Merely owning the target cell is not itself a write-back;
                    // remove that tautological edge so an opaque but harmless
                    // call does not immediately self-cycle its callee capture.
                    provenance.dependencies.remove(&target);
                    summary.effects.push(ClosureWriteEffect {
                        target,
                        provenance,
                        assignment_span: None,
                    });
                }
            }
        }

        let mut environment_effect = ClosureProvenance::empty();
        for effect in summary.effects {
            self.reject_http_shared_write(effect.target, effect.assignment_span.unwrap_or(span))?;
            self.mark_http_callable_body_uncertain(effect.target);
            let target = self.binding_name_and_type_by_id(effect.target);
            // A typed data write cannot install a function in the captured
            // environment. An unresolved value alone is not a reason to taint
            // callable provenance when the destination cannot hold a callable.
            if !target
                .as_ref()
                .is_some_and(|(_, ty)| self.is_closed_capture_data(ty, &effect.provenance))
            {
                environment_effect.merge(&effect.provenance);
            }
            let Some((target_name, target_type)) = target else {
                continue;
            };
            if !self.type_may_contain_function_value(&target_type) {
                continue;
            }
            self.reject_closure_reference_cycle(&target_name, &effect.provenance, span)?;
            self.merge_closure_provenance(&target_name, &effect.provenance, span)?;
        }
        if let Some(callee_name) = callee_name
            .filter(|_| !environment_effect.dependencies.is_empty() || !environment_effect.complete)
        {
            // A FunctionValue owns every cell in its environment. A write through
            // any captured cell therefore updates what aliases of this callee can
            // reach; retaining the aggregate edge also catches hidden cells whose
            // lexical binding has left the checker scope.
            self.reject_closure_reference_cycle(callee_name, &environment_effect, span)?;
            self.merge_closure_provenance(callee_name, &environment_effect, span)?;
        }
        if let Some((target, ty)) = replacement {
            for binding in self.scopes.iter_mut().flat_map(|scope| scope.values_mut()) {
                if binding.binding_id == target && matches!(binding.ty, Type::FunctionValue { .. })
                {
                    binding.ty = ty.clone();
                    binding.closure_provenance.http_callable_body_uncertain = false;
                }
            }
        }
        Ok(())
    }

    fn is_immutable_callable_with_data_captures(&self, binding: &VarType) -> bool {
        // An immutable function slot cannot be overwritten. Treating it as a
        // proxy for an indirect write through its environment is necessary
        // only if that environment might carry a callable. Keep the fallback
        // for missing bindings, erased bodies and non-data captures.
        !binding.mutable
            && !binding.borrowed
            && matches!(
                &binding.ty,
                Type::FunctionValue {
                    body_id: Some(_),
                    is_async: false,
                    ..
                }
            )
            && binding.closure_provenance.complete
            && !binding.closure_provenance.http_callable_body_uncertain
            && binding
                .closure_provenance
                .dependencies
                .iter()
                .all(|dependency| {
                    self.binding_by_id(*dependency).is_some_and(|captured| {
                        self.is_closed_capture_data(&captured.ty, &captured.closure_provenance)
                    })
                })
    }

    fn is_closed_capture_data(&self, ty: &Type, provenance: &ClosureProvenance) -> bool {
        provenance.dependencies.is_empty()
            && !provenance.http_callable_body_uncertain
            && provenance.http_shared.is_empty()
            && !self.type_graph_any(ty, |ty| {
                matches!(
                    ty,
                    Type::FunctionValue { .. }
                        | Type::Task(_)
                        | Type::Native(_)
                        | Type::Object(_)
                        | Type::StringMap
                        | Type::DynamicObject
                        | Type::KuValue
                        | Type::Generic(_)
                        | Type::Unknown
                )
            })
    }

    fn apply_top_level_function_closure_effects(
        &mut self,
        params: &[FunctionValueParam],
        body: &[Stmt],
        body_id: FunctionBodyId,
        argument_types: &[Type],
        arguments: &[ClosureProvenance],
        span: Span,
    ) -> KuResult<()> {
        if params.len() != arguments.len()
            || params.len() != argument_types.len()
            || body.is_empty()
        {
            return Ok(());
        }
        // This entry point is only for a resolved top-level function, not a
        // same-named local FunctionValue. With no lexical captures and no
        // function-capable actual arguments, it cannot reach a caller's
        // callable cell. Avoid walking its entire transitive call graph merely
        // to prove that absence (notably for the self-hosted parser). Argument
        // checking and any active HTTP read-only body replay already ran at
        // the call site; neither is bypassed by this write-effect fast path.
        if self
            .function_body_outer_bindings
            .get(&body_id)
            .is_none_or(HashMap::is_empty)
            && argument_types
                .iter()
                .all(|ty| !self.type_may_contain_function_value(ty))
        {
            return Ok(());
        }
        let mut summaries = ClosureSummaryContext::new();
        let mut summary = self.known_function_body_effect_summary(
            ClosureBodyView {
                params,
                body,
                body_id,
            },
            arguments,
            argument_types,
            &ClosureProvenance::empty(),
            &mut summaries,
        );
        if !summary.complete {
            // If a wrapper exceeded the bounded analysis or contains an opaque
            // call, a concrete callable argument may still write through any
            // cell it captures. Preserve those possible targets and all
            // function-owning argument dependencies. A proven Discard body
            // remains complete and never enters this fallback.
            let mut conservative = ClosureProvenance::empty();
            for (ty, argument) in argument_types.iter().zip(arguments) {
                if self.type_may_contain_function_value(ty) {
                    self.reject_http_shared_unknown_call(argument, span)?;
                    conservative.merge(argument);
                }
            }
            conservative.complete = false;
            let possible_targets = argument_types
                .iter()
                .zip(arguments)
                .filter(|(ty, _)| matches!(ty, Type::FunctionValue { .. }))
                .flat_map(|(_, argument)| argument.dependencies.iter().copied())
                .collect::<HashSet<_>>();
            for target in possible_targets {
                self.reject_http_shared_write(target, span)?;
                if self
                    .binding_by_id(target)
                    .is_some_and(|binding| self.type_may_contain_function_value(&binding.ty))
                {
                    summary.effects.push(ClosureWriteEffect {
                        target,
                        provenance: conservative.clone(),
                        assignment_span: None,
                    });
                }
            }
        }

        for effect in summary.effects {
            self.reject_http_shared_write(effect.target, effect.assignment_span.unwrap_or(span))?;
            self.mark_http_callable_body_uncertain(effect.target);
            let Some((target_name, target_type)) = self.binding_name_and_type_by_id(effect.target)
            else {
                continue;
            };
            if !self.type_may_contain_function_value(&target_type) {
                continue;
            }
            self.reject_closure_reference_cycle(&target_name, &effect.provenance, span)?;
            self.merge_closure_provenance(&target_name, &effect.provenance, span)?;
        }
        Ok(())
    }

    fn reject_erased_function_value_call_cycle(
        &self,
        callee_name: &str,
        params: &[FunctionValueParam],
        arguments: &[ClosureProvenance],
        span: Span,
    ) -> KuResult<()> {
        let callee = self.get_allow_moved(callee_name, span)?;
        self.reject_http_shared_unknown_call(&callee.closure_provenance, span)?;
        let captured_targets = callee
            .closure_provenance
            .dependencies
            .iter()
            .copied()
            .collect::<Vec<_>>();
        for (param, argument) in params.iter().zip(arguments) {
            if param
                .ty
                .as_ref()
                .is_some_and(|ty| !self.type_may_contain_function_value(ty))
            {
                continue;
            }
            self.reject_http_shared_unknown_call(argument, span)?;
            let mut visited = HashSet::new();
            let reaches_callee = argument.dependencies.iter().copied().any(|dependency| {
                self.closure_dependency_reaches(dependency, callee.binding_id, &mut visited)
            });
            let reaches_environment = captured_targets.iter().copied().any(|target| {
                let mut visited = HashSet::new();
                argument.dependencies.iter().copied().any(|dependency| {
                    self.closure_dependency_reaches(dependency, target, &mut visited)
                })
            });
            if reaches_callee || reaches_environment {
                return Err(KuError::runtime(
                    format!(
                        "E0904 cannot create closure reference cycle involving '{callee_name}': the function body is unavailable and may retain a back-referencing function argument"
                    ),
                    span,
                ));
            }
        }
        Ok(())
    }

    fn known_function_body_effect_summary(
        &self,
        function: ClosureBodyView<'_>,
        arguments: &[ClosureProvenance],
        argument_types: &[Type],
        captured_environment: &ClosureProvenance,
        summaries: &mut ClosureSummaryContext,
    ) -> ClosureEffectSummary {
        let ClosureBodyView {
            params,
            body,
            body_id,
        } = function;
        if params.len() != arguments.len()
            || params.len() != argument_types.len()
            || body.is_empty()
        {
            return ClosureEffectSummary {
                effects: Vec::new(),
                complete: false,
            };
        }
        // Top-level functions have no lexical capture table; they still need
        // their parameter-mediated calls analysed at each concrete call site.
        let outer_bindings = self
            .function_body_outer_bindings
            .get(&body_id)
            .cloned()
            .unwrap_or_default();
        let key = ClosureEffectSummaryKey {
            body_id,
            captured_environment: captured_environment.into(),
            arguments: arguments.iter().map(Into::into).collect(),
            argument_bodies: argument_types
                .iter()
                .map(|ty| match ty {
                    Type::FunctionValue { body_id, .. } => *body_id,
                    _ => None,
                })
                .collect(),
        };
        if let Some(cached) = summaries.effect_cache.get(&key) {
            return cached.clone();
        }
        if summaries.remaining_states == 0 || !summaries.active_effect_bodies.insert(body_id) {
            return ClosureEffectSummary {
                effects: Vec::new(),
                complete: false,
            };
        }
        summaries.remaining_states -= 1;

        let mut symbolic = HashMap::new();
        for (name, binding_id) in &outer_bindings {
            let provenance = self
                .binding_by_id(*binding_id)
                .map(|binding| binding.closure_provenance.clone())
                .unwrap_or_else(|| captured_environment.clone());
            symbolic.insert(name.clone(), provenance);
        }
        let mut locals = HashSet::new();
        let mut types = HashMap::new();
        for ((param, provenance), argument_type) in params.iter().zip(arguments).zip(argument_types)
        {
            locals.insert(param.name.clone());
            symbolic.insert(param.name.clone(), provenance.clone());
            types.insert(param.name.clone(), argument_type.clone());
        }
        let flow = self.function_closure_effect_flow(
            body,
            &outer_bindings,
            ClosureEffectEnvironment {
                symbolic,
                types,
                locals,
            },
            summaries,
        );
        summaries.active_effect_bodies.remove(&body_id);
        let summary = ClosureEffectSummary {
            effects: flow.effects,
            complete: flow.complete,
        };
        summaries.effect_cache.insert(key, summary.clone());
        summary
    }

    fn expression_call_effect_summary(
        &self,
        expr: &Expr,
        outer_bindings: &HashMap<String, BindingId>,
        environment: &ClosureEffectEnvironment,
        summaries: &mut ClosureSummaryContext,
    ) -> Option<ClosureEffectSummary> {
        let ExprKind::Call { callee, args } = &expr.kind else {
            return None;
        };
        if self.closure_effect_noninvoking_call(callee, args, outer_bindings, environment) {
            return Some(ClosureEffectSummary {
                effects: Vec::new(),
                complete: true,
            });
        }
        // clone() copies a function value without invoking its environment.
        // An immediately following call still executes the original body.
        let mut callable = callee.as_ref();
        let mut clone_depth = 0;
        while let ExprKind::Call { callee, args } = &callable.kind {
            let ExprKind::Field { target, name } = &callee.kind else {
                return None;
            };
            if name != "clone" || !args.is_empty() || clone_depth >= MAX_CHECK_DEPTH {
                return None;
            }
            clone_depth += 1;
            callable = target;
        }
        let ExprKind::Variable(name) = &callable.kind else {
            return None;
        };
        let (params, body, body_id, captured_environment) =
            if let Some(actual_type) = environment.types.get(name) {
                let Type::FunctionValue {
                    params,
                    body,
                    body_id: Some(body_id),
                    ..
                } = actual_type
                else {
                    return None;
                };
                (
                    params.clone(),
                    body.clone(),
                    *body_id,
                    environment
                        .symbolic
                        .get(name)
                        .cloned()
                        .unwrap_or_else(ClosureProvenance::unknown),
                )
            } else if environment.locals.contains(name) {
                // An untyped local still shadows captured/global callables.
                return None;
            } else if let Some(binding_id) = outer_bindings.get(name) {
                let binding = self.binding_by_id(*binding_id)?;
                let Type::FunctionValue {
                    params,
                    body,
                    body_id: Some(body_id),
                    ..
                } = &binding.ty
                else {
                    return None;
                };
                let mut captured = environment
                    .symbolic
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| binding.closure_provenance.clone());
                captured.http_callable_body_uncertain |=
                    binding.closure_provenance.http_callable_body_uncertain;
                (params.clone(), body.clone(), *body_id, captured)
            } else {
                let function = self.functions.get(name)?;
                (
                    function.value_params.clone(),
                    function.body.clone(),
                    function.body_id,
                    ClosureProvenance::empty(),
                )
            };
        if body.is_empty() {
            return None;
        }
        let arguments = args
            .iter()
            .map(|arg| {
                self.effect_expression_closure_provenance(
                    arg,
                    outer_bindings,
                    environment,
                    summaries,
                )
            })
            .collect::<Vec<_>>();
        let argument_types = args
            .iter()
            .map(|arg| self.effect_expression_type(arg, outer_bindings, environment))
            .collect::<Vec<_>>();
        let mut summary = self.known_function_body_effect_summary(
            ClosureBodyView {
                params: &params,
                body: &body,
                body_id,
            },
            &arguments,
            &argument_types,
            &captured_environment,
            summaries,
        );
        // Keep known may-writes, but never prove safety from a body whose
        // identity an indirect replacement may already have changed.
        summary.complete &= !captured_environment.http_callable_body_uncertain;
        Some(summary)
    }

    /// Only operations whose dispatch cannot invoke a user callback belong
    /// here. Metadata validates the spelling/arity; argument ownership alone
    /// is not evidence of no callbacks (in particular array.map is excluded).
    fn closure_effect_noninvoking_call(
        &self,
        callee: &Expr,
        args: &[Expr],
        outer_bindings: &HashMap<String, BindingId>,
        environment: &ClosureEffectEnvironment,
    ) -> bool {
        let unshadowed = |name: &str| {
            !environment.locals.contains(name)
                && !environment.types.contains_key(name)
                && !outer_bindings.contains_key(name)
                && !self.functions.contains_key(name)
        };
        if let ExprKind::Variable(name) = &callee.kind {
            return unshadowed(name)
                && match name.as_str() {
                    input::NAME => args.len() <= 1,
                    "len" | "str" | "ok" | "err" | "println" => metadata::builtin_signature(name)
                        .is_some_and(|signature| signature.args.len() == args.len()),
                    _ => false,
                };
        }
        let ExprKind::Field { target, name } = &callee.kind else {
            return false;
        };
        // check_std_method_call gives the intrinsic clone method precedence;
        // it cannot be replaced by an object field named clone. Receiver
        // evaluation is collected separately, even for clone().
        if name == "clone" && args.is_empty() {
            return true;
        }
        if let ExprKind::Variable(module) = &target.kind {
            if unshadowed(module)
                && (!metadata::module_requires_import(module) || self.std_modules.contains(module))
                && Self::closure_effect_noninvoking_dotted(module, name)
            {
                if let Some(signature) = metadata::dotted_signature(module, name) {
                    return if module == "http" {
                        match name.as_str() {
                            "text" | "html" | "json" | "redirect" => {
                                matches!(args.len(), 1 | 2)
                            }
                            "empty" => args.len() <= 1,
                            _ => signature.args.len() == args.len(),
                        }
                    } else {
                        signature.args.len() == args.len()
                    };
                }
            }
        }
        let receiver = match &target.kind {
            ExprKind::Literal(Literal::String(_) | Literal::TemplateString(_)) => Type::String,
            ExprKind::Array(_) => Type::Array(Box::new(Type::Unknown)),
            _ => self.effect_expression_type(target, outer_bindings, environment),
        };
        let module = match receiver {
            Type::String => "string",
            Type::Array(_) => "array",
            Type::Object(_) | Type::StringMap | Type::DynamicObject if name == "get_or" => "object",
            Type::KuValue if matches!(name.as_str(), "as_int" | "as_str" | "take") => "kuvalue",
            _ => return false,
        };
        Self::closure_effect_noninvoking_dotted(module, name)
            && metadata::dotted_signature(module, name)
                .is_some_and(|signature| signature.args.len() == args.len() + 1)
    }

    fn closure_effect_noninvoking_dotted(module: &str, name: &str) -> bool {
        matches!(
            (module, name),
            (
                "fs",
                "read" | "try_read" | "write" | "try_write" | "exists" | "read_dir"
            ) | ("lexer", "scan")
                | ("parser", "parse")
                | (
                    "string",
                    "len"
                        | "byte_len"
                        | "chars"
                        | "split"
                        | "lines"
                        | "index_of"
                        | "parse_int"
                        | "parse_float"
                        | "trim"
                        | "lower"
                        | "upper"
                        | "contains"
                        | "starts_with"
                        | "ends_with"
                        | "replace"
                        | "slice"
                )
                | (
                    "array",
                    "len" | "is_empty" | "first" | "last" | "try_get" | "push" | "concat" | "join"
                )
                | ("object", "get_or")
                | ("kuvalue", "as_int" | "as_str" | "take")
                | ("json", "parse" | "try_parse" | "stringify")
                | (
                    "time",
                    "now"
                        | "instant"
                        | "unix"
                        | "millis"
                        | "steady_millis"
                        | "date"
                        | "elapsed"
                        | "from_unix"
                        | "from_millis"
                        | "is_leap"
                        | "days_in_month"
                        | "sleep"
                )
                | (
                    "http",
                    "text" | "html" | "json" | "empty" | "redirect" | "statusText"
                )
        )
    }

    fn effect_expression_type(
        &self,
        expr: &Expr,
        outer_bindings: &HashMap<String, BindingId>,
        environment: &ClosureEffectEnvironment,
    ) -> Type {
        match &expr.kind {
            ExprKind::Variable(name) => {
                if let Some(ty) = environment.types.get(name) {
                    return ty.clone();
                }
                if environment.locals.contains(name) {
                    return Type::Unknown;
                }
                if let Some(binding_id) = outer_bindings.get(name) {
                    if let Some(binding) = self.binding_by_id(*binding_id) {
                        return binding.ty.clone();
                    }
                }
                self.functions
                    .get(name)
                    .and_then(|function| function_value_type(name, function, expr.span).ok())
                    .unwrap_or(Type::Unknown)
            }
            ExprKind::Call { callee, args } => {
                if let ExprKind::Field { target, name } = &callee.kind {
                    if name == "clone" && args.is_empty() {
                        return self.effect_expression_type(target, outer_bindings, environment);
                    }
                }
                let callee_type = self.effect_expression_type(callee, outer_bindings, environment);
                match callee_type {
                    Type::FunctionValue { return_type, .. } => {
                        return_type.map_or(Type::Null, |ty| *ty)
                    }
                    _ => Type::Unknown,
                }
            }
            _ => Type::Unknown,
        }
    }

    fn effect_expression_closure_provenance(
        &self,
        expr: &Expr,
        outer_bindings: &HashMap<String, BindingId>,
        environment: &ClosureEffectEnvironment,
        summaries: &mut ClosureSummaryContext,
    ) -> ClosureProvenance {
        if let ExprKind::Call { callee, args } = &expr.kind {
            if let ExprKind::Field { target, name } = &callee.kind {
                if name == "clone" && args.is_empty() {
                    return self.effect_expression_closure_provenance(
                        target,
                        outer_bindings,
                        environment,
                        summaries,
                    );
                }
            }
            let arguments = args
                .iter()
                .map(|arg| {
                    self.effect_expression_closure_provenance(
                        arg,
                        outer_bindings,
                        environment,
                        summaries,
                    )
                })
                .collect::<Vec<_>>();
            if let ExprKind::Variable(name) = &callee.kind {
                if let Some(Type::FunctionValue {
                    params,
                    body,
                    body_id: Some(body_id),
                    ..
                }) = environment.types.get(name)
                {
                    if !body.is_empty() {
                        let parameter_types = params
                            .iter()
                            .map(|param| param.ty.clone().unwrap_or(Type::Unknown))
                            .collect::<Vec<_>>();
                        let captured_environment = environment
                            .symbolic
                            .get(name)
                            .cloned()
                            .unwrap_or_else(ClosureProvenance::unknown);
                        return self.known_function_body_return_provenance(
                            ClosureBodyView {
                                params,
                                body,
                                body_id: *body_id,
                            },
                            &parameter_types,
                            &arguments,
                            &captured_environment,
                            summaries,
                        );
                    }
                }
                // A parameter/local shadows a same-named top-level function. If
                // its concrete body is unavailable, retain the unknown call
                // below instead of analysing the unrelated top-level body.
                if !environment.locals.contains(name) {
                    if let Some(binding_id) = outer_bindings.get(name) {
                        if let Some(binding) = self.binding_by_id(*binding_id) {
                            if let Type::FunctionValue {
                                params,
                                body,
                                body_id: Some(body_id),
                                ..
                            } = &binding.ty
                            {
                                if !body.is_empty() {
                                    let parameter_types = params
                                        .iter()
                                        .map(|param| param.ty.clone().unwrap_or(Type::Unknown))
                                        .collect::<Vec<_>>();
                                    let captured_environment = environment
                                        .symbolic
                                        .get(name)
                                        .unwrap_or(&binding.closure_provenance);
                                    return self.known_function_body_return_provenance(
                                        ClosureBodyView {
                                            params,
                                            body,
                                            body_id: *body_id,
                                        },
                                        &parameter_types,
                                        &arguments,
                                        captured_environment,
                                        summaries,
                                    );
                                }
                            }
                        }
                    }
                }
                if environment.locals.contains(name) || outer_bindings.contains_key(name) {
                    let mut unknown = environment
                        .symbolic
                        .get(name)
                        .cloned()
                        .unwrap_or_else(ClosureProvenance::unknown);
                    for argument in &arguments {
                        unknown.merge(argument);
                    }
                    unknown.complete = false;
                    return unknown;
                }
                if let Some(function) = self.functions.get(name) {
                    return self.known_function_body_return_provenance(
                        ClosureBodyView {
                            params: &function.value_params,
                            body: &function.body,
                            body_id: function.body_id,
                        },
                        &function.params,
                        &arguments,
                        &ClosureProvenance::empty(),
                        summaries,
                    );
                }
            }
            let mut unknown = self.expression_closure_provenance_inner(
                callee,
                &environment.symbolic,
                summaries,
                false,
            );
            for argument in &arguments {
                unknown.merge(argument);
            }
            unknown.complete = false;
            return unknown;
        }
        let mut provenance =
            self.expression_closure_provenance_inner(expr, &environment.symbolic, summaries, false);
        collect_effect_expression_outer_capture_ids(expr, outer_bindings, &mut provenance);
        provenance
    }

    fn extend_expression_closure_effects(
        &self,
        expr: &Expr,
        outer_bindings: &HashMap<String, BindingId>,
        environment: &ClosureEffectEnvironment,
        effects: &mut Vec<ClosureWriteEffect>,
        complete: &mut bool,
        summaries: &mut ClosureSummaryContext,
    ) {
        self.extend_expression_closure_effects_inner(
            expr,
            outer_bindings,
            environment,
            effects,
            complete,
            summaries,
            0,
        );
    }

    // Carry depth separately from the existing function-summary state budget:
    // forward function bodies may not have reached ordinary expression checking.
    #[allow(clippy::too_many_arguments)]
    fn extend_expression_closure_effects_inner(
        &self,
        expr: &Expr,
        outer_bindings: &HashMap<String, BindingId>,
        environment: &ClosureEffectEnvironment,
        effects: &mut Vec<ClosureWriteEffect>,
        complete: &mut bool,
        summaries: &mut ClosureSummaryContext,
        depth: usize,
    ) {
        if depth >= MAX_CHECK_DEPTH {
            *complete = false;
            return;
        }
        let initial_effects = effects.len();
        // Child calls are collected in evaluation order, but this is still a
        // may-write summary, not an ordered environment transfer. If an earlier
        // child writes, later call targets may no longer have their old bodies.
        let mut visit = |child: &Expr, child_environment: &ClosureEffectEnvironment| {
            if effects.len() != initial_effects {
                *complete = false;
            }
            self.extend_expression_closure_effects_inner(
                child,
                outer_bindings,
                child_environment,
                effects,
                complete,
                summaries,
                depth + 1,
            );
        };
        match &expr.kind {
            ExprKind::Literal(Literal::TemplateString(raw)) => {
                if crate::runtime::interpreter::visit_template_capture_expressions(
                    raw,
                    expr.span,
                    |interpolation| {
                        visit(interpolation, environment);
                        Ok(())
                    },
                )
                .is_err()
                {
                    *complete = false;
                }
            }
            // Closure creation captures cells; it does not execute its body.
            ExprKind::Function { .. } | ExprKind::Literal(_) | ExprKind::Variable(_) => {}
            ExprKind::Unary { expr, .. } | ExprKind::TryUnwrap { expr } => {
                visit(expr, environment);
            }
            ExprKind::Await(expr) => {
                visit(expr, environment);
                // Task execution requires its own effect proof, not just the
                // effects of producing a task handle.
                *complete = false;
            }
            ExprKind::Binary { left, op, right } => {
                visit(left, environment);
                let skipped = matches!(
                    (&left.kind, op),
                    (ExprKind::Literal(Literal::Bool(false)), BinaryOp::And)
                        | (ExprKind::Literal(Literal::Bool(true)), BinaryOp::Or)
                );
                if !skipped {
                    visit(right, environment);
                }
            }
            ExprKind::Call { callee, args } => {
                visit(callee, environment);
                for argument in args {
                    visit(argument, environment);
                }
                if effects.len() != initial_effects {
                    *complete = false;
                }
                if let Some(summary) = self.expression_call_effect_summary(
                    expr,
                    outer_bindings,
                    environment,
                    summaries,
                ) {
                    effects.extend(summary.effects);
                    *complete &= summary.complete;
                } else {
                    *complete = false;
                }
            }
            ExprKind::Array(values) => {
                for value in values {
                    visit(value, environment);
                }
            }
            ExprKind::StructLiteral { fields, .. } | ExprKind::ObjectLiteral { fields } => {
                for (_, value) in fields {
                    visit(value, environment);
                }
            }
            ExprKind::Index { target, index } => {
                visit(target, environment);
                visit(index, environment);
            }
            ExprKind::Field { target, .. } | ExprKind::OptionalField { target, .. } => {
                visit(target, environment);
            }
            ExprKind::Match { value, arms } => {
                visit(value, environment);
                // Pattern bindings shadow functions/modules even when their
                // concrete selected type cannot be recovered. Keep all arms as
                // possible executions; never evaluate a nested closure body.
                for arm in arms {
                    let mut arm_environment = environment.clone();
                    let mut names = HashSet::new();
                    bind_match_pattern_names(&arm.pattern, &mut names);
                    for name in names {
                        arm_environment.locals.insert(name.clone());
                        arm_environment.types.insert(name.clone(), Type::Unknown);
                        arm_environment
                            .symbolic
                            .insert(name, ClosureProvenance::unknown());
                    }
                    if let Some(guard) = &arm.guard {
                        visit(guard, &arm_environment);
                    }
                    visit(&arm.value, &arm_environment);
                }
            }
        }
    }

    fn function_closure_effect_flow(
        &self,
        body: &[Stmt],
        outer_bindings: &HashMap<String, BindingId>,
        mut environment: ClosureEffectEnvironment,
        summaries: &mut ClosureSummaryContext,
    ) -> ClosureEffectFlow {
        let mut effects = Vec::new();
        let mut complete = true;
        let mut falls_through = true;
        for stmt in body {
            if !falls_through {
                break;
            }
            match stmt {
                Stmt::VarDecl { name, value, .. } => {
                    self.extend_expression_closure_effects(
                        value,
                        outer_bindings,
                        &environment,
                        &mut effects,
                        &mut complete,
                        summaries,
                    );
                    let actual_type =
                        self.effect_expression_type(value, outer_bindings, &environment);
                    let provenance = self.effect_expression_closure_provenance(
                        value,
                        outer_bindings,
                        &environment,
                        summaries,
                    );
                    environment.locals.insert(name.clone());
                    environment.symbolic.insert(name.clone(), provenance);
                    environment.types.insert(name.clone(), actual_type);
                }
                Stmt::Assign { name, value, .. } => {
                    self.extend_expression_closure_effects(
                        value,
                        outer_bindings,
                        &environment,
                        &mut effects,
                        &mut complete,
                        summaries,
                    );
                    let actual_type =
                        self.effect_expression_type(value, outer_bindings, &environment);
                    let provenance = self.effect_expression_closure_provenance(
                        value,
                        outer_bindings,
                        &environment,
                        summaries,
                    );
                    if environment.locals.contains(name) {
                        environment.symbolic.insert(name.clone(), provenance);
                        environment.types.insert(name.clone(), actual_type);
                    } else if let Some(target) = outer_bindings.get(name) {
                        effects.push(ClosureWriteEffect {
                            target: *target,
                            provenance: provenance.clone(),
                            assignment_span: Some(stmt_span(stmt)),
                        });
                        environment.symbolic.insert(name.clone(), provenance);
                        environment.types.insert(name.clone(), actual_type);
                    } else {
                        environment.locals.insert(name.clone());
                        environment.symbolic.insert(name.clone(), provenance);
                        environment.types.insert(name.clone(), actual_type);
                    }
                }
                Stmt::AssignTarget { target, value, .. } => {
                    self.extend_expression_closure_effects(
                        value,
                        outer_bindings,
                        &environment,
                        &mut effects,
                        &mut complete,
                        summaries,
                    );
                    let provenance = self.effect_expression_closure_provenance(
                        value,
                        outer_bindings,
                        &environment,
                        summaries,
                    );
                    if let Some(name) = assign_target_root_name(target) {
                        if !environment.locals.contains(name) {
                            if let Some(target) = outer_bindings.get(name) {
                                effects.push(ClosureWriteEffect {
                                    target: *target,
                                    provenance,
                                    assignment_span: Some(stmt_span(stmt)),
                                });
                            }
                        }
                    }
                }
                Stmt::DestructureAssign { names, values, .. } => {
                    let input_fields = input::destructure_call(values)
                        .filter(|_| {
                            !environment.locals.contains(input::NAME)
                                && !environment.types.contains_key(input::NAME)
                                && !outer_bindings.contains_key(input::NAME)
                                && !self.functions.contains_key(input::NAME)
                        })
                        .and_then(input::direct_call)
                        .and_then(|args| match args {
                            [argument] => input::template(argument).ok().flatten(),
                            _ => None,
                        })
                        .map(|template| &template.fields);
                    for (index, name) in names.iter().enumerate() {
                        let Some(name) = name else {
                            continue;
                        };
                        let (actual_type, provenance) = if let Some(field) =
                            input_fields.and_then(|fields| fields.get(index))
                        {
                            (input_field_type(*field), ClosureProvenance::empty())
                        } else if let Some(value) = values.get(index) {
                            self.extend_expression_closure_effects(
                                value,
                                outer_bindings,
                                &environment,
                                &mut effects,
                                &mut complete,
                                summaries,
                            );
                            (
                                self.effect_expression_type(value, outer_bindings, &environment),
                                self.effect_expression_closure_provenance(
                                    value,
                                    outer_bindings,
                                    &environment,
                                    summaries,
                                ),
                            )
                        } else {
                            break;
                        };
                        if environment.locals.contains(name) {
                            environment.symbolic.insert(name.clone(), provenance);
                            environment.types.insert(name.clone(), actual_type);
                        } else if let Some(target) = outer_bindings.get(name) {
                            effects.push(ClosureWriteEffect {
                                target: *target,
                                provenance: provenance.clone(),
                                assignment_span: Some(stmt_span(stmt)),
                            });
                            environment.symbolic.insert(name.clone(), provenance);
                            environment.types.insert(name.clone(), actual_type);
                        } else {
                            environment.locals.insert(name.clone());
                            environment.symbolic.insert(name.clone(), provenance);
                            environment.types.insert(name.clone(), actual_type);
                        }
                    }
                }
                Stmt::ObjectDestructureAssign {
                    bindings,
                    rest,
                    value,
                    ..
                } => {
                    self.extend_expression_closure_effects(
                        value,
                        outer_bindings,
                        &environment,
                        &mut effects,
                        &mut complete,
                        summaries,
                    );
                    let provenance = self.effect_expression_closure_provenance(
                        value,
                        outer_bindings,
                        &environment,
                        summaries,
                    );
                    let mut names = bindings
                        .iter()
                        .filter_map(|binding| binding.local.as_ref())
                        .collect::<Vec<_>>();
                    names.extend(rest.iter().filter_map(|rest| rest.local.as_ref()));
                    for name in names {
                        if environment.locals.contains(name) {
                            environment
                                .symbolic
                                .insert(name.clone(), provenance.clone());
                        } else if let Some(target) = outer_bindings.get(name) {
                            effects.push(ClosureWriteEffect {
                                target: *target,
                                provenance: provenance.clone(),
                                assignment_span: Some(stmt_span(stmt)),
                            });
                            environment
                                .symbolic
                                .insert(name.clone(), provenance.clone());
                        } else {
                            environment.locals.insert(name.clone());
                            environment
                                .symbolic
                                .insert(name.clone(), provenance.clone());
                        }
                    }
                }
                Stmt::If {
                    condition,
                    then_branch,
                    else_branch,
                    ..
                } => {
                    self.extend_expression_closure_effects(
                        condition,
                        outer_bindings,
                        &environment,
                        &mut effects,
                        &mut complete,
                        summaries,
                    );
                    let then_flow = self.function_closure_effect_flow(
                        then_branch,
                        outer_bindings,
                        environment.clone(),
                        summaries,
                    );
                    let else_flow = self.function_closure_effect_flow(
                        else_branch,
                        outer_bindings,
                        environment.clone(),
                        summaries,
                    );
                    let reachable = [&then_flow, &else_flow]
                        .into_iter()
                        .filter(|flow| flow.falls_through)
                        .map(|flow| flow.environment.clone())
                        .collect::<Vec<_>>();
                    if reachable.is_empty() {
                        falls_through = false;
                    } else {
                        for (name, current) in environment.symbolic.iter_mut() {
                            let mut merged = ClosureProvenance::empty();
                            for branch in &reachable {
                                merged.merge(branch.symbolic.get(name).unwrap_or(current));
                            }
                            *current = merged;
                        }
                        for (name, current) in environment.types.iter_mut() {
                            let mut branch_types = reachable
                                .iter()
                                .map(|branch| {
                                    branch.types.get(name).cloned().unwrap_or(Type::Unknown)
                                })
                                .collect::<Vec<_>>();
                            let first = branch_types.pop().unwrap_or(Type::Unknown);
                            *current = if branch_types.iter().all(|ty| ty == &first) {
                                first
                            } else {
                                // A later call must not reuse one branch's body
                                // summary for another branch's FunctionValue.
                                Type::Unknown
                            };
                        }
                    }
                    complete &= then_flow.complete && else_flow.complete;
                    effects.extend(then_flow.effects);
                    effects.extend(else_flow.effects);
                }
                Stmt::While { body, .. } | Stmt::For { body, .. } => {
                    let loop_flow = self.function_closure_effect_flow(
                        body,
                        outer_bindings,
                        environment.clone(),
                        summaries,
                    );
                    effects.extend(loop_flow.effects);
                    for (name, current) in environment.symbolic.iter_mut() {
                        if let Some(loop_value) = loop_flow.environment.symbolic.get(name) {
                            current.merge(loop_value);
                        }
                    }
                    for (name, current) in environment.types.iter_mut() {
                        if loop_flow.environment.types.get(name) != Some(current) {
                            *current = Type::Unknown;
                        }
                    }
                    complete = false;
                }
                Stmt::Try {
                    body,
                    catch_body,
                    finally_body,
                    ..
                } => {
                    for block in [
                        body.as_slice(),
                        catch_body.as_slice(),
                        finally_body.as_slice(),
                    ] {
                        let flow = self.function_closure_effect_flow(
                            block,
                            outer_bindings,
                            environment.clone(),
                            summaries,
                        );
                        effects.extend(flow.effects);
                    }
                    complete = false;
                }
                Stmt::Function(function) => {
                    let mut provenance = ClosureProvenance::empty();
                    match crate::runtime::interpreter::function_capture_names(function) {
                        Ok(names) => {
                            for name in names {
                                if let Some(captured) = environment.symbolic.get(&name) {
                                    provenance.merge(captured);
                                }
                            }
                        }
                        Err(_) => {
                            complete = false;
                            provenance.complete = false;
                        }
                    }
                    environment.locals.insert(function.name.clone());
                    environment
                        .symbolic
                        .insert(function.name.clone(), provenance);
                }
                Stmt::Expr { expr, .. } | Stmt::Print { value: expr, .. } => {
                    self.extend_expression_closure_effects(
                        expr,
                        outer_bindings,
                        &environment,
                        &mut effects,
                        &mut complete,
                        summaries,
                    );
                }
                Stmt::Return { value, .. } => {
                    if let Some(value) = value {
                        self.extend_expression_closure_effects(
                            value,
                            outer_bindings,
                            &environment,
                            &mut effects,
                            &mut complete,
                            summaries,
                        );
                    }
                    falls_through = false;
                }
                Stmt::Fail { value, .. } | Stmt::Panic { value, .. } => {
                    self.extend_expression_closure_effects(
                        value,
                        outer_bindings,
                        &environment,
                        &mut effects,
                        &mut complete,
                        summaries,
                    );
                    falls_through = false;
                }
                Stmt::Break { .. } | Stmt::Continue { .. } => falls_through = false,
                Stmt::CompoundAssign { value, .. } => {
                    self.extend_expression_closure_effects(
                        value,
                        outer_bindings,
                        &environment,
                        &mut effects,
                        &mut complete,
                        summaries,
                    );
                }
            }
        }
        ClosureEffectFlow {
            environment,
            effects,
            complete,
            falls_through,
        }
    }

    fn binding_name_and_type_by_id(&self, binding_id: BindingId) -> Option<(String, Type)> {
        self.scopes.iter().rev().find_map(|scope| {
            scope.iter().find_map(|(name, binding)| {
                (binding.binding_id == binding_id).then(|| (name.clone(), binding.ty.clone()))
            })
        })
    }

    fn type_may_contain_function_value(&self, ty: &Type) -> bool {
        self.type_graph_any(ty, |ty| {
            matches!(
                ty,
                Type::FunctionValue { .. }
                    | Type::DynamicObject
                    | Type::KuValue
                    | Type::Generic(_)
                    | Type::Unknown
            )
        })
    }

    /// Query owned payload types without following Rust call frames. Named
    /// layouts form a graph, so visit each struct/enum once per query; their
    /// namespaces stay separate even when the names happen to be identical.
    /// Function signatures are not payload edges and remain leaves.
    fn type_graph_any<'a>(&'a self, root: &'a Type, matches_leaf: impl Fn(&Type) -> bool) -> bool {
        enum Children<'a> {
            Sequence(std::slice::Iter<'a, Type>),
            Fields(std::collections::hash_map::Values<'a, String, Type>),
            Variants(std::iter::Flatten<std::collections::hash_map::Values<'a, String, Vec<Type>>>),
        }
        impl<'a> Iterator for Children<'a> {
            type Item = &'a Type;

            fn next(&mut self) -> Option<Self::Item> {
                match self {
                    Self::Sequence(types) => types.next(),
                    Self::Fields(types) => types.next(),
                    Self::Variants(types) => types.next(),
                }
            }
        }

        let mut ancestors = Vec::new();
        let mut structs = HashSet::new();
        let mut enums = HashSet::new();
        let mut current = Some(root);
        while let Some(ty) = current.take() {
            if matches_leaf(ty) {
                return true;
            }
            match ty {
                Type::Array(inner) | Type::Result(inner) | Type::Task(inner) => {
                    current = Some(inner.as_ref());
                    continue;
                }
                Type::Union(types) => ancestors.push(Children::Sequence(types.iter())),
                Type::Object(fields) => ancestors.push(Children::Fields(fields.values())),
                Type::Struct(name) if structs.insert(name.as_str()) => {
                    if let Some(layout) = self.structs.get(name) {
                        ancestors.push(Children::Fields(layout.fields.values()));
                    }
                }
                Type::Enum(name) if enums.insert(name.as_str()) => {
                    if let Some(layout) = self.enums.get(name) {
                        ancestors.push(Children::Variants(layout.variants.values().flatten()));
                    }
                }
                _ => {}
            }
            while let Some(children) = ancestors.last_mut() {
                if let Some(ty) = children.next() {
                    current = Some(ty);
                    break;
                }
                ancestors.pop();
            }
        }
        false
    }

    fn mark_initialized(&mut self, name: &str) {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(var) = scope.get_mut(name) {
                if let Some(facts) = &mut self.native_field_facts {
                    facts.invalidate_object_binding(var.binding_id);
                }
                // Reassigning the whole variable re-initializes every path.
                var.reinit(&[]);
                var.narrowed_type = None;
                return;
            }
        }
    }

    /// The type of a resolved movable place: the root variable's type projected
    /// through its static field path. `None` if the path leaves struct territory
    /// (which never happens for a place built by `classify_place`).
    /// True when `root` names a `catch` error binding (its struct-backed fields
    /// are movable, unlike a same-shaped user object literal).
    fn is_struct_backed_binding(&self, root: &str) -> bool {
        self.get_allow_moved(root, Span::default())
            .map(|var| var.struct_backed)
            .unwrap_or(false)
    }

    /// True when a field of the place `pp` is a movable struct field: `pp` is a
    /// struct value, or it is the error binding itself (whose fields are
    /// struct-backed at runtime).
    fn field_is_movable(&self, pp: &PlacePath) -> bool {
        matches!(self.place_type(pp), Some(Type::Struct(_)))
            || (pp.path.is_empty() && self.is_struct_backed_binding(&pp.root))
    }

    fn place_type(&self, place: &PlacePath) -> Option<Type> {
        let mut ty = self.get(&place.root, Span::default()).ok()?.ty;
        for field in &place.path {
            ty = match &ty {
                Type::Struct(name) => self.structs.get(name)?.fields.get(field)?.clone(),
                // A struct-backed object (a caught error, an HTTP request) projects
                // through its declared shape too, so `req.params` resolves to the
                // string map rather than stopping the walk.
                Type::Object(fields) => fields.get(field)?.clone(),
                _ => return None,
            };
        }
        Some(ty)
    }

    /// Classify what kind of place an expression denotes, for move analysis:
    ///   * `Movable` — a local variable or a chain of static struct fields rooted
    ///     at one. These support path-level partial move (and the C backend can
    ///     move-and-clear them).
    ///   * `Index` — an array element or an object field/index. The backend cannot
    ///     move-and-clear these, so moving an owned value here is rejected and an
    ///     explicit `.clone()` (or `take`/`remove`) is required.
    ///   * `Fresh` — a temporary that owns no other binding (a call result,
    ///     literal, constructor, or `.clone()`); moving it tracks nothing.
    fn classify_place(&self, expr: &Expr) -> PlaceClass {
        match &expr.kind {
            ExprKind::Variable(name) if self.contains(name) => PlaceClass::Movable(PlacePath {
                root: name.clone(),
                path: Vec::new(),
            }),
            ExprKind::Field { target, name } => {
                // `EnumName.Variant` is a constructor, not a projection.
                if let ExprKind::Variable(enum_name) = &target.kind {
                    if self.enums.contains_key(enum_name) {
                        return PlaceClass::Fresh;
                    }
                }
                match self.classify_place(target) {
                    PlaceClass::Movable(pp) => {
                        // A static field of a struct (or of the struct-backed catch
                        // error object) is a movable place. A field of a user object
                        // / string-map / dynamic object is a `KuObject` hash-map
                        // entry the backend cannot move-and-clear, so it is an Index
                        // place requiring `.clone()`.
                        if self.field_is_movable(&pp) {
                            let mut path = pp.path;
                            path.push(name.clone());
                            PlaceClass::Movable(PlacePath {
                                root: pp.root,
                                path,
                            })
                        } else {
                            self.container_read_class(self.place_type(&pp))
                        }
                    }
                    other => other,
                }
            }
            ExprKind::Index { target, .. } | ExprKind::OptionalField { target, .. } => {
                let container = match self.classify_place(target) {
                    PlaceClass::Movable(pp) => self.place_type(&pp),
                    _ => None,
                };
                self.container_read_class(container)
            }
            _ => PlaceClass::Fresh,
        }
    }

    /// How reading an element out of `container` behaves in the native backend.
    ///
    /// Array elements are returned by `ku_array_get_*` as a shallow copy that still
    /// aliases the container's buffer, so consuming one would double free — those
    /// are `Index` places and require an explicit `.clone()`. Object, string-map and
    /// dynamic-object lookups go through `ku_object_get_result` / `ku_http_map_get`,
    /// which `ku_value_clone` the entry, so the read already yields an independent
    /// value: consuming it moves nothing and is `Fresh`.
    fn container_read_class(&self, container: Option<Type>) -> PlaceClass {
        match container {
            Some(Type::Object(_)) | Some(Type::StringMap) | Some(Type::DynamicObject) => {
                PlaceClass::Fresh
            }
            Some(Type::String) => PlaceClass::Fresh,
            _ => PlaceClass::Index,
        }
    }

    /// The movable place an assignment target writes to, if it is a variable or a
    /// static struct-field chain. Assigning it re-initializes that path.
    fn assign_target_place(&self, target: &AssignTarget) -> Option<PlacePath> {
        match target {
            AssignTarget::Variable(name) if self.contains(name) => Some(PlacePath {
                root: name.clone(),
                path: Vec::new(),
            }),
            AssignTarget::Field { target, name } => match self.classify_place(target) {
                PlaceClass::Movable(pp) => self.field_is_movable(&pp).then(|| {
                    let mut path = pp.path;
                    path.push(name.clone());
                    PlacePath {
                        root: pp.root,
                        path,
                    }
                }),
                _ => None,
            },
            _ => None,
        }
    }

    /// Re-initialize the place `place` after an assignment to it (`user.name = x`
    /// makes `user.name` — and anything under it — live again).
    fn reinit_place(&mut self, place: &PlacePath) {
        for scope in self.scopes.iter_mut().rev() {
            if let Some(var) = scope.get_mut(&place.root) {
                var.reinit(&place.path);
                if place.path.is_empty() {
                    var.narrowed_type = None;
                }
                return;
            }
        }
    }

    /// Reject reading `place` unless it is FULLY live: neither the place, nor an
    /// ancestor, nor any descendant of it was moved. Used where the whole value is
    /// consumed as a unit (e.g. `.clone()`), which a partial move invalidates.
    fn check_place_fully_live(&self, place: &PlacePath, span: Span) -> KuResult<()> {
        if let Ok(var) = self.get_allow_moved(&place.root, span) {
            if let Some(mark) = var.read_block(&place.path) {
                return Err(var.with_move_origin(
                    read_of_moved_error(&place.root, &place.path, mark, span),
                    &place.path,
                ));
            }
        }
        Ok(())
    }

    /// Reject reading `place` when the exact path or an ancestor of it was moved
    /// out (its value is gone). A moved descendant does not block — reading a
    /// sibling field, or resolving an intermediate projection base, stays legal.
    fn check_place_readable(&self, place: &PlacePath, span: Span) -> KuResult<()> {
        let Ok(var) = self.get_allow_moved(&place.root, span) else {
            return Ok(());
        };
        for (q, state) in &var.moves {
            if path_is_prefix(q, &place.path) {
                return Err(var.with_move_origin(
                    read_of_moved_error(&place.root, &place.path, state.mark, span),
                    &place.path,
                ));
            }
        }
        Ok(())
    }

    /// Record that the movable place `place` has been moved out. Enforces the
    /// closure capture boundary (E0904) on the root and that the place is still
    /// live (a double move / move-through-moved-parent is rejected).
    fn record_move(&mut self, place: &PlacePath, span: Span) -> KuResult<()> {
        // Only the native async PG capture path freezes this move-only pool.
        // The existing shared graph identifies the original lexical binding;
        // an unrelated same-named local or ordinary pool call is unaffected.
        if let Ok(binding) = self.get_allow_moved(&place.root, span) {
            if matches!(&binding.ty, Type::Native(name) if name == metadata::PG_CLIENT) {
                self.reject_http_shared_write(binding.binding_id, span)?;
            }
        }
        self.reject_readonly_capture_move(place, span)?;
        let boundary = self.closure_capture_boundaries.last().copied();
        for (index, scope) in self.scopes.iter_mut().enumerate().rev() {
            if let Some(var) = scope.get_mut(&place.root) {
                if let Some(boundary) = boundary {
                    if index < boundary {
                        return Err(KuError::runtime(
                            format!(
                                "cannot move captured owned value '{}' out of a closure; use '{}.clone()'",
                                place.root, place.root
                            ),
                            span,
                        ));
                    }
                }
                if var.captured {
                    return Err(KuError::runtime(
                        format!(
                            "cannot move '{}': a closure captured it, and the closure reads the same value; use '{}.clone()'",
                            place.root, place.root
                        ),
                        span,
                    ));
                }
                if var.read_block(&place.path).is_some() {
                    return Err(var.with_move_origin(
                        move_of_moved_error(&place.root, &place.path, span),
                        &place.path,
                    ));
                }
                var.mark_moved(place.path.clone(), MoveMark::Moved, span);
                return Ok(());
            }
        }
        Ok(())
    }

    fn consume_expr(&mut self, expr: &Expr) -> KuResult<Type> {
        let ty = self.check_expr(expr)?;
        self.consume_checked_expr(expr, ty)
    }

    fn consume_checked_expr(&mut self, expr: &Expr, ty: Type) -> KuResult<Type> {
        if let Some(root) = self.borrowed_expr_root(expr) {
            if self.is_owned_type(&ty) || matches!(ty, Type::Generic(_) | Type::Unknown) {
                return Err(KuError::runtime(format!("cannot move out of borrowed value rooted at '{root}'; use '.clone()' to create an owned value"), expr.span));
            }
        }
        if !self.is_owned_type(&ty) {
            // Copy types (int/float/bool/null) and other non-owned reads never
            // move, whatever place they come from.
            return Ok(ty);
        }
        match self.classify_place(expr) {
            PlaceClass::Movable(place) => self.record_move(&place, expr.span)?,
            PlaceClass::Index => return Err(index_move_error(expr.span)),
            PlaceClass::Fresh => {}
        }
        Ok(ty)
    }

    fn set_parameter_mode(&mut self, name: &str, mode: ParamMode) {
        if let Some(binding) = self.scopes.last_mut().and_then(|scope| scope.get_mut(name)) {
            binding.borrowed = mode == ParamMode::View;
        }
    }

    fn borrowed_expr_root(&self, expr: &Expr) -> Option<String> {
        if let ExprKind::TryUnwrap { expr: inner } = &expr.kind {
            return self.borrowed_expr_root(inner);
        }
        let root = expr_root_variable(expr)?;
        self.get_allow_moved(root, expr.span)
            .ok()?
            .borrowed
            .then(|| root.to_string())
    }

    fn reject_borrowed_captures(&self, names: &HashSet<String>, span: Span) -> KuResult<()> {
        let mut names = names.iter().collect::<Vec<_>>();
        names.sort();
        for name in names {
            if self
                .get_allow_moved(name, span)
                .is_ok_and(|binding| binding.borrowed)
            {
                return Err(KuError::runtime(format!("borrowed value escapes current call: cannot capture borrowed parameter '{name}'; clone into an owned local first"), span));
            }
        }
        Ok(())
    }

    fn check_call_borrow_conflicts(
        &self,
        args: &[Expr],
        params: &[FunctionValueParam],
        span: Span,
        callee: Option<&Expr>,
    ) -> KuResult<()> {
        ensure_argument_scan_depth(args)?;
        let modes = params.iter().map(|param| param.mode).collect::<Vec<_>>();
        let mut uses = HashMap::<String, u8>::new();
        for (arg, mode) in args.iter().zip(&modes) {
            self.collect_argument_uses(arg, *mode, &mut uses);
            self.collect_callback_mutation_uses(arg, &mut uses);
        }
        if let Some(callee) = callee {
            self.collect_callback_mutation_uses(callee, &mut uses);
        }
        self.reject_conflicting_argument_uses(&uses, span)
    }

    fn check_argument_modes_conflicts(
        &self,
        args: &[Expr],
        modes: &[ParamMode],
        span: Span,
    ) -> KuResult<()> {
        ensure_argument_scan_depth(args)?;
        let mut uses = HashMap::<String, u8>::new();
        for (arg, mode) in args.iter().zip(modes) {
            self.collect_argument_uses(arg, *mode, &mut uses);
        }
        self.reject_conflicting_argument_uses(&uses, span)
    }

    fn reject_conflicting_argument_uses(
        &self,
        uses: &HashMap<String, u8>,
        span: Span,
    ) -> KuResult<()> {
        if let Some(root) = uses
            .iter()
            .filter(|(_, usage)| **usage & 1 != 0 && **usage & 6 != 0)
            .map(|(root, _)| root)
            .min()
        {
            return Err(KuError::runtime(format!("borrow conflicts with move or mutation in the same call for '{root}'; evaluate arguments into separate owned locals first"), span));
        }
        Ok(())
    }

    /// Root-level aliasing is deliberately conservative. Nested argument calls
    /// keep their own parameter modes, and captured callables are considered
    /// potentially mutating the bindings they can reach.
    fn collect_argument_uses(&self, expr: &Expr, mode: ParamMode, uses: &mut HashMap<String, u8>) {
        self.collect_argument_uses_inner(expr, mode, true, uses);
    }

    fn collect_evaluation_uses(
        &self,
        expr: &Expr,
        mode: ParamMode,
        uses: &mut HashMap<String, u8>,
    ) {
        self.collect_argument_uses_inner(expr, mode, false, uses);
    }

    fn collect_argument_uses_inner(
        &self,
        expr: &Expr,
        mode: ParamMode,
        retain_borrow: bool,
        uses: &mut HashMap<String, u8>,
    ) {
        if let Some(root) = expr_root_variable(expr) {
            if let Some(ty) = self.argument_place_type(expr) {
                if (mode == ParamMode::Owned || retain_borrow)
                    && (self.is_owned_type(&ty) || matches!(ty, Type::Generic(_) | Type::Unknown))
                {
                    *uses.entry(root.to_string()).or_default() |=
                        if mode == ParamMode::View { 1 } else { 2 };
                }
            }
            self.collect_projection_index_uses(expr, uses);
            return;
        }
        match &expr.kind {
            ExprKind::Literal(Literal::TemplateString(raw)) => {
                if let Ok(parts) = template_interpolations(raw, expr.span) {
                    for part in parts {
                        if let Ok(tokens) = crate::lexer::Lexer::new(&part.source).tokenize() {
                            if let Ok(interpolation) =
                                crate::parser::Parser::new(tokens).parse_expression_only()
                            {
                                if ensure_argument_scan_depth(std::slice::from_ref(&interpolation))
                                    .is_ok()
                                {
                                    self.collect_evaluation_uses(
                                        &interpolation,
                                        ParamMode::View,
                                        uses,
                                    );
                                }
                            }
                        }
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                let modes = match &callee.kind {
                    ExprKind::Variable(name) => self
                        .functions
                        .get(name)
                        .map(|f| f.value_params.iter().map(|p| p.mode).collect::<Vec<_>>())
                        .or_else(|| {
                            self.get_allow_moved(name, callee.span)
                                .ok()
                                .and_then(|binding| match binding.ty {
                                    Type::FunctionValue { params, .. } => {
                                        Some(params.iter().map(|p| p.mode).collect())
                                    }
                                    _ => None,
                                })
                        })
                        .or_else(|| {
                            if name == input::NAME {
                                Some(vec![ParamMode::View; args.len()])
                            } else {
                                metadata::builtin_signature(name).map(|s| s.arg_modes)
                            }
                        }),
                    ExprKind::Field { target, name } => {
                        self.collect_method_argument_uses(target, name, args.len(), uses)
                    }
                    _ => None,
                };
                // Resolved builtin methods (including clone) do not carry a
                // user closure capture graph. A field with an unresolved method
                // signature may still be a stored callback and must be checked.
                if !matches!(callee.kind, ExprKind::Field { .. }) || modes.is_none() {
                    self.collect_callback_mutation_uses(callee, uses);
                }
                for (index, argument) in args.iter().enumerate() {
                    self.collect_evaluation_uses(
                        argument,
                        modes
                            .as_ref()
                            .and_then(|m| m.get(index))
                            .copied()
                            .unwrap_or(ParamMode::Owned),
                        uses,
                    );
                    self.collect_callback_mutation_uses(argument, uses);
                }
            }
            ExprKind::Binary { left, right, .. } => {
                self.collect_evaluation_uses(left, ParamMode::View, uses);
                self.collect_evaluation_uses(right, ParamMode::View, uses);
            }
            ExprKind::Unary { expr, .. } => {
                self.collect_evaluation_uses(expr, ParamMode::View, uses)
            }
            ExprKind::TryUnwrap { expr } | ExprKind::Await(expr) => {
                self.collect_evaluation_uses(expr, ParamMode::Owned, uses)
            }
            ExprKind::Array(values) => {
                for value in values {
                    self.collect_evaluation_uses(value, ParamMode::Owned, uses);
                }
            }
            ExprKind::StructLiteral { fields, .. } | ExprKind::ObjectLiteral { fields } => {
                for (_, value) in fields {
                    self.collect_evaluation_uses(value, ParamMode::Owned, uses);
                }
            }
            ExprKind::Match { value, arms } => {
                self.collect_evaluation_uses(value, ParamMode::Owned, uses);
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        self.collect_evaluation_uses(guard, ParamMode::View, uses);
                    }
                    self.collect_evaluation_uses(&arm.value, mode, uses);
                }
            }
            ExprKind::Field { target, .. } | ExprKind::OptionalField { target, .. } => {
                self.collect_evaluation_uses(target, ParamMode::View, uses)
            }
            ExprKind::Index { target, index } => {
                self.collect_evaluation_uses(target, ParamMode::View, uses);
                self.collect_evaluation_uses(index, ParamMode::View, uses);
            }
            _ => {}
        }
    }

    fn argument_place_type(&self, expr: &Expr) -> Option<Type> {
        match &expr.kind {
            ExprKind::Variable(name) => self
                .get_allow_moved(name, expr.span)
                .ok()
                .map(|binding| binding.ty),
            ExprKind::Field { target, name } | ExprKind::OptionalField { target, name } => {
                match self.argument_place_type(target)? {
                    Type::Struct(struct_name) => {
                        self.structs.get(&struct_name)?.fields.get(name).cloned()
                    }
                    Type::Object(fields) => fields.get(name).cloned(),
                    Type::Array(_) | Type::String if name == "len" => Some(Type::Int),
                    _ => Some(Type::Unknown),
                }
            }
            ExprKind::Index { target, .. } => match self.argument_place_type(target)? {
                Type::Array(element) => Some(*element),
                Type::String | Type::StringMap => Some(Type::String),
                _ => Some(Type::Unknown),
            },
            _ => None,
        }
    }

    /// A callable passed into another function may be invoked during that call.
    /// Its capture graph therefore participates in argument alias checking.
    /// Unknown function values cannot prove disjointness from other owned roots.
    fn collect_callback_mutation_uses(&self, expr: &Expr, uses: &mut HashMap<String, u8>) {
        let may_hold_callback = matches!(expr.kind, ExprKind::Function { .. })
            || self
                .argument_place_type(expr)
                .is_some_and(|ty| self.type_may_contain_function_value(&ty));
        if !may_hold_callback {
            return;
        }
        let callback_root = expr_root_variable(expr);
        let callback_binding =
            callback_root.and_then(|name| self.get_allow_moved(name, expr.span).ok());
        // A container's complete union is a safe upper bound on the captures
        // of any selected function field/element. We need disjointness, not an
        // exact selected-function identity; do not discard that known evidence.
        let provenance = callback_binding
            .as_ref()
            .map(|binding| binding.closure_provenance.clone())
            .unwrap_or_else(|| self.expression_closure_provenance(expr));
        let callback_binding_id = callback_binding.map(|binding| binding.binding_id);
        for scope in &self.scopes {
            for (name, binding) in scope {
                let reachable = provenance.dependencies.iter().any(|dependency| {
                    self.closure_dependency_reaches(
                        *dependency,
                        binding.binding_id,
                        &mut HashSet::new(),
                    )
                });
                let unknown_alias = !provenance.complete
                    && callback_root != Some(name.as_str())
                    // Loans received as parameters were checked against the
                    // callback capture graph at the caller boundary. Reborrow
                    // preserves that contract. An older unknown callback also
                    // cannot capture a fresh owned local created afterwards.
                    && !binding.borrowed
                    && callback_binding_id.is_none_or(|callback| binding.binding_id < callback)
                    && (self.is_owned_type(&binding.ty)
                        || matches!(binding.ty, Type::Generic(_) | Type::Unknown));
                if reachable || unknown_alias {
                    *uses.entry(name.clone()).or_default() |= 4;
                }
            }
        }
    }

    fn collect_projection_index_uses(&self, expr: &Expr, uses: &mut HashMap<String, u8>) {
        match &expr.kind {
            ExprKind::Index { target, index } => {
                self.collect_evaluation_uses(index, ParamMode::View, uses);
                self.collect_projection_index_uses(target, uses);
            }
            ExprKind::Field { target, .. } | ExprKind::OptionalField { target, .. } => {
                self.collect_projection_index_uses(target, uses);
            }
            _ => {}
        }
    }

    fn collect_method_argument_uses(
        &self,
        target: &Expr,
        name: &str,
        count: usize,
        uses: &mut HashMap<String, u8>,
    ) -> Option<Vec<ParamMode>> {
        if let ExprKind::Variable(module) = &target.kind {
            if !self.contains(module) {
                if let Some(signature) = metadata::dotted_signature(module, name) {
                    return Some(metadata::argument_modes(&signature.name, count));
                }
            }
        }
        if name == "clone" {
            self.collect_evaluation_uses(target, ParamMode::View, uses);
            return Some(Vec::new());
        }
        let signature = match self.argument_place_type(target) {
            Some(Type::String) => metadata::dotted_signature("string", name),
            Some(Type::Array(_)) => metadata::dotted_signature("array", name),
            Some(Type::Object(_) | Type::StringMap | Type::DynamicObject) => {
                metadata::dotted_signature("object", name)
            }
            Some(Type::KuValue) => metadata::dotted_signature("kuvalue", name),
            Some(Type::Native(native)) => match native.as_str() {
                metadata::PG_CLIENT => metadata::dotted_signature("pg_client", name),
                metadata::PG_RESULT => metadata::dotted_signature("pg_result", name),
                metadata::MYSQL_CLIENT | metadata::MYSQL_RESULT => {
                    metadata::mysql_method_signature(&native, name)
                }
                metadata::REDIS_CLIENT => metadata::redis_client_method_signature(name),
                metadata::BYTES => metadata::bytes_method_signature(name),
                metadata::NET_CLIENT => metadata::net_client_method_signature(name),
                _ => None,
            },
            _ => None,
        };
        if let Some(signature) = signature {
            self.collect_evaluation_uses(target, signature.arg_modes[0], uses);
            Some(signature.arg_modes.into_iter().skip(1).collect())
        } else {
            self.collect_evaluation_uses(target, ParamMode::View, uses);
            None
        }
    }

    /// The declared type of `obj["key"]` when both the object's shape and the key
    /// are known statically. `Type::DynamicObject` and computed keys stay unknown.
    fn static_index_element_type(&mut self, expr: &Expr) -> Option<Type> {
        let ExprKind::Index { target, index } = &expr.kind else {
            return None;
        };
        let ExprKind::Literal(Literal::String(key)) = &index.kind else {
            return None;
        };
        let Type::Object(fields) = self.check_expr(target).ok()? else {
            return None;
        };
        fields.get(key.as_str()).cloned()
    }

    fn consume_await_task_expr(&mut self, expr: &Expr, await_span: Span) -> KuResult<Type> {
        if let ExprKind::Variable(name) = &expr.kind {
            let var = self.get_allow_moved(name, expr.span)?;
            if var.whole_move().is_some() && matches!(var.ty, Type::Task(_)) {
                return Err(KuError::runtime(
                    format!("task '{name}' has already been awaited"),
                    await_span,
                ));
            }
        }
        self.consume_expr(expr)
    }

    fn is_owned_type(&self, ty: &Type) -> bool {
        let mut ancestors: Vec<std::slice::Iter<'_, Type>> = Vec::new();
        let mut current = Some(ty);
        while let Some(ty) = current.take() {
            match ty {
                Type::String
                | Type::Array(_)
                | Type::Object(_)
                | Type::StringMap
                | Type::DynamicObject
                | Type::KuValue
                // A native handle owns a C resource; it must be move-tracked and dropped.
                | Type::Native(_)
                | Type::Result(_)
                | Type::Task(_)
                // Calling a function value reads it; passing it follows its parameter mode.
                | Type::FunctionValue { .. } => return true,
                // A defined aggregate already owns storage regardless of its
                // payload types. Walking those types first cannot alter the
                // answer and used to recurse through long named enum chains.
                Type::Struct(name) if self.structs.contains_key(name) => return true,
                Type::Enum(name) if self.enums.contains_key(name) => return true,
                Type::Union(types) if !types.is_empty() => ancestors.push(types.iter()),
                _ => {}
            }
            while let Some(types) = ancestors.last_mut() {
                if let Some(ty) = types.next() {
                    current = Some(ty);
                    break;
                }
                ancestors.pop();
            }
        }
        false
    }

    /// Native handles are move-only even when nested inside another owned value.
    fn type_contains_native_resource(&self, ty: &Type) -> bool {
        // `bytes` is an ordinary cloneable owned value. Other native types
        // carry external resource identity and remain move-only, including
        // when nested inside arrays/results/user aggregates.
        self.type_graph_any(
            ty,
            |ty| matches!(ty, Type::Native(name) if name != metadata::BYTES),
        )
    }

    /// The move state after a loop, joining every way it can exit: running zero
    /// times (`before`), falling through / the condition going false (`end`), and
    /// each `break` point. A value moved on any reachable exit is (maybe) moved
    /// after the loop.
    fn after_loop_state(
        &self,
        before: Vec<HashMap<String, VarType>>,
        end: Vec<HashMap<String, VarType>>,
        breaks: Vec<Vec<HashMap<String, VarType>>>,
    ) -> Vec<HashMap<String, VarType>> {
        let mut exits = vec![before.clone(), end];
        exits.extend(breaks);
        merge_moved_scope_paths(before, &exits)
    }

    /// The move state at the top of a loop iteration. A loop with a back-edge can
    /// carry a move from one iteration into the next, so any owned value moved in
    /// the body is `MaybeMoved` at the top; the authoritative pass then rejects a
    /// use before re-initialization (a loop-carried move) but accepts a value that
    /// the body re-initializes at the top before using it. A loop that cannot
    /// iterate (no back-edge) keeps the pre-loop state.
    ///
    /// For while, the header is before the condition, which is included in every
    /// speculative transfer. For for, there is no repeated condition expression.
    /// This runs a throwaway condition/body pass to discover its moves; its scope
    /// mutations are rolled back and its errors ignored (the authoritative pass
    /// re-checks the body and surfaces any real error).
    fn compute_loop_top(
        &mut self,
        before: &[HashMap<String, VarType>],
        condition: Option<&Expr>,
        body: &[Stmt],
        loop_var: Option<(&str, &Type, &ClosureProvenance)>,
        span: Span,
    ) -> Vec<HashMap<String, VarType>> {
        // With no outer bindings there is no loop-carried owner/provenance to
        // discover. The authoritative pass still checks the entire body. This
        // avoids doubling the work at every level of a pure nested loop.
        if self.loop_analysis_exhausted.is_some()
            || before.iter().all(HashMap::is_empty)
            || !loop_body_has_backedge(body)
        {
            return before.to_vec();
        }
        let saved_scopes = self.scopes.clone();
        // This is a speculative ownership pass. Abrupt exits are recorded by the
        // authoritative pass below, not by this throwaway scan.
        let saved_try_exit_collectors = std::mem::take(&mut self.try_exit_collectors);
        let saved_next_binding_id = self.next_binding_id;
        let saved_next_function_body_id = self.next_function_body_id;
        let saved_body_bindings = self.function_body_outer_bindings.clone();
        let outer_binding_count = before.iter().map(HashMap::len).sum::<usize>();
        // Each iteration can add at least one edge along a simple BindingId path;
        // N+2 passes therefore cover an N-node chain. The hard cap prevents an
        // adversarial body from multiplying full checker passes without bound.
        let max_iterations = outer_binding_count.saturating_add(2).clamp(2, 128);
        let mut top = before.to_vec();
        let mut converged = false;
        for _ in 0..max_iterations {
            if self.charge_loop_analysis(span).is_err() {
                break;
            }
            // Speculative locals and closure bodies must receive the same ids on
            // every pass; otherwise Type/body-id churn would prevent convergence.
            self.next_binding_id = saved_next_binding_id;
            self.next_function_body_id = saved_next_function_body_id;
            self.function_body_outer_bindings = saved_body_bindings.clone();
            let candidate = self.speculative_loop_transfer(before, &top, condition, body, loop_var);
            if self.loop_analysis_exhausted.is_some() {
                break;
            }
            if candidate == top {
                top = candidate;
                converged = true;
                break;
            }
            top = candidate;
        }
        if !converged && self.loop_analysis_exhausted.is_none() {
            // Fail closed after the explicit budget: every function-capable loop
            // binding may reach every other one. The authoritative pass then
            // reports E0904 at the first write that could close such a cycle.
            let possible_targets = top
                .iter()
                .flat_map(|scope| scope.values())
                .filter(|binding| self.type_may_contain_function_value(&binding.ty))
                .map(|binding| binding.binding_id)
                .collect::<HashSet<_>>();
            for binding in top.iter_mut().flat_map(|scope| scope.values_mut()) {
                if self.type_may_contain_function_value(&binding.ty) {
                    binding
                        .closure_provenance
                        .dependencies
                        .extend(possible_targets.iter().copied());
                    binding.closure_provenance.complete = false;
                }
            }
        }
        self.scopes = saved_scopes;
        self.try_exit_collectors = saved_try_exit_collectors;
        top
    }

    fn speculative_loop_transfer(
        &mut self,
        before: &[HashMap<String, VarType>],
        iteration_top: &[HashMap<String, VarType>],
        condition: Option<&Expr>,
        body: &[Stmt],
        loop_var: Option<(&str, &Type, &ClosureProvenance)>,
    ) -> Vec<HashMap<String, VarType>> {
        self.scopes = iteration_top.to_vec();
        self.loop_analysis_depth += 1;
        // Evaluate in the outer scope: a typed body-local shadow must not stand
        // in for the original binding consumed by the next condition. The
        // surrounding compute_loop_top already isolated try-exit collectors.
        if let Some(condition) = condition {
            if self.charge_loop_analysis(condition.span).is_ok() {
                let _ = self.expect_condition(condition, condition.span);
                self.apply_nullable_condition(condition, true);
            }
        }
        self.push_scope();
        if let Some((name, ty, provenance)) = loop_var {
            let _ = self.define(name.to_string(), ty.clone(), true, Span::default());
            let _ = self.set_closure_provenance(name, provenance.clone(), Span::default());
        }
        // The scan must run inside a loop context: without it `break`/`continue`
        // fail as "outside loop", hiding ownership changes after those exits.
        self.loop_depth += 1;
        self.loop_break_states.push(Vec::new());
        self.loop_continue_states.push(Vec::new());
        for stmt in body {
            // Errors are surfaced by the authoritative pass. Continue scanning so
            // an earlier speculative error cannot hide later graph edges.
            let _ = self.check_stmt(stmt);
            if self.loop_analysis_exhausted.is_some() || stmt_stops_fallthrough(stmt) {
                break;
            }
        }
        self.loop_analysis_depth -= 1;
        self.loop_break_states.pop();
        let continues = self.loop_continue_states.pop().unwrap_or_default();
        self.loop_depth -= 1;
        self.pop_scope();
        let mut top = before.to_vec();
        // In particular, an if whose arms both break/return/continue has no
        // fallthrough. Its restored pre-if scopes are not a real backedge.
        if loop_block_flow(body).fallthrough {
            top = merge_moved_scopes(before.to_vec(), top, self.scopes.clone());
        }
        for state in continues {
            top = merge_moved_scopes(before.to_vec(), top, state);
        }
        top
    }

    fn check_loop_analysis_budget(&self) -> KuResult<()> {
        match self.loop_analysis_exhausted {
            Some(span) => Err(KuError::runtime(
                "maximum check work exceeded; loop ownership analysis budget exhausted",
                span,
            )),
            None => Ok(()),
        }
    }

    fn charge_loop_analysis(&mut self, span: Span) -> KuResult<()> {
        self.check_loop_analysis_budget()?;
        if let Some(remaining) = self.loop_analysis_remaining.checked_sub(1) {
            self.loop_analysis_remaining = remaining;
            Ok(())
        } else {
            // Sticky: an ignored speculative diagnostic cannot admit a partial
            // ownership result, and unwinding nested loops never refills it.
            self.loop_analysis_exhausted = Some(span);
            self.check_loop_analysis_budget()
        }
    }

    #[allow(dead_code)]
    fn reject_loop_carried_moves(
        &self,
        before: &[HashMap<String, VarType>],
        span: Span,
    ) -> KuResult<()> {
        for (before_scope, after_scope) in before.iter().zip(&self.scopes) {
            for (name, before_var) in before_scope {
                let Some(after_var) = after_scope.get(name) else {
                    continue;
                };
                if !before_var.any_moved()
                    && after_var.any_moved()
                    && self.is_owned_type(&before_var.ty)
                {
                    return Err(KuError::runtime(
                        format!(
                            "cannot move outer owned value '{name}' from a loop body because a later iteration would reuse a moved value; use '{name}.clone()' or reinitialize it on every path"
                        ),
                        span,
                    ));
                }
            }
        }
        Ok(())
    }

    fn readonly_capture_for_outer_binding(&self, name: &str) -> Option<ReadonlyCapture> {
        let capture = self.readonly_capture?;
        if capture.owner != "http handler" {
            return self
                .scopes
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, scope)| scope.contains_key(name).then_some(index))
                .filter(|index| *index < capture.boundary)
                .map(|_| capture);
        }
        let binding_id = self
            .scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))?
            .binding_id;
        // A replay scope is physically inside the handler but contains the
        // original binding identity. Local homonyms have fresh identities.
        self.scopes[..capture.boundary]
            .iter()
            .any(|scope| {
                scope
                    .get(name)
                    .is_some_and(|binding| binding.binding_id == binding_id)
            })
            .then_some(capture)
    }

    fn reject_readonly_capture_assignment(&self, name: &str, span: Span) -> KuResult<()> {
        if let Ok(binding) = self.get_allow_moved(name, span) {
            self.reject_http_shared_write(binding.binding_id, span)?;
        }
        if self
            .get_allow_moved(name, span)
            .is_ok_and(|binding| binding.borrowed)
        {
            return Err(KuError::runtime(
                format!("cannot modify through borrowed parameter '{name}'"),
                span,
            ));
        }
        if let Some(capture) = self.readonly_capture_for_outer_binding(name) {
            return Err(KuError::runtime(
                format!("{} cannot modify captured variable '{name}'", capture.owner),
                span,
            ));
        }
        Ok(())
    }

    fn reject_readonly_capture_move(&self, place: &PlacePath, span: Span) -> KuResult<()> {
        if let Some(capture) = self.readonly_capture_for_outer_binding(&place.root) {
            return Err(KuError::runtime(
                format!(
                    "{} cannot move captured owned value '{}'",
                    capture.owner,
                    place_display(&place.root, &place.path)
                ),
                span,
            ));
        }
        Ok(())
    }

    fn reject_readonly_http_native_capture_read(&self, expr: &Expr, ty: &Type) -> KuResult<()> {
        let Type::Native(native) = ty else {
            return Ok(());
        };
        if native != metadata::PG_RESULT && native != metadata::MYSQL_RESULT {
            return Ok(());
        }
        let Some(root) = expr_root_variable(expr) else {
            return Ok(());
        };
        let Some(capture) = self.readonly_capture_for_outer_binding(root) else {
            return Ok(());
        };
        if capture.owner != "http handler" {
            return Ok(());
        }
        Err(KuError::runtime(
            format!(
                "http handler cannot share captured native resource '{}' across concurrent workers; keep only a pooled client outside the handler and create each result inside the handler",
                type_name(ty)
            ),
            expr.span,
        ))
    }

    /// HTTP control calls are not assignments, but route handlers execute later
    /// on concurrent workers. Reject them throughout the handler's reachable call
    /// tree: captured controls race the live server, while per-request controls
    /// can leak servers/sockets or block a worker.
    fn reject_http_handler_control_call(
        &self,
        target: &Expr,
        target_type: &Type,
        method: &str,
        span: Span,
    ) -> KuResult<()> {
        let resource = if is_http_service_type(target_type) {
            "service"
        } else if is_http_listener_type(target_type) {
            "listener"
        } else {
            return Ok(());
        };
        let Some(capture) = self.readonly_capture else {
            return Ok(());
        };
        if capture.owner != "http handler" {
            return Ok(());
        }
        if let Some(root) = expr_root_variable(target) {
            if self.readonly_capture_for_outer_binding(root).is_some() {
                return Err(KuError::runtime(
                    format!(
                        "http handler cannot call '{method}' on captured http {resource} rooted at '{root}'; handlers cannot modify, start, run, or close captured services/listeners"
                    ),
                    span,
                ));
            }
        }
        Err(KuError::runtime(
            format!(
                "http handler cannot call '{method}' on http {resource}; HTTP control-plane calls are forbidden in handlers because they can mutate server lifecycle, leak per-request resources, or block a worker"
            ),
            span,
        ))
    }
}

#[derive(Debug, Clone, Copy)]
struct ReadonlyCapture {
    boundary: usize,
    owner: &'static str,
}

/// Call alias scanning happens before argument type checking. Bound its
/// traversal independently so a long left-associated expression or projection
/// cannot recurse past the checker's normal expression-depth limit.
fn ensure_argument_scan_depth(args: &[Expr]) -> KuResult<()> {
    let mut pending = args.iter().map(|expr| (expr, 1usize)).collect::<Vec<_>>();
    while let Some((expr, depth)) = pending.pop() {
        if depth > MAX_CHECK_DEPTH {
            return Err(KuError::runtime(
                "maximum check depth exceeded; expression is too deeply nested",
                expr.span,
            ));
        }
        let next = depth + 1;
        match &expr.kind {
            ExprKind::Unary { expr, .. } | ExprKind::TryUnwrap { expr } | ExprKind::Await(expr) => {
                pending.push((expr, next))
            }
            ExprKind::Binary { left, right, .. } => {
                pending.push((left, next));
                pending.push((right, next));
            }
            ExprKind::Call { callee, args } => {
                pending.push((callee, next));
                pending.extend(args.iter().map(|arg| (arg, next)));
            }
            ExprKind::Index { target, index } => {
                pending.push((target, next));
                pending.push((index, next));
            }
            ExprKind::Field { target, .. } | ExprKind::OptionalField { target, .. } => {
                pending.push((target, next))
            }
            ExprKind::Array(values) => pending.extend(values.iter().map(|value| (value, next))),
            ExprKind::StructLiteral { fields, .. } | ExprKind::ObjectLiteral { fields } => {
                pending.extend(fields.iter().map(|(_, value)| (value, next)))
            }
            ExprKind::Match { value, arms } => {
                pending.push((value, next));
                for arm in arms {
                    if let Some(guard) = &arm.guard {
                        pending.push((guard, next));
                    }
                    pending.push((&arm.value, next));
                }
            }
            ExprKind::Literal(_) | ExprKind::Variable(_) | ExprKind::Function { .. } => {}
        }
    }
    Ok(())
}

fn expr_root_variable(expr: &Expr) -> Option<&str> {
    match &expr.kind {
        ExprKind::Variable(name) => Some(name),
        ExprKind::Field { target, .. }
        | ExprKind::OptionalField { target, .. }
        | ExprKind::Index { target, .. } => expr_root_variable(target),
        _ => None,
    }
}

fn expect_arg_count(name: &str, actual: usize, expected: usize, span: Span) -> KuResult<()> {
    if actual == expected {
        Ok(())
    } else {
        Err(KuError::runtime(
            format!("function '{name}' expects {expected} arguments but got {actual}"),
            span,
        ))
    }
}

fn reject_duplicate_function_value_params(params: &[FunctionParam]) -> KuResult<()> {
    let mut seen = HashSet::new();
    for param in params {
        if !seen.insert(&param.name) {
            return Err(KuError::runtime(
                format!("duplicate function value parameter '{}'", param.name),
                param.span,
            ));
        }
    }
    Ok(())
}

/// Check each nominal type's fields once its dependencies are known. The
/// original AST and field order are also used by the interpreter and backends.
fn aggregate_declaration_order(items: &[Item]) -> KuResult<Vec<&Item>> {
    let declarations = items
        .iter()
        .filter_map(|item| match item {
            Item::Struct(decl) => Some((decl.name.as_str(), decl.span, item)),
            Item::Enum(decl) => Some((decl.name.as_str(), decl.span, item)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let by_name = declarations
        .iter()
        .enumerate()
        .map(|(index, (name, _, _))| (*name, index))
        .collect::<HashMap<_, _>>();
    let mut unresolved = vec![0usize; declarations.len()];
    let mut dependents = vec![Vec::new(); declarations.len()];

    for (index, (_, _, item)) in declarations.iter().enumerate() {
        let mut pending: Vec<(&TypeName, Span)> = match item {
            Item::Struct(decl) => decl
                .fields
                .iter()
                .filter_map(|p| p.ty.as_ref().map(|ty| (ty, p.span)))
                .collect(),
            Item::Enum(decl) => decl
                .variants
                .iter()
                .flat_map(|variant| &variant.fields)
                .filter_map(|p| p.ty.as_ref().map(|ty| (ty, p.span)))
                .collect(),
            _ => unreachable!("only aggregate declarations were collected"),
        };
        while let Some((ty, span)) = pending.pop() {
            match ty {
                TypeName::Custom(name) => {
                    // Other names (including built-ins) are resolved by the
                    // normal field checker at the original field's span.
                    if let Some(&dependency) = by_name.get(name.as_str()) {
                        unresolved[index] += 1;
                        dependents[dependency].push((index, span));
                    }
                }
                TypeName::Array(inner) | TypeName::Result(inner) => pending.push((inner, span)),
                TypeName::Union(arms) => pending.extend(arms.iter().map(|ty| (ty, span))),
                TypeName::Function {
                    params,
                    return_type,
                    ..
                } => {
                    pending.extend(params.iter().map(|ty| (ty, span)));
                    pending.push((return_type, span));
                }
                _ => {}
            }
        }
    }

    let mut ready = unresolved
        .iter()
        .enumerate()
        .filter_map(|(index, count)| (*count == 0).then_some(index))
        .collect::<BTreeSet<_>>();
    let mut ordered = Vec::with_capacity(declarations.len());
    // Prefer source order among ready types so independent diagnostics stay
    // in the same order as in a dependency-first source file.
    while let Some(index) = ready.pop_first() {
        ordered.push(declarations[index].2);
        for &(dependent, _) in &dependents[index] {
            unresolved[dependent] -= 1;
            if unresolved[dependent] == 0 {
                ready.insert(dependent);
            }
        }
    }
    if let Some(index) = unresolved.iter().position(|count| *count != 0) {
        let (name, declaration_span, _) = declarations[index];
        let span = dependents
            .iter()
            .enumerate()
            .filter(|(dependency, _)| unresolved[*dependency] != 0)
            .flat_map(|(_, edges)| edges)
            .filter_map(|(dependent, field)| (*dependent == index).then_some(*field))
            .min_by_key(|field| field.start.offset)
            .unwrap_or(declaration_span);
        return Err(KuError::runtime(
            format!("recursive type declarations are not supported: '{name}' depends on a recursive type"),
            span,
        ));
    }
    Ok(ordered)
}

fn reject_duplicate_params(function: &FnDecl) -> KuResult<()> {
    let mut seen = HashSet::new();
    for param in &function.params {
        if !seen.insert(&param.name) {
            return Err(KuError::runtime(
                format!("duplicate function parameter '{}'", param.name),
                param.span,
            ));
        }
    }
    Ok(())
}

fn is_numeric(ty: &Type) -> bool {
    match ty {
        Type::Int | Type::Float => true,
        Type::Union(types) => !types.is_empty() && types.iter().all(is_numeric),
        _ => false,
    }
}

fn numeric_result(op: BinaryOp, left: &Type, right: &Type, span: Span) -> KuResult<Type> {
    if !is_numeric(left) || !is_numeric(right) {
        return Err(KuError::runtime(
            format!(
                "type error: expected numbers but got {} and {}",
                type_name(left),
                type_name(right)
            ),
            span,
        ));
    }
    if op == BinaryOp::Remainder && (left != &Type::Int || right != &Type::Int) {
        return Err(KuError::runtime(
            "type error: '%' expects int operands",
            span,
        ));
    }
    if contains_float(left) || contains_float(right) {
        Ok(Type::Float)
    } else {
        Ok(Type::Int)
    }
}

fn contains_float(ty: &Type) -> bool {
    match ty {
        Type::Float => true,
        Type::Union(types) => types.iter().any(contains_float),
        _ => false,
    }
}

fn type_matches(expected: &Type, actual: &Type) -> bool {
    match (expected, actual) {
        (Type::Generic(_), _) | (_, Type::Generic(_)) => true,
        (Type::Unknown, _) | (_, Type::Unknown) => true,
        (Type::Union(expected_options), Type::Union(actual_options)) => {
            actual_options.iter().all(|actual| {
                expected_options
                    .iter()
                    .any(|expected| type_matches(expected, actual))
            })
        }
        (Type::Union(options), _) => options.iter().any(|option| type_matches(option, actual)),
        (_, Type::Union(options)) => options.iter().all(|option| type_matches(expected, option)),
        (Type::Array(left), Type::Array(right)) => type_matches(left, right),
        (Type::Result(left), Type::Result(right)) => type_matches(left, right),
        (
            Type::FunctionValue {
                params: left_params,
                return_type: left_return,
                is_async: left_async,
                ..
            },
            Type::FunctionValue {
                params: right_params,
                return_type: right_return,
                is_async: right_async,
                ..
            },
        ) => {
            left_async == right_async
                && left_params.len() == right_params.len()
                && left_params
                    .iter()
                    .zip(right_params.iter())
                    .all(|(left, right)| {
                        left.mode == right.mode
                            && function_param_matches(left.ty.as_ref(), right.ty.as_ref())
                    })
                && function_return_matches(left_return.as_deref(), right_return.as_deref())
        }
        (Type::Object(_), Type::StringMap) | (Type::StringMap, Type::Object(_)) => true,
        (Type::Object(_), Type::DynamicObject) | (Type::DynamicObject, Type::Object(_)) => true,
        (Type::Object(left), Type::Object(right)) => {
            left.len() == right.len()
                && left.iter().all(|(name, left_ty)| {
                    right
                        .get(name)
                        .is_some_and(|right_ty| type_matches(left_ty, right_ty))
                })
        }
        _ => expected == actual,
    }
}

fn reject_async_borrowed_params(function: &FnDecl) -> KuResult<()> {
    if function.is_async {
        if let Some(param) = function
            .params
            .iter()
            .find(|param| param.mode == ParamMode::View)
        {
            return Err(KuError::runtime(
                "async functions cannot declare borrowed parameters",
                param.span,
            ));
        }
    }
    Ok(())
}

fn function_param_matches(expected: Option<&Type>, actual: Option<&Type>) -> bool {
    match (expected, actual) {
        (Some(expected), Some(actual)) => type_matches(expected, actual),
        (Some(_), None) => false,
        (None, Some(_)) | (None, None) => true,
    }
}

fn function_return_matches(expected: Option<&Type>, actual: Option<&Type>) -> bool {
    match (expected, actual) {
        (Some(expected), Some(actual)) => type_matches(expected, actual),
        (Some(_), None) => false,
        (None, Some(_)) | (None, None) => true,
    }
}

fn union_or_single(types: Vec<Type>) -> Type {
    let mut deduped = Vec::new();
    for ty in types {
        if !deduped
            .iter()
            .any(|existing| type_matches(existing, &ty) && type_matches(&ty, existing))
        {
            deduped.push(ty);
        }
    }
    if deduped.len() == 1 {
        deduped.remove(0)
    } else {
        Type::Union(deduped)
    }
}

/// Identifiers starting with `__ku_` belong to the native C backend, which emits
/// helpers and block-scoped temporaries under that prefix. A user binding of the
/// same name is silently shadowed in the generated C — `__ku_p` printed an empty
/// string and `__ku_store` crashed — so the checker reserves the prefix outright.
/// An owned element cannot be moved out of an array by indexing: `ku_array_get_*`
/// returns a shallow copy that still aliases the container's buffer, and there is
/// no way to clear the slot it came from.
///
/// The remedy is `.clone()`. Ku has no `array.take(index)` yet, so the message must
/// not advertise one — a user following that advice hits "no such method".
fn index_move_error(span: Span) -> KuError {
    KuError::runtime(
        "cannot move an owned value out of an array by indexing; add '.clone()' for an independent copy"
            .to_string(),
        span,
    )
}

fn reject_reserved_name(name: &str, span: Span) -> KuResult<()> {
    // Import expansion renames a module's items into the reserved namespace after
    // parsing, so those synthesized names reach the checker too. They cannot collide
    // with backend temporaries, and a user who writes one anyway hits the loud
    // "top-level name is already defined" error.
    if EXPANDER_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
    {
        return Ok(());
    }
    if name.starts_with(RESERVED_NAME_PREFIX) {
        return Err(KuError::runtime(
            format!(
                "name '{name}' is reserved: identifiers starting with '{RESERVED_NAME_PREFIX}' are used by the compiler"
            ),
            span,
        ));
    }
    Ok(())
}

fn bind_generic_type(expected: &Type, actual: &Type, bindings: &mut HashMap<String, Type>) -> bool {
    match expected {
        Type::Generic(name) => match bindings.get(name) {
            Some(existing) => type_matches(existing, actual),
            None => {
                bindings.insert(name.clone(), actual.clone());
                true
            }
        },
        Type::Array(expected) => match actual {
            Type::Array(actual) => bind_generic_type(expected, actual, bindings),
            _ => false,
        },
        Type::Result(expected) => match actual {
            Type::Result(actual) => bind_generic_type(expected, actual, bindings),
            _ => false,
        },
        Type::Union(_) if matches!(actual, Type::Union(_)) => {
            let Type::Union(actuals) = actual else {
                unreachable!()
            };
            actuals
                .iter()
                .all(|actual| bind_generic_type(expected, actual, bindings))
        }
        Type::Union(options) if actual == &Type::Null && options.contains(&Type::Null) => true,
        Type::Union(options) => options.iter().any(|option| {
            let mut candidate = bindings.clone();
            if bind_generic_type(option, actual, &mut candidate) && type_matches(option, actual) {
                *bindings = candidate;
                true
            } else {
                false
            }
        }),
        Type::FunctionValue {
            params,
            return_type,
            is_async,
            ..
        } => {
            let Type::FunctionValue {
                params: actual_params,
                return_type: actual_return,
                is_async: actual_async,
                ..
            } = actual
            else {
                return false;
            };
            if is_async != actual_async || params.len() != actual_params.len() {
                return false;
            }
            for (expected, actual) in params.iter().zip(actual_params) {
                if expected.mode != actual.mode {
                    return false;
                }
                if let (Some(expected), Some(actual)) = (&expected.ty, &actual.ty) {
                    if !bind_generic_type(expected, actual, bindings)
                        || !type_matches(expected, actual)
                    {
                        return false;
                    }
                }
            }
            match (return_type, actual_return) {
                (Some(expected), Some(actual)) => {
                    bind_generic_type(expected, actual, bindings) && type_matches(expected, actual)
                }
                (None, None) | (None, Some(_)) => true,
                (Some(_), None) => false,
            }
        }
        _ => true,
    }
}

fn substitute_generics(ty: &Type, bindings: &HashMap<String, Type>) -> Type {
    match ty {
        Type::Generic(name) => bindings.get(name).cloned().unwrap_or(Type::Unknown),
        Type::Array(inner) => Type::Array(Box::new(substitute_generics(inner, bindings))),
        Type::Result(inner) => Type::Result(Box::new(substitute_generics(inner, bindings))),
        Type::Union(types) => Type::Union(
            types
                .iter()
                .map(|ty| substitute_generics(ty, bindings))
                .collect(),
        ),
        Type::FunctionValue {
            params,
            return_type,
            body,
            body_id,
            is_async,
        } => Type::FunctionValue {
            params: params
                .iter()
                .map(|param| FunctionValueParam {
                    name: param.name.clone(),
                    mode: param.mode,
                    ty: param
                        .ty
                        .as_ref()
                        .map(|ty| substitute_generics(ty, bindings)),
                })
                .collect(),
            return_type: return_type
                .as_ref()
                .map(|ty| Box::new(substitute_generics(ty, bindings))),
            body: body.clone(),
            body_id: *body_id,
            is_async: *is_async,
        },
        other => other.clone(),
    }
}

fn type_of_literal(literal: &Literal) -> Type {
    match literal {
        Literal::Int(_) => Type::Int,
        Literal::Float(_) => Type::Float,
        Literal::Bool(_) => Type::Bool,
        Literal::String(_) | Literal::TemplateString(_) => Type::String,
        Literal::InputTemplate(_) => Type::Unknown,
        Literal::Null => Type::Null,
    }
}

fn literal_key(literal: &Literal) -> String {
    match literal {
        Literal::Int(value) => format!("int:{value}"),
        Literal::Float(value) => format!("float:{value:?}"),
        Literal::Bool(value) => format!("bool:{value}"),
        Literal::String(value) | Literal::TemplateString(value) => format!("str:{value}"),
        Literal::InputTemplate(template) => format!("input:{template:?}"),
        Literal::Null => "null".to_string(),
    }
}

fn pattern_is_catch_all(pattern: &MatchPattern) -> bool {
    matches!(pattern, MatchPattern::Wildcard | MatchPattern::Binding(_))
}

fn enum_pattern_covers_all_payload(pattern: &MatchPattern) -> bool {
    let MatchPattern::EnumVariant { fields, .. } = pattern else {
        return false;
    };
    fields.iter().all(pattern_is_catch_all)
}

fn pattern_key(pattern: &MatchPattern) -> String {
    let mut key = String::new();
    let mut ancestors: Vec<std::slice::Iter<'_, MatchPattern>> = Vec::new();
    let mut current = Some(pattern);
    while let Some(pattern) = current.take() {
        match pattern {
            MatchPattern::Wildcard => key.push('_'),
            MatchPattern::Binding(_) => key.push_str("$binding"),
            MatchPattern::Literal(literal) => key.push_str(&literal_key(literal)),
            MatchPattern::EnumVariant {
                enum_name,
                variant,
                fields,
            } => {
                key.push_str("enum:");
                key.push_str(enum_name);
                key.push('.');
                key.push_str(variant);
                key.push('(');
                let mut children = fields.iter();
                if let Some(field) = children.next() {
                    ancestors.push(children);
                    current = Some(field);
                    continue;
                }
                key.push(')');
            }
        }
        while let Some(children) = ancestors.last_mut() {
            if let Some(field) = children.next() {
                key.push(',');
                current = Some(field);
                break;
            }
            key.push(')');
            ancestors.pop();
        }
    }
    key
}

fn enum_variant_path(expr: &Expr) -> Option<(String, String)> {
    let ExprKind::Field { target, name } = &expr.kind else {
        return None;
    };
    let ExprKind::Variable(enum_name) = &target.kind else {
        return None;
    };
    Some((enum_name.clone(), name.clone()))
}

fn function_body_uses_name(body: &[Stmt], name: &str) -> bool {
    body.iter().any(|stmt| stmt_uses_name(stmt, name, false))
}

fn stmt_uses_name(stmt: &Stmt, name: &str, shadowed: bool) -> bool {
    match stmt {
        Stmt::VarDecl { value, .. } => expr_uses_name(value, name, shadowed),
        Stmt::Assign {
            name: assigned,
            value,
            ..
        } => (!shadowed && assigned == name) || expr_uses_name(value, name, shadowed),
        Stmt::AssignTarget { target, value, .. } | Stmt::CompoundAssign { target, value, .. } => {
            assign_target_uses_name(target, name, shadowed) || expr_uses_name(value, name, shadowed)
        }
        Stmt::DestructureAssign { values, .. } => values
            .iter()
            .any(|value| expr_uses_name(value, name, shadowed)),
        Stmt::ObjectDestructureAssign {
            bindings, value, ..
        } => {
            expr_uses_name(value, name, shadowed)
                || bindings.iter().any(|binding| {
                    binding
                        .default
                        .as_ref()
                        .is_some_and(|default| expr_uses_name(default, name, shadowed))
                })
        }
        Stmt::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            expr_uses_name(condition, name, shadowed)
                || then_branch
                    .iter()
                    .any(|stmt| stmt_uses_name(stmt, name, shadowed))
                || else_branch
                    .iter()
                    .any(|stmt| stmt_uses_name(stmt, name, shadowed))
        }
        Stmt::While {
            condition, body, ..
        } => {
            expr_uses_name(condition, name, shadowed)
                || body.iter().any(|stmt| stmt_uses_name(stmt, name, shadowed))
        }
        Stmt::For {
            name: loop_name,
            iterable,
            body,
            ..
        } => {
            expr_uses_name(iterable, name, shadowed)
                || body
                    .iter()
                    .any(|stmt| stmt_uses_name(stmt, name, shadowed || loop_name == name))
        }
        Stmt::Function(function) => {
            let shadowed = shadowed
                || function.name == name
                || function.params.iter().any(|param| param.name == name);
            function
                .body
                .iter()
                .any(|stmt| stmt_uses_name(stmt, name, shadowed))
        }
        Stmt::Try {
            body,
            catch_name,
            catch_body,
            finally_body,
            ..
        } => {
            body.iter().any(|stmt| stmt_uses_name(stmt, name, shadowed))
                || catch_body.iter().any(|stmt| {
                    stmt_uses_name(stmt, name, shadowed || catch_name.as_deref() == Some(name))
                })
                || finally_body
                    .iter()
                    .any(|stmt| stmt_uses_name(stmt, name, shadowed))
        }
        Stmt::Fail { value, .. } | Stmt::Panic { value, .. } | Stmt::Print { value, .. } => {
            expr_uses_name(value, name, shadowed)
        }
        Stmt::Return { value, .. } => value
            .as_ref()
            .is_some_and(|value| expr_uses_name(value, name, shadowed)),
        Stmt::Expr { expr, .. } => expr_uses_name(expr, name, shadowed),
        Stmt::Break { .. } | Stmt::Continue { .. } => false,
    }
}

fn assign_target_uses_name(target: &AssignTarget, name: &str, shadowed: bool) -> bool {
    match target {
        AssignTarget::Variable(_) => false,
        AssignTarget::Index { target, index } => {
            expr_uses_name(target, name, shadowed) || expr_uses_name(index, name, shadowed)
        }
        AssignTarget::Field { target, .. } => expr_uses_name(target, name, shadowed),
    }
}

pub(crate) fn expr_uses_name(expr: &Expr, name: &str, shadowed: bool) -> bool {
    match &expr.kind {
        ExprKind::Literal(Literal::TemplateString(raw)) => {
            let mut used = false;
            let result = crate::runtime::interpreter::visit_template_capture_expressions(
                raw,
                expr.span,
                |inner| {
                    used |= expr_uses_name(inner, name, shadowed);
                    Ok(())
                },
            );
            used || (result.is_err() && !shadowed)
        }
        ExprKind::Variable(variable) => !shadowed && variable == name,
        ExprKind::Unary { expr, .. } | ExprKind::Await(expr) | ExprKind::TryUnwrap { expr } => {
            expr_uses_name(expr, name, shadowed)
        }
        ExprKind::Binary { left, right, .. } => {
            expr_uses_name(left, name, shadowed) || expr_uses_name(right, name, shadowed)
        }
        ExprKind::Call { callee, args } => {
            expr_uses_name(callee, name, shadowed)
                || args.iter().any(|arg| expr_uses_name(arg, name, shadowed))
        }
        ExprKind::Array(values) => values
            .iter()
            .any(|value| expr_uses_name(value, name, shadowed)),
        ExprKind::Index { target, index } => {
            expr_uses_name(target, name, shadowed) || expr_uses_name(index, name, shadowed)
        }
        ExprKind::Field { target, .. } | ExprKind::OptionalField { target, .. } => {
            expr_uses_name(target, name, shadowed)
        }
        ExprKind::StructLiteral { fields, .. } | ExprKind::ObjectLiteral { fields } => fields
            .iter()
            .any(|(_, value)| expr_uses_name(value, name, shadowed)),
        ExprKind::Match { value, arms } => {
            expr_uses_name(value, name, shadowed)
                || arms.iter().any(|arm| {
                    let shadowed = shadowed || pattern_binds_name(&arm.pattern, name);
                    arm.guard
                        .as_ref()
                        .is_some_and(|guard| expr_uses_name(guard, name, shadowed))
                        || expr_uses_name(&arm.value, name, shadowed)
                })
        }
        ExprKind::Function { params, body, .. } => {
            let shadowed = shadowed || params.iter().any(|param| param.name == name);
            body.iter().any(|stmt| stmt_uses_name(stmt, name, shadowed))
        }
        ExprKind::Literal(_) => false,
    }
}

fn pattern_binds_name(pattern: &MatchPattern, name: &str) -> bool {
    pattern
        .preorder()
        .any(|node| matches!(node, MatchPattern::Binding(binding) if binding == name))
}

fn reject_http_side_effect_response_calls(body: &[Stmt], span: Span) -> KuResult<()> {
    for stmt in body {
        reject_http_side_effect_response_calls_in_stmt(stmt, span)?;
    }
    Ok(())
}

fn reject_http_side_effect_response_calls_in_stmt(stmt: &Stmt, span: Span) -> KuResult<()> {
    match stmt {
        Stmt::VarDecl { value, .. } | Stmt::Assign { value, .. } => {
            reject_http_side_effect_response_calls_in_expr(value, span)
        }
        Stmt::AssignTarget { target, value, .. } | Stmt::CompoundAssign { target, value, .. } => {
            reject_http_side_effect_response_calls_in_assign_target(target, span)?;
            reject_http_side_effect_response_calls_in_expr(value, span)
        }
        Stmt::DestructureAssign { values, .. } => {
            for value in values {
                reject_http_side_effect_response_calls_in_expr(value, span)?;
            }
            Ok(())
        }
        Stmt::ObjectDestructureAssign {
            bindings, value, ..
        } => {
            reject_http_side_effect_response_calls_in_expr(value, span)?;
            for binding in bindings {
                if let Some(default) = &binding.default {
                    reject_http_side_effect_response_calls_in_expr(default, span)?;
                }
            }
            Ok(())
        }
        Stmt::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            reject_http_side_effect_response_calls_in_expr(condition, span)?;
            reject_http_side_effect_response_calls_in_block(then_branch, span)?;
            reject_http_side_effect_response_calls_in_block(else_branch, span)
        }
        Stmt::While {
            condition, body, ..
        } => {
            reject_http_side_effect_response_calls_in_expr(condition, span)?;
            reject_http_side_effect_response_calls_in_block(body, span)
        }
        Stmt::For { iterable, body, .. } => {
            reject_http_side_effect_response_calls_in_expr(iterable, span)?;
            reject_http_side_effect_response_calls_in_block(body, span)
        }
        Stmt::Function(function) => {
            reject_http_side_effect_response_calls_in_block(&function.body, span)
        }
        Stmt::Try {
            body,
            catch_body,
            finally_body,
            ..
        } => {
            reject_http_side_effect_response_calls_in_block(body, span)?;
            reject_http_side_effect_response_calls_in_block(catch_body, span)?;
            reject_http_side_effect_response_calls_in_block(finally_body, span)
        }
        Stmt::Fail { value, .. } | Stmt::Panic { value, .. } | Stmt::Print { value, .. } => {
            reject_http_side_effect_response_calls_in_expr(value, span)
        }
        Stmt::Return { value, .. } => {
            if let Some(value) = value {
                reject_http_side_effect_response_calls_in_expr(value, span)?;
            }
            Ok(())
        }
        Stmt::Expr { expr, .. } => reject_http_side_effect_response_calls_in_expr(expr, span),
        Stmt::Break { .. } | Stmt::Continue { .. } => Ok(()),
    }
}

fn reject_http_side_effect_response_calls_in_block(body: &[Stmt], span: Span) -> KuResult<()> {
    for stmt in body {
        reject_http_side_effect_response_calls_in_stmt(stmt, span)?;
    }
    Ok(())
}

fn reject_http_side_effect_response_calls_in_assign_target(
    target: &AssignTarget,
    span: Span,
) -> KuResult<()> {
    match target {
        AssignTarget::Variable(_) => Ok(()),
        AssignTarget::Index { target, index } => {
            reject_http_side_effect_response_calls_in_expr(target, span)?;
            reject_http_side_effect_response_calls_in_expr(index, span)
        }
        AssignTarget::Field { target, .. } => {
            reject_http_side_effect_response_calls_in_expr(target, span)
        }
    }
}

fn reject_http_side_effect_response_calls_in_expr(expr: &Expr, handler_span: Span) -> KuResult<()> {
    match &expr.kind {
        ExprKind::Call { callee, args } => {
            if let Some(name) = http_side_effect_response_call_name(callee) {
                return Err(KuError::runtime(
                    format!(
                        "ordinary HTTP handlers must return an HttpResponse; side-effect response API '{name}' is not allowed"
                    ),
                    expr.span,
                ));
            }
            reject_http_side_effect_response_calls_in_expr(callee, handler_span)?;
            for arg in args {
                reject_http_side_effect_response_calls_in_expr(arg, handler_span)?;
            }
            Ok(())
        }
        ExprKind::Unary { expr, .. } | ExprKind::Await(expr) | ExprKind::TryUnwrap { expr } => {
            reject_http_side_effect_response_calls_in_expr(expr, handler_span)
        }
        ExprKind::Binary { left, right, .. } => {
            reject_http_side_effect_response_calls_in_expr(left, handler_span)?;
            reject_http_side_effect_response_calls_in_expr(right, handler_span)
        }
        ExprKind::Array(values) => {
            for value in values {
                reject_http_side_effect_response_calls_in_expr(value, handler_span)?;
            }
            Ok(())
        }
        ExprKind::Index { target, index } => {
            reject_http_side_effect_response_calls_in_expr(target, handler_span)?;
            reject_http_side_effect_response_calls_in_expr(index, handler_span)
        }
        ExprKind::Field { target, .. } | ExprKind::OptionalField { target, .. } => {
            reject_http_side_effect_response_calls_in_expr(target, handler_span)
        }
        ExprKind::StructLiteral { fields, .. } | ExprKind::ObjectLiteral { fields } => {
            for (_, value) in fields {
                reject_http_side_effect_response_calls_in_expr(value, handler_span)?;
            }
            Ok(())
        }
        ExprKind::Match { value, arms } => {
            reject_http_side_effect_response_calls_in_expr(value, handler_span)?;
            for arm in arms {
                if let Some(guard) = &arm.guard {
                    reject_http_side_effect_response_calls_in_expr(guard, handler_span)?;
                }
                reject_http_side_effect_response_calls_in_expr(&arm.value, handler_span)?;
            }
            Ok(())
        }
        ExprKind::Function { body, .. } => {
            reject_http_side_effect_response_calls_in_block(body, handler_span)
        }
        ExprKind::Literal(_) | ExprKind::Variable(_) => Ok(()),
    }
}

fn http_side_effect_response_call_name(callee: &Expr) -> Option<String> {
    let ExprKind::Field { target, name } = &callee.kind else {
        return None;
    };
    let root = expr_root_name(target)?;
    let blocked = matches!(
        (root, name.as_str()),
        ("res", "write" | "end" | "status" | "header")
            | ("reply", "send" | "write" | "end")
            | ("writer", "write" | "status" | "header" | "end")
    );
    blocked.then(|| format!("{root}.{name}"))
}

// A parsed field read ends exactly at the identifier. Assignments and
// initializers use different spans, which must not be shortened this way.
fn field_name_span(span: Span, field: &str) -> Span {
    let mut start = span.end;
    let (Some(column), Some(offset)) = (
        start.column.checked_sub(field.chars().count()),
        start.offset.checked_sub(field.len()),
    ) else {
        return span;
    };
    if column == 0 || offset < span.start.offset {
        return span;
    }
    start.column = column;
    start.offset = offset;
    Span::new(start, span.end)
}

fn unknown_struct_field_error(
    struct_name: &str,
    field: &str,
    fields: &HashMap<String, Type>,
    span: Span,
) -> KuError {
    let struct_name = struct_name
        .strip_prefix("__ku_import")
        .and_then(|rest| rest.split_once('_'))
        .filter(|(id, name)| {
            !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()) && !name.is_empty()
        })
        .map_or(struct_name, |(_, name)| name);
    let mut error = KuError::runtime(
        format!("struct '{struct_name}' has no field '{field}'"),
        span,
    )
    .with_diagnostic_id(DiagnosticId::UnknownStructField)
    .with_diagnostic_note(format!(
        "the receiver has the declared struct type '{struct_name}'"
    ));
    if let Some(candidate) = unique_spelling_candidate(field, fields.keys().map(String::as_str)) {
        error = error.with_diagnostic_help(format!(
            "did you mean field '{candidate}' of struct '{struct_name}'?"
        ));
    }
    error
}

fn nullable_type(ty: &Type) -> bool {
    matches!(ty, Type::Null)
        || matches!(ty, Type::Union(options) if options.iter().any(|option| matches!(option, Type::Null)))
}

fn diagnostic_expression(expr: &Expr) -> String {
    let mut current = expr;
    let mut fields = Vec::new();
    for _ in 0..16 {
        match &current.kind {
            ExprKind::Variable(name) => {
                let mut result = name.clone();
                for (name, optional) in fields.into_iter().rev() {
                    result.push_str(if optional { "?." } else { "." });
                    result.push_str(name);
                }
                return result;
            }
            ExprKind::Field { target, name } | ExprKind::OptionalField { target, name } => {
                fields.push((
                    name.as_str(),
                    matches!(current.kind, ExprKind::OptionalField { .. }),
                ));
                current = target;
            }
            _ => break,
        }
    }
    "argument expression".to_string()
}

fn argument_type_error(
    arg: &Expr,
    expected: &Type,
    actual: &Type,
    function: &str,
    index: usize,
    parameter: &str,
    declaration: Option<Span>,
) -> KuError {
    let mut error = type_error(arg.span, expected, actual);
    if nullable_type(actual) && !type_matches(expected, &Type::Null) {
        error = error.with_diagnostic_note(format!(
            "argument {} ('{}') to '{function}' must match parameter '{parameter}: {}'",
            index + 1,
            diagnostic_expression(arg),
            type_name(expected)
        ));
        if let Some(span) = declaration {
            error = error.with_related_span(
                span,
                format!(
                    "parameter '{parameter}: {}' is declared here",
                    type_name(expected)
                ),
            );
        }
    }
    error
}

fn type_error(span: Span, expected: &Type, actual: &Type) -> KuError {
    if let (Type::FunctionValue { params: left, .. }, Type::FunctionValue { params: right, .. }) =
        (expected, actual)
    {
        if left.len() == right.len()
            && left
                .iter()
                .zip(right)
                .any(|(left, right)| left.mode != right.mode)
        {
            return KuError::runtime("callable parameter mode mismatch", span);
        }
    }
    let error = KuError::runtime(
        format!(
            "type error: expected {} but got {}",
            type_name(expected),
            type_name(actual)
        ),
        span,
    );
    if nullable_type(actual) && !type_matches(expected, &Type::Null) {
        error.with_diagnostic_help("check for null explicitly and pass a non-null value in that branch; handle the null case according to the application instead of inserting a default")
    } else {
        error
    }
}

fn http_handler_return_error(span: Span, actual: &Type) -> KuError {
    KuError::runtime(
        format!(
            "HTTP handler must return HttpResponse or HttpResponse!, but got {}",
            type_name(actual)
        ),
        span,
    )
}

fn expect_type_arg(actual: &Type, expected: &Type, span: Span) -> KuResult<()> {
    if type_matches(expected, actual) {
        Ok(())
    } else {
        Err(type_error(span, expected, actual))
    }
}

fn expect_dynamic_object_arg(label: &str, actual: &Type, span: Span) -> KuResult<()> {
    if matches!(
        actual,
        Type::DynamicObject | Type::Object(_) | Type::Unknown
    ) {
        Ok(())
    } else {
        Err(KuError::runtime(
            format!(
                "{label} expects a time object but got {}",
                type_name(actual)
            ),
            span,
        ))
    }
}

fn expect_arg_count_range(
    name: &str,
    actual: usize,
    min: usize,
    max: usize,
    span: Span,
) -> KuResult<()> {
    if (min..=max).contains(&actual) {
        Ok(())
    } else if min == max {
        Err(KuError::runtime(
            format!("function '{name}' expects {min} arguments but got {actual}"),
            span,
        ))
    } else {
        Err(KuError::runtime(
            format!("function '{name}' expects {min} to {max} arguments but got {actual}"),
            span,
        ))
    }
}

fn error_type() -> Type {
    Type::Object(HashMap::from([
        ("domain".to_string(), Type::String),
        ("code".to_string(), Type::String),
        ("message".to_string(), Type::String),
    ]))
}

fn type_name(ty: &Type) -> String {
    match ty {
        Type::Int => "int".to_string(),
        Type::Float => "float".to_string(),
        Type::Bool => "bool".to_string(),
        Type::String => "str".to_string(),
        Type::Null => "null".to_string(),
        Type::Array(inner) => format!("[{}]", type_name(inner)),
        Type::Result(inner) => format!("{}!", type_name(inner)),
        Type::Task(inner) => format!("Task<{}>", type_name(inner)),
        Type::Union(types) => types.iter().map(type_name).collect::<Vec<_>>().join(" | "),
        Type::Object(_) => "object".to_string(),
        Type::StringMap => "object".to_string(),
        Type::DynamicObject => "object".to_string(),
        Type::KuValue => "KuValue".to_string(),
        Type::Struct(name) => name.clone(),
        Type::Enum(name) => name.clone(),
        Type::Native(name) => name.trim_start_matches("__ku_").to_string(),
        Type::Generic(name) => name.clone(),
        Type::Void => "void".to_string(),
        Type::FunctionValue {
            params,
            return_type,
            is_async,
            ..
        } => {
            let params = params
                .iter()
                .map(|param| {
                    let name = param
                        .ty
                        .as_ref()
                        .map(type_name)
                        .unwrap_or_else(|| "unknown".to_string());
                    if param.mode == ParamMode::View {
                        format!("&{name}")
                    } else {
                        name
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            let returns = return_type
                .as_deref()
                .map(type_name)
                .unwrap_or_else(|| "unknown".to_string());
            if *is_async {
                format!("async fn({params}): {returns}")
            } else {
                format!("fn({params}): {returns}")
            }
        }
        Type::Unknown => "unknown".to_string(),
    }
}

fn contains_task_type(ty: &Type) -> bool {
    match ty {
        Type::Task(_) => true,
        Type::Array(inner) | Type::Result(inner) => contains_task_type(inner),
        Type::Object(fields) => fields.values().any(contains_task_type),
        Type::FunctionValue {
            params,
            return_type,
            ..
        } => {
            params
                .iter()
                .any(|param| param.ty.as_ref().is_some_and(contains_task_type))
                || return_type.as_deref().is_some_and(contains_task_type)
        }
        Type::Union(types) => types.iter().any(contains_task_type),
        _ => false,
    }
}

fn function_value_type(name: &str, function: &FunctionType, span: Span) -> KuResult<Type> {
    if !function.type_params.is_empty() {
        return Err(KuError::runtime(
            format!("generic function '{name}' cannot be used as a function value yet"),
            span,
        ));
    }
    Ok(Type::FunctionValue {
        params: function.value_params.clone(),
        return_type: function.return_type.clone().map(Box::new),
        body: function.body.clone(),
        body_id: Some(function.body_id),
        is_async: function.is_async,
    })
}

fn can_template_concat(left: &Type, right: &Type) -> bool {
    if let Type::Union(types) = left {
        return types.iter().all(|ty| can_template_concat(ty, right));
    }
    if let Type::Union(types) = right {
        return types.iter().all(|ty| can_template_concat(left, ty));
    }
    matches!(
        (left, right),
        (Type::String, Type::Int | Type::Float)
            | (Type::Int | Type::Float, Type::String)
            | (Type::String, Type::String)
    )
}

/// Dataflow join of a projection path's move mark across control-flow branches.
/// `branch_marks[i]` is the path's mark in branch `i` (`None` = live there).
/// The path is `Moved` only when it is definitely `Moved` in *every* branch;
/// moved on some paths (or `MaybeMoved` in any) yields `MaybeMoved`; live in all
/// yields `None`.
fn join_move_marks(branch_marks: &[Option<MoveMark>]) -> Option<MoveMark> {
    let branch_count = branch_marks.len();
    let present = branch_marks.iter().filter(|m| m.is_some()).count();
    if present == 0 {
        return None;
    }
    if present == branch_count && branch_marks.iter().all(|m| *m == Some(MoveMark::Moved)) {
        Some(MoveMark::Moved)
    } else {
        Some(MoveMark::MaybeMoved)
    }
}

fn merge_optional_closure_provenance(
    target: &mut Option<ClosureProvenance>,
    incoming: Option<ClosureProvenance>,
) {
    let Some(incoming) = incoming else {
        return;
    };
    if let Some(existing) = target {
        existing.merge(&incoming);
    } else {
        *target = Some(incoming);
    }
}

fn checker_closure_capture_names(
    params: &[FunctionParam],
    body: &[Stmt],
    visible_names: &HashSet<String>,
) -> HashSet<String> {
    let mut bound = params
        .iter()
        .map(|param| param.name.clone())
        .collect::<HashSet<_>>();
    let mut captures = HashSet::new();
    collect_checker_capture_block(body, &mut bound, visible_names, &mut captures);
    captures
}

fn checker_local_function_capture_names(
    function: &FnDecl,
    visible_names: &HashSet<String>,
) -> HashSet<String> {
    let mut bound = function
        .params
        .iter()
        .map(|param| param.name.clone())
        .collect::<HashSet<_>>();
    bound.insert(function.name.clone());
    let mut captures = HashSet::new();
    collect_checker_capture_block(&function.body, &mut bound, visible_names, &mut captures);
    captures
}

fn collect_checker_capture_block(
    body: &[Stmt],
    bound: &mut HashSet<String>,
    visible_names: &HashSet<String>,
    captures: &mut HashSet<String>,
) {
    for stmt in body {
        collect_checker_capture_stmt(stmt, bound, visible_names, captures);
    }
}

fn capture_checker_name(
    name: &str,
    bound: &HashSet<String>,
    visible_names: &HashSet<String>,
    captures: &mut HashSet<String>,
) {
    if !bound.contains(name) && visible_names.contains(name) {
        captures.insert(name.to_string());
    }
}

fn bind_or_capture_checker_name(
    name: &str,
    bound: &mut HashSet<String>,
    visible_names: &HashSet<String>,
    captures: &mut HashSet<String>,
) {
    if bound.contains(name) {
        return;
    }
    if visible_names.contains(name) {
        captures.insert(name.to_string());
    } else {
        bound.insert(name.to_string());
    }
}

fn collect_checker_capture_stmt(
    stmt: &Stmt,
    bound: &mut HashSet<String>,
    visible_names: &HashSet<String>,
    captures: &mut HashSet<String>,
) {
    match stmt {
        Stmt::VarDecl { name, value, .. } => {
            collect_checker_capture_expr(value, bound, visible_names, captures);
            bound.insert(name.clone());
        }
        Stmt::Assign { name, value, .. } => {
            collect_checker_capture_expr(value, bound, visible_names, captures);
            bind_or_capture_checker_name(name, bound, visible_names, captures);
        }
        Stmt::AssignTarget { target, value, .. } | Stmt::CompoundAssign { target, value, .. } => {
            collect_checker_capture_assign_target(target, bound, visible_names, captures);
            collect_checker_capture_expr(value, bound, visible_names, captures);
        }
        Stmt::DestructureAssign { names, values, .. } => {
            for value in values {
                collect_checker_capture_expr(value, bound, visible_names, captures);
            }
            for name in names.iter().flatten() {
                bind_or_capture_checker_name(name, bound, visible_names, captures);
            }
        }
        Stmt::ObjectDestructureAssign {
            bindings,
            rest,
            value,
            ..
        } => {
            collect_checker_capture_expr(value, bound, visible_names, captures);
            for binding in bindings {
                if let Some(default) = &binding.default {
                    collect_checker_capture_expr(default, bound, visible_names, captures);
                }
                if let Some(local) = &binding.local {
                    bind_or_capture_checker_name(local, bound, visible_names, captures);
                }
            }
            if let Some(local) = rest.as_ref().and_then(|rest| rest.local.as_ref()) {
                bind_or_capture_checker_name(local, bound, visible_names, captures);
            }
        }
        Stmt::If {
            condition,
            then_branch,
            else_branch,
            ..
        } => {
            collect_checker_capture_expr(condition, bound, visible_names, captures);
            collect_checker_capture_block(then_branch, &mut bound.clone(), visible_names, captures);
            collect_checker_capture_block(else_branch, &mut bound.clone(), visible_names, captures);
        }
        Stmt::While {
            condition, body, ..
        } => {
            collect_checker_capture_expr(condition, bound, visible_names, captures);
            collect_checker_capture_block(body, &mut bound.clone(), visible_names, captures);
        }
        Stmt::For {
            name,
            iterable,
            body,
            ..
        } => {
            collect_checker_capture_expr(iterable, bound, visible_names, captures);
            let mut nested = bound.clone();
            nested.insert(name.clone());
            collect_checker_capture_block(body, &mut nested, visible_names, captures);
        }
        Stmt::Function(function) => {
            let mut nested = bound.clone();
            nested.insert(function.name.clone());
            nested.extend(function.params.iter().map(|param| param.name.clone()));
            collect_checker_capture_block(&function.body, &mut nested, visible_names, captures);
            bound.insert(function.name.clone());
        }
        Stmt::Try {
            body,
            catch_name,
            catch_body,
            finally_body,
            ..
        } => {
            collect_checker_capture_block(body, &mut bound.clone(), visible_names, captures);
            let mut catch_bound = bound.clone();
            if let Some(name) = catch_name {
                catch_bound.insert(name.clone());
            }
            collect_checker_capture_block(catch_body, &mut catch_bound, visible_names, captures);
            collect_checker_capture_block(
                finally_body,
                &mut bound.clone(),
                visible_names,
                captures,
            );
        }
        Stmt::Fail { value, .. } | Stmt::Panic { value, .. } | Stmt::Print { value, .. } => {
            collect_checker_capture_expr(value, bound, visible_names, captures);
        }
        Stmt::Return { value, .. } => {
            if let Some(value) = value {
                collect_checker_capture_expr(value, bound, visible_names, captures);
            }
        }
        Stmt::Expr { expr, .. } => {
            collect_checker_capture_expr(expr, bound, visible_names, captures);
        }
        Stmt::Break { .. } | Stmt::Continue { .. } => {}
    }
}

fn collect_checker_capture_assign_target(
    target: &AssignTarget,
    bound: &HashSet<String>,
    visible_names: &HashSet<String>,
    captures: &mut HashSet<String>,
) {
    match target {
        AssignTarget::Variable(name) => {
            capture_checker_name(name, bound, visible_names, captures);
        }
        AssignTarget::Index { target, index } => {
            collect_checker_capture_expr(target, bound, visible_names, captures);
            collect_checker_capture_expr(index, bound, visible_names, captures);
        }
        AssignTarget::Field { target, .. } => {
            collect_checker_capture_expr(target, bound, visible_names, captures);
        }
    }
}

fn collect_checker_capture_expr(
    expr: &Expr,
    bound: &HashSet<String>,
    visible_names: &HashSet<String>,
    captures: &mut HashSet<String>,
) {
    match &expr.kind {
        ExprKind::Literal(Literal::TemplateString(raw)) => {
            if crate::runtime::interpreter::visit_template_capture_expressions(
                raw,
                expr.span,
                |inner| {
                    collect_checker_capture_expr(inner, bound, visible_names, captures);
                    Ok(())
                },
            )
            .is_err()
            {
                // A failed scan is never evidence of an empty environment.
                // check_template_string reports the actual validation error.
                captures.extend(visible_names.difference(bound).cloned());
            }
        }
        ExprKind::Variable(name) => {
            capture_checker_name(name, bound, visible_names, captures);
        }
        ExprKind::Unary { expr, .. } | ExprKind::TryUnwrap { expr } | ExprKind::Await(expr) => {
            collect_checker_capture_expr(expr, bound, visible_names, captures);
        }
        ExprKind::Binary { left, right, .. } => {
            collect_checker_capture_expr(left, bound, visible_names, captures);
            collect_checker_capture_expr(right, bound, visible_names, captures);
        }
        ExprKind::Call { callee, args } => {
            collect_checker_capture_expr(callee, bound, visible_names, captures);
            for arg in args {
                collect_checker_capture_expr(arg, bound, visible_names, captures);
            }
        }
        ExprKind::Array(values) => {
            for value in values {
                collect_checker_capture_expr(value, bound, visible_names, captures);
            }
        }
        ExprKind::Index { target, index } => {
            collect_checker_capture_expr(target, bound, visible_names, captures);
            collect_checker_capture_expr(index, bound, visible_names, captures);
        }
        ExprKind::Field { target, .. } | ExprKind::OptionalField { target, .. } => {
            collect_checker_capture_expr(target, bound, visible_names, captures);
        }
        ExprKind::StructLiteral { fields, .. } | ExprKind::ObjectLiteral { fields } => {
            for (_, value) in fields {
                collect_checker_capture_expr(value, bound, visible_names, captures);
            }
        }
        ExprKind::Match { value, arms } => {
            collect_checker_capture_expr(value, bound, visible_names, captures);
            for arm in arms {
                let mut arm_bound = bound.clone();
                bind_match_pattern_names(&arm.pattern, &mut arm_bound);
                if let Some(guard) = &arm.guard {
                    collect_checker_capture_expr(guard, &arm_bound, visible_names, captures);
                }
                collect_checker_capture_expr(&arm.value, &arm_bound, visible_names, captures);
            }
        }
        ExprKind::Function { params, body, .. } => {
            let mut nested = bound.clone();
            nested.extend(params.iter().map(|param| param.name.clone()));
            collect_checker_capture_block(body, &mut nested, visible_names, captures);
        }
        ExprKind::Literal(_) => {}
    }
}

fn bind_match_pattern_names(pattern: &MatchPattern, bound: &mut HashSet<String>) {
    for node in pattern.preorder() {
        if let MatchPattern::Binding(name) = node {
            bound.insert(name.clone());
        }
    }
}

fn collect_effect_expression_outer_capture_ids(
    expr: &Expr,
    outer_bindings: &HashMap<String, BindingId>,
    provenance: &mut ClosureProvenance,
) {
    match &expr.kind {
        ExprKind::Function { params, body, .. } => {
            let visible_names = outer_bindings.keys().cloned().collect::<HashSet<_>>();
            for name in checker_closure_capture_names(params, body, &visible_names) {
                if let Some(binding_id) = outer_bindings.get(&name) {
                    provenance.dependencies.insert(*binding_id);
                }
            }
        }
        ExprKind::Unary { expr, .. } | ExprKind::TryUnwrap { expr } | ExprKind::Await(expr) => {
            collect_effect_expression_outer_capture_ids(expr, outer_bindings, provenance);
        }
        ExprKind::Binary { left, right, .. } => {
            collect_effect_expression_outer_capture_ids(left, outer_bindings, provenance);
            collect_effect_expression_outer_capture_ids(right, outer_bindings, provenance);
        }
        ExprKind::Array(values) => {
            for value in values {
                collect_effect_expression_outer_capture_ids(value, outer_bindings, provenance);
            }
        }
        ExprKind::Index { target, index } => {
            collect_effect_expression_outer_capture_ids(target, outer_bindings, provenance);
            collect_effect_expression_outer_capture_ids(index, outer_bindings, provenance);
        }
        ExprKind::Field { target, .. } | ExprKind::OptionalField { target, .. } => {
            collect_effect_expression_outer_capture_ids(target, outer_bindings, provenance);
        }
        ExprKind::StructLiteral { fields, .. } | ExprKind::ObjectLiteral { fields } => {
            for (_, value) in fields {
                collect_effect_expression_outer_capture_ids(value, outer_bindings, provenance);
            }
        }
        ExprKind::Match { value, arms } => {
            collect_effect_expression_outer_capture_ids(value, outer_bindings, provenance);
            for arm in arms {
                collect_effect_expression_outer_capture_ids(&arm.value, outer_bindings, provenance);
            }
        }
        // Calls are handled by `effect_expression_closure_provenance`, which can
        // distinguish Identity from Discard instead of retaining every argument.
        ExprKind::Call { .. } | ExprKind::Literal(_) | ExprKind::Variable(_) => {}
    }
}

fn bind_match_pattern_closure_provenance(
    pattern: &MatchPattern,
    selected: &ClosureProvenance,
    symbolic: &mut HashMap<String, ClosureProvenance>,
) {
    for node in pattern.preorder() {
        if let MatchPattern::Binding(name) = node {
            symbolic.insert(name.clone(), selected.clone());
        }
    }
}

fn expr_may_call_function(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(Literal::TemplateString(raw)) => {
            let mut calls = false;
            let result = crate::runtime::interpreter::visit_template_capture_expressions(
                raw,
                expr.span,
                |inner| {
                    calls |= expr_may_call_function(inner);
                    Ok(())
                },
            );
            calls || result.is_err()
        }
        ExprKind::Call { .. } | ExprKind::Await(_) => true,
        ExprKind::Unary { expr, .. } | ExprKind::TryUnwrap { expr } => expr_may_call_function(expr),
        ExprKind::Binary { left, right, .. } => {
            expr_may_call_function(left) || expr_may_call_function(right)
        }
        ExprKind::Array(values) => values.iter().any(expr_may_call_function),
        ExprKind::Index { target, index } => {
            expr_may_call_function(target) || expr_may_call_function(index)
        }
        ExprKind::Field { target, .. } | ExprKind::OptionalField { target, .. } => {
            expr_may_call_function(target)
        }
        ExprKind::StructLiteral { fields, .. } | ExprKind::ObjectLiteral { fields } => fields
            .iter()
            .any(|(_, value)| expr_may_call_function(value)),
        ExprKind::Match { value, arms } => {
            expr_may_call_function(value)
                || arms.iter().any(|arm| {
                    arm.guard.as_ref().is_some_and(expr_may_call_function)
                        || expr_may_call_function(&arm.value)
                })
        }
        // Creating a closure does not execute its body.
        ExprKind::Function { .. } | ExprKind::Literal(_) | ExprKind::Variable(_) => false,
    }
}

fn merge_symbolic_fallthrough(
    left: Option<HashMap<String, ClosureProvenance>>,
    right: Option<HashMap<String, ClosureProvenance>>,
) -> Option<HashMap<String, ClosureProvenance>> {
    match (left, right) {
        (None, None) => None,
        (Some(environment), None) | (None, Some(environment)) => Some(environment),
        (Some(left), Some(right)) => {
            let mut merged = HashMap::new();
            for (name, mut provenance) in left {
                if let Some(right_provenance) = right.get(&name) {
                    provenance.merge(right_provenance);
                    merged.insert(name, provenance);
                }
            }
            Some(merged)
        }
    }
}

fn restore_symbolic_block_scope(
    mut flow: ClosureReturnFlow,
    entry: &HashMap<String, ClosureProvenance>,
    body: &[Stmt],
) -> ClosureReturnFlow {
    let Some(fallthrough) = flow.fallthrough.as_mut() else {
        return flow;
    };
    for stmt in body {
        let Stmt::VarDecl { name, .. } = stmt else {
            continue;
        };
        if let Some(previous) = entry.get(name) {
            fallthrough.insert(name.clone(), previous.clone());
        } else {
            fallthrough.remove(name);
        }
    }
    flow
}

fn merge_function_value_branch_types(base: &Type, branches: &[Option<&Type>]) -> Type {
    let Type::FunctionValue {
        params,
        return_type,
        body_id: base_body_id,
        is_async,
        ..
    } = base
    else {
        return base.clone();
    };
    let branch_types = branches
        .iter()
        .map(|branch| (*branch).unwrap_or(base))
        .collect::<Vec<_>>();
    let first_body_id = branch_types.first().and_then(|ty| match ty {
        Type::FunctionValue { body_id, .. } => Some(*body_id),
        _ => None,
    });
    let same_body = first_body_id.is_some()
        && branch_types.iter().all(|ty| {
            matches!(ty, Type::FunctionValue { body_id, .. } if Some(*body_id) == first_body_id)
        });
    if same_body {
        return branch_types[0].clone();
    }
    // Different runtime call targets reach the join. Keep the checked signature,
    // but erase the concrete body so an indirect-call provenance query takes its
    // conservative unknown+arguments path instead of auditing the wrong branch.
    Type::FunctionValue {
        params: params.clone(),
        return_type: return_type.clone(),
        body: Vec::new(),
        body_id: if branches.is_empty() {
            *base_body_id
        } else {
            None
        },
        is_async: *is_async,
    }
}

/// Merge the per-path move state of one variable across the branch scopes.
fn merge_var_moves(var: &mut VarType, branch_moves: &[Option<&BTreeMap<Vec<String>, MoveState>>]) {
    let mut paths: std::collections::BTreeSet<Vec<String>> = std::collections::BTreeSet::new();
    for moves in branch_moves.iter().flatten() {
        paths.extend(moves.keys().cloned());
    }
    let mut merged = BTreeMap::new();
    for path in paths {
        let states: Vec<Option<MoveState>> = branch_moves
            .iter()
            .map(|moves| moves.and_then(|m| m.get(&path)).copied())
            .collect();
        let marks = states
            .iter()
            .map(|state| state.map(|state| state.mark))
            .collect::<Vec<_>>();
        if let Some(mark) = join_move_marks(&marks) {
            // Multiple reaching transfers must not be presented as one proven
            // origin. A unique conditional transfer may still be shown as such.
            let origins = states
                .iter()
                .flatten()
                .map(|state| state.origin)
                .collect::<Vec<_>>();
            let origin = origins
                .first()
                .copied()
                .flatten()
                .filter(|first| origins.iter().all(|origin| *origin == Some(*first)));
            merged.insert(path, MoveState { mark, origin });
        }
    }
    var.moves = merged;
}

/// Merge the two branch states of an `if` into the state that reaches the code
/// after it. A branch that DIVERGES (ends in `return`/`break`/`continue`/`fail`/
/// `panic`) never falls through, so its moves must not reach the fall-through
/// path — only the state(s) that can actually reach the join contribute. Without
/// this a guard clause like `if (bad) { take(x); return }` would poison `x` for
/// the code after the `if`, where `x` is in fact still live.
fn merge_if_scopes(
    before: Vec<HashMap<String, VarType>>,
    then_scopes: Vec<HashMap<String, VarType>>,
    else_scopes: Vec<HashMap<String, VarType>>,
    then_falls: bool,
    else_falls: bool,
) -> Vec<HashMap<String, VarType>> {
    match (then_falls, else_falls) {
        (true, true) => merge_moved_scopes(before, then_scopes, else_scopes),
        (true, false) => then_scopes,
        (false, true) => else_scopes,
        // Both branches diverge: the code after the `if` is unreachable. Keep the
        // pre-`if` state so it is checked as if the branches never ran.
        (false, false) => before,
    }
}

fn merge_moved_scopes(
    mut base: Vec<HashMap<String, VarType>>,
    then_scopes: Vec<HashMap<String, VarType>>,
    else_scopes: Vec<HashMap<String, VarType>>,
) -> Vec<HashMap<String, VarType>> {
    for (index, scope) in base.iter_mut().enumerate() {
        for (name, var) in scope.iter_mut() {
            let then_var = then_scopes.get(index).and_then(|scope| scope.get(name));
            let else_var = else_scopes.get(index).and_then(|scope| scope.get(name));
            let then_moves = then_var.map(|value| &value.moves);
            let else_moves = else_var.map(|value| &value.moves);
            merge_var_moves(var, &[then_moves, else_moves]);
            var.narrowed_type = match (then_var, else_var) {
                (Some(left), Some(right)) if left.narrowed_type == right.narrowed_type => {
                    left.narrowed_type.clone()
                }
                _ => None,
            };
            var.ty = merge_function_value_branch_types(
                &var.ty,
                &[
                    then_var.map(|value| &value.ty),
                    else_var.map(|value| &value.ty),
                ],
            );
            let mut provenance = ClosureProvenance::empty();
            if let Some(then_var) = then_var {
                debug_assert_eq!(then_var.binding_id, var.binding_id);
                provenance.merge(&then_var.closure_provenance);
            } else {
                provenance.merge(&var.closure_provenance);
            }
            if let Some(else_var) = else_var {
                debug_assert_eq!(else_var.binding_id, var.binding_id);
                provenance.merge(&else_var.closure_provenance);
            } else {
                provenance.merge(&var.closure_provenance);
            }
            var.closure_provenance = provenance;
            // A closure created on either reachable path may escape that path and
            // continue reading the shared cell. Unlike a move mark, capture is
            // monotonic: assignment cannot make the captured binding unboxed.
            var.captured |= then_var.is_some_and(|value| value.captured)
                || else_var.is_some_and(|value| value.captured);
        }
    }
    base
}

fn merge_moved_scope_paths(
    mut base: Vec<HashMap<String, VarType>>,
    paths: &[Vec<HashMap<String, VarType>>],
) -> Vec<HashMap<String, VarType>> {
    for (index, scope) in base.iter_mut().enumerate() {
        for (name, var) in scope.iter_mut() {
            let captured = paths.iter().any(|path| {
                path.get(index)
                    .and_then(|scope| scope.get(name))
                    .is_some_and(|value| value.captured)
            });
            let branch_moves: Vec<Option<&BTreeMap<Vec<String>, MoveState>>> = paths
                .iter()
                .map(|path| {
                    path.get(index)
                        .and_then(|scope| scope.get(name))
                        .map(|value| &value.moves)
                })
                .collect();
            merge_var_moves(var, &branch_moves);
            var.narrowed_type = paths.first().and_then(|path| {
                path.get(index)
                    .and_then(|scope| scope.get(name))
                    .and_then(|first| {
                        paths
                            .iter()
                            .all(|path| {
                                path.get(index)
                                    .and_then(|scope| scope.get(name))
                                    .is_some_and(|next| next.narrowed_type == first.narrowed_type)
                            })
                            .then(|| first.narrowed_type.clone())
                            .flatten()
                    })
            });
            let branch_types = paths
                .iter()
                .map(|path| {
                    path.get(index)
                        .and_then(|scope| scope.get(name))
                        .map(|value| &value.ty)
                })
                .collect::<Vec<_>>();
            var.ty = merge_function_value_branch_types(&var.ty, &branch_types);
            let mut provenance = ClosureProvenance::empty();
            for path in paths {
                if let Some(path_var) = path.get(index).and_then(|scope| scope.get(name)) {
                    debug_assert_eq!(path_var.binding_id, var.binding_id);
                    provenance.merge(&path_var.closure_provenance);
                } else {
                    provenance.merge(&var.closure_provenance);
                }
            }
            var.closure_provenance = provenance;
            var.captured |= captured;
        }
    }
    base
}

fn merge_return_types(left: &Type, right: &Type, span: Span) -> KuResult<Type> {
    if left == &Type::Null {
        return Ok(right.clone());
    }
    if right == &Type::Null {
        return Ok(left.clone());
    }
    if type_matches(left, right) {
        Ok(left.clone())
    } else {
        Err(type_error(span, left, right))
    }
}

fn is_constant_name(name: &str) -> bool {
    let mut has_alpha = false;
    for ch in name.chars() {
        if ch.is_ascii_alphabetic() {
            has_alpha = true;
            if ch.is_ascii_lowercase() {
                return false;
            }
        } else if ch != '_' && !ch.is_ascii_digit() {
            return false;
        }
    }
    has_alpha
}

fn block_may_return(body: &[Stmt], can_propagate_error: bool) -> bool {
    body.iter()
        .any(|stmt| stmt_may_return(stmt, can_propagate_error))
}

fn stmt_may_return(stmt: &Stmt, can_propagate_error: bool) -> bool {
    match stmt {
        Stmt::Return { .. } => true,
        Stmt::Fail { .. } => can_propagate_error,
        Stmt::Break { .. } | Stmt::Continue { .. } => false,
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => {
            !else_branch.is_empty()
                && block_may_return(then_branch, can_propagate_error)
                && block_may_return(else_branch, can_propagate_error)
        }
        Stmt::Try {
            body,
            catch_name,
            catch_body,
            finally_body,
            ..
        } => {
            // A terminating finally covers paths that otherwise fall through.
            // If it completes normally, both the regular and caught paths
            // must supply an exit. A failure can count as an exit only when
            // an enclosing catch or a Result function can receive it.
            block_may_return(finally_body, can_propagate_error)
                || (block_may_return(body, true)
                    && if catch_name.is_some() {
                        block_may_return(catch_body, can_propagate_error)
                    } else {
                        can_propagate_error
                    })
        }
        _ => false,
    }
}

fn stmt_stops_fallthrough(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Break { .. }
        | Stmt::Continue { .. }
        | Stmt::Return { .. }
        | Stmt::Fail { .. }
        | Stmt::Panic { .. } => true,
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => {
            !else_branch.is_empty()
                && block_stops_fallthrough(then_branch)
                && block_stops_fallthrough(else_branch)
        }
        // `while (true) { ... }` with no `break` that exits it never falls through.
        Stmt::While {
            condition, body, ..
        } => {
            matches!(&condition.kind, ExprKind::Literal(Literal::Bool(true)))
                && !block_has_own_break(body)
        }
        _ => false,
    }
}

/// True when `body` contains a `break` that would exit the enclosing loop (a
/// `break` inside a NESTED loop targets that loop, not this one, so nested loops
/// are not descended into).
fn block_has_own_break(body: &[Stmt]) -> bool {
    body.iter().any(stmt_has_own_break)
}

fn stmt_has_own_break(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Break { .. } => true,
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => block_has_own_break(then_branch) || block_has_own_break(else_branch),
        Stmt::Try {
            body,
            catch_body,
            finally_body,
            ..
        } => {
            block_has_own_break(body)
                || block_has_own_break(catch_body)
                || block_has_own_break(finally_body)
        }
        // Nested loops capture their own `break`.
        _ => false,
    }
}

fn block_stops_fallthrough(body: &[Stmt]) -> bool {
    body.iter().any(stmt_stops_fallthrough)
}

#[derive(Clone, Copy)]
struct LoopBodyFlow {
    fallthrough: bool,
    continues: bool,
}

fn loop_body_has_backedge(body: &[Stmt]) -> bool {
    let mut flow = LoopBodyFlow {
        fallthrough: true,
        continues: false,
    };
    for stmt in body {
        if !flow.fallthrough {
            break;
        }
        let next = loop_stmt_flow(stmt);
        flow.continues |= next.continues;
        flow.fallthrough = next.fallthrough;
    }
    flow.fallthrough || flow.continues
}

fn loop_stmt_flow(stmt: &Stmt) -> LoopBodyFlow {
    match stmt {
        Stmt::Continue { .. } => LoopBodyFlow {
            fallthrough: false,
            continues: true,
        },
        Stmt::Break { .. } | Stmt::Return { .. } | Stmt::Fail { .. } | Stmt::Panic { .. } => {
            LoopBodyFlow {
                fallthrough: false,
                continues: false,
            }
        }
        Stmt::If {
            then_branch,
            else_branch,
            ..
        } => {
            let then_flow = loop_block_flow(then_branch);
            let else_flow = if else_branch.is_empty() {
                LoopBodyFlow {
                    fallthrough: true,
                    continues: false,
                }
            } else {
                loop_block_flow(else_branch)
            };
            LoopBodyFlow {
                fallthrough: then_flow.fallthrough || else_flow.fallthrough,
                continues: then_flow.continues || else_flow.continues,
            }
        }
        // Nested loops capture their own continue. Reuse the existing precise
        // literal-true/no-own-break rule: a nonreturning inner while cannot
        // manufacture a backedge to this outer condition.
        Stmt::While { .. } => LoopBodyFlow {
            fallthrough: !stmt_stops_fallthrough(stmt),
            continues: false,
        },
        Stmt::For { .. } => LoopBodyFlow {
            fallthrough: true,
            continues: false,
        },
        _ => LoopBodyFlow {
            fallthrough: true,
            continues: false,
        },
    }
}

fn loop_block_flow(body: &[Stmt]) -> LoopBodyFlow {
    let mut flow = LoopBodyFlow {
        fallthrough: true,
        continues: false,
    };
    for stmt in body {
        if !flow.fallthrough {
            break;
        }
        let next = loop_stmt_flow(stmt);
        flow.continues |= next.continues;
        flow.fallthrough = next.fallthrough;
    }
    flow
}

fn stmt_span(stmt: &Stmt) -> Span {
    match stmt {
        Stmt::VarDecl { span, .. }
        | Stmt::Assign { span, .. }
        | Stmt::AssignTarget { span, .. }
        | Stmt::CompoundAssign { span, .. }
        | Stmt::DestructureAssign { span, .. }
        | Stmt::ObjectDestructureAssign { span, .. }
        | Stmt::If { span, .. }
        | Stmt::While { span, .. }
        | Stmt::For { span, .. }
        | Stmt::Break { span }
        | Stmt::Continue { span }
        | Stmt::Function(FnDecl { span, .. })
        | Stmt::Try { span, .. }
        | Stmt::Fail { span, .. }
        | Stmt::Panic { span, .. }
        | Stmt::Return { span, .. }
        | Stmt::Print { span, .. }
        | Stmt::Expr { span, .. } => *span,
    }
}

fn dotted_name(expr: &Expr) -> Option<(String, String)> {
    let ExprKind::Field { target, name } = &expr.kind else {
        return None;
    };
    let ExprKind::Variable(module) = &target.kind else {
        return None;
    };
    Some((module.clone(), name.clone()))
}

fn http_client_type() -> Type {
    Type::Object(HashMap::from([
        ("kind".to_string(), Type::String),
        ("timeout_ms".to_string(), Type::Int),
        ("max_body_bytes".to_string(), Type::Int),
    ]))
}

const REDIS_CLIENT_CONFIG_FIELDS: [&str; 9] = [
    "host",
    "port",
    "username",
    "password",
    "max_connections",
    "max_waiters",
    "connect_timeout_ms",
    "acquire_timeout_ms",
    "command_timeout_ms",
];

fn validate_redis_client_config(config_type: &Type, span: Span) -> KuResult<()> {
    let Type::Object(fields) = config_type else {
        // Dynamic configuration is validated again by the native constructor.
        return Ok(());
    };
    let mut unknown = fields
        .keys()
        .filter(|key| !REDIS_CLIENT_CONFIG_FIELDS.contains(&key.as_str()))
        .collect::<Vec<_>>();
    unknown.sort();
    if let Some(key) = unknown.first() {
        return Err(KuError::runtime(
            format!("unknown redis client config field '{key}'"),
            span,
        ));
    }
    let Some(host) = fields.get("host") else {
        return Err(KuError::runtime(
            "redis.client config requires string field 'host'",
            span,
        ));
    };
    if *host != Type::String {
        return Err(type_error(span, &Type::String, host));
    }
    for name in [
        "port",
        "max_connections",
        "max_waiters",
        "connect_timeout_ms",
        "acquire_timeout_ms",
        "command_timeout_ms",
    ] {
        if let Some(actual) = fields.get(name) {
            if *actual != Type::Int {
                return Err(KuError::runtime(
                    format!("redis.client config field '{name}' must be int"),
                    span,
                ));
            }
        }
    }
    for name in ["username", "password"] {
        if let Some(actual) = fields.get(name) {
            if *actual != Type::String {
                return Err(KuError::runtime(
                    format!("redis.client config field '{name}' must be str"),
                    span,
                ));
            }
        }
    }
    if fields.contains_key("username") && !fields.contains_key("password") {
        return Err(KuError::runtime(
            "redis.client config field 'username' requires 'password'",
            span,
        ));
    }
    Ok(())
}

const NET_CLIENT_CONFIG_FIELDS: [&str; 9] = [
    "host",
    "port",
    "connect_timeout_ms",
    "read_timeout_ms",
    "write_timeout_ms",
    "max_read_bytes",
    "tls",
    "tls_server_name",
    "tls_ca_pem",
];

fn validate_net_client_config(config_type: &Type, span: Span) -> KuResult<()> {
    let Type::Object(fields) = config_type else {
        // Dynamic configuration is validated again by the native constructor.
        return Ok(());
    };
    let mut unknown = fields
        .keys()
        .filter(|key| !NET_CLIENT_CONFIG_FIELDS.contains(&key.as_str()))
        .collect::<Vec<_>>();
    unknown.sort();
    if let Some(key) = unknown.first() {
        return Err(KuError::runtime(
            format!("unknown net client config field '{key}'"),
            span,
        ));
    }
    let Some(host) = fields.get("host") else {
        return Err(KuError::runtime(
            "net.client config requires string field 'host'",
            span,
        ));
    };
    if *host != Type::String {
        return Err(type_error(span, &Type::String, host));
    }
    let Some(port) = fields.get("port") else {
        return Err(KuError::runtime(
            "net.client config requires int field 'port'",
            span,
        ));
    };
    if *port != Type::Int {
        return Err(KuError::runtime(
            "net.client config field 'port' must be int",
            span,
        ));
    }
    for name in [
        "connect_timeout_ms",
        "read_timeout_ms",
        "write_timeout_ms",
        "max_read_bytes",
    ] {
        if let Some(actual) = fields.get(name) {
            if *actual != Type::Int {
                return Err(KuError::runtime(
                    format!("net.client config field '{name}' must be int"),
                    span,
                ));
            }
        }
    }
    if let Some(actual) = fields.get("tls") {
        if *actual != Type::Bool {
            return Err(KuError::runtime(
                "net.client config field 'tls' must be bool",
                span,
            ));
        }
    }
    for name in ["tls_server_name", "tls_ca_pem"] {
        if let Some(actual) = fields.get(name) {
            if *actual != Type::String {
                return Err(KuError::runtime(
                    format!("net.client config field '{name}' must be str"),
                    span,
                ));
            }
        }
    }
    Ok(())
}

fn validate_net_tls_literal(config: &Expr) -> KuResult<()> {
    let ExprKind::ObjectLiteral { fields } = &config.kind else {
        return Ok(());
    };
    let tls = fields
        .iter()
        .find(|(name, _)| name == "tls")
        .map(|(_, value)| value);
    let tls_is_disabled = match tls {
        None => true,
        Some(value) => matches!(value.kind, ExprKind::Literal(Literal::Bool(false))),
    };
    if !tls_is_disabled {
        return Ok(());
    }
    for name in ["tls_server_name", "tls_ca_pem"] {
        if fields.iter().any(|(field_name, _)| field_name == name) {
            return Err(KuError::runtime(
                format!("net.client config field '{name}' requires 'tls' to be true"),
                config.span,
            ));
        }
    }
    Ok(())
}

const MYSQL_CLIENT_CONFIG_FIELDS: [&str; 10] = [
    "host",
    "port",
    "user",
    "password",
    "database",
    "max_connections",
    "max_waiters",
    "connect_timeout_ms",
    "acquire_timeout_ms",
    "query_timeout_ms",
];

fn validate_mysql_client_config(config_type: &Type, span: Span) -> KuResult<()> {
    let Type::Object(fields) = config_type else {
        // Values flowing from a dynamic object are checked by the native
        // constructor with the same field names and bounds.
        return Ok(());
    };
    let mut unknown = fields
        .keys()
        .filter(|key| !MYSQL_CLIENT_CONFIG_FIELDS.contains(&key.as_str()))
        .collect::<Vec<_>>();
    unknown.sort();
    if let Some(key) = unknown.first() {
        return Err(KuError::runtime(
            format!("unknown mysql client config field '{key}'"),
            span,
        ));
    }
    for name in ["host", "user", "password", "database"] {
        let Some(actual) = fields.get(name) else {
            return Err(KuError::runtime(
                format!("mysql.client config requires string field '{name}'"),
                span,
            ));
        };
        if *actual != Type::String {
            return Err(KuError::runtime(
                format!("mysql.client config field '{name}' must be str"),
                span,
            ));
        }
    }
    for name in [
        "port",
        "max_connections",
        "max_waiters",
        "connect_timeout_ms",
        "acquire_timeout_ms",
        "query_timeout_ms",
    ] {
        if let Some(actual) = fields.get(name) {
            if *actual != Type::Int {
                return Err(KuError::runtime(
                    format!("mysql.client config field '{name}' must be int"),
                    span,
                ));
            }
        }
    }
    Ok(())
}

/// Fixed HTTP config shapes. Dynamic objects are checked again by the runtime;
/// these lists keep object-literal diagnostics aligned with those readers.
const HTTP_CLIENT_CONFIG_FIELDS: [&str; 3] =
    ["timeout_ms", "max_body_bytes", "max_idle_connections"];
const HTTP_REQUEST_CONFIG_FIELDS: [&str; 6] = [
    "method",
    "url",
    "headers",
    "body",
    "timeout_ms",
    "max_body_bytes",
];
const HTTP_SERVICE_CONFIG_FIELDS: [&str; 11] = [
    "read_header_timeout_ms",
    "read_body_timeout_ms",
    "write_timeout_ms",
    "idle_timeout_ms",
    "handler_timeout_ms",
    "max_body_bytes",
    "max_header_bytes",
    "max_connections",
    "max_active_requests",
    "max_pending_requests",
    "max_buffer_bytes",
];

/// Reject a statically-known HTTP config field that the selected API does not
/// understand. `DynamicObject`/`Unknown` are validated by the interpreter/native
/// reader after their keys become available.
fn validate_http_config_fields(config_type: &Type, allowed: &[&str], span: Span) -> KuResult<()> {
    let Type::Object(fields) = config_type else {
        return Ok(());
    };
    let mut unknown: Vec<&String> = fields
        .keys()
        .filter(|key| !allowed.contains(&key.as_str()))
        .collect();
    unknown.sort();
    if let Some(key) = unknown.first() {
        return Err(KuError::runtime(
            format!("unknown http config field '{key}'"),
            span,
        ));
    }
    Ok(())
}

fn http_service_type() -> Type {
    Type::Object(HashMap::from([
        ("kind".to_string(), Type::String),
        ("read_header_timeout_ms".to_string(), Type::Int),
        ("read_body_timeout_ms".to_string(), Type::Int),
        ("write_timeout_ms".to_string(), Type::Int),
        ("idle_timeout_ms".to_string(), Type::Int),
        ("handler_timeout_ms".to_string(), Type::Int),
        ("max_body_bytes".to_string(), Type::Int),
        ("max_header_bytes".to_string(), Type::Int),
        ("max_connections".to_string(), Type::Int),
        ("max_active_requests".to_string(), Type::Int),
        ("max_pending_requests".to_string(), Type::Int),
        ("max_buffer_bytes".to_string(), Type::Int),
        (
            "routes".to_string(),
            Type::Array(Box::new(http_route_type())),
        ),
    ]))
}

fn http_route_type() -> Type {
    Type::Object(HashMap::from([
        ("method".to_string(), Type::String),
        ("path".to_string(), Type::String),
        (
            "param_names".to_string(),
            Type::Array(Box::new(Type::String)),
        ),
        ("handler".to_string(), Type::Unknown),
    ]))
}

fn http_status_type() -> Type {
    Type::Object(
        crate::stdlib::http::HTTP_STATUS_CODES
            .iter()
            .map(|(name, _, _)| ((*name).to_string(), Type::Int))
            .collect(),
    )
}

fn http_code_type() -> Type {
    Type::Object(
        crate::stdlib::http::HTTP_CODE_ALIASES
            .iter()
            .map(|(name, _)| ((*name).to_string(), Type::Int))
            .collect(),
    )
}

fn std_module_object_type(module: &str, span: Span) -> KuResult<Type> {
    match module {
        "http" => Ok(Type::Object(HashMap::from([
            ("status".to_string(), http_status_type()),
            ("code".to_string(), http_code_type()),
        ]))),
        _ => Err(KuError::runtime(
            format!(
                "std module '{module}' cannot be used as an object value yet; access functions with '{module}.name(...)'"
            ),
            span,
        )),
    }
}

fn http_request_type() -> Type {
    Type::Object(HashMap::from([
        ("method".to_string(), Type::String),
        ("path".to_string(), Type::String),
        ("params".to_string(), Type::StringMap),
        ("query".to_string(), Type::StringMap),
        ("headers".to_string(), Type::StringMap),
        ("body".to_string(), Type::String),
    ]))
}

fn http_response_type() -> Type {
    Type::Object(HashMap::from([
        ("status".to_string(), Type::Int),
        ("headers".to_string(), Type::DynamicObject),
        ("body".to_string(), Type::String),
    ]))
}

fn http_listener_type() -> Type {
    Type::Object(HashMap::from([
        ("kind".to_string(), Type::String),
        ("listener_id".to_string(), Type::Int),
        ("address".to_string(), Type::String),
        ("service".to_string(), http_service_type()),
        ("compiled_router".to_string(), Type::Object(HashMap::new())),
    ]))
}

fn is_http_listener_type(ty: &Type) -> bool {
    let Type::Object(fields) = ty else {
        return false;
    };
    matches!(fields.get("kind"), Some(Type::String))
        && fields.contains_key("listener_id")
        && fields.contains_key("address")
        && fields.contains_key("service")
        && fields.contains_key("compiled_router")
}

fn is_http_service_type(ty: &Type) -> bool {
    let Type::Object(fields) = ty else {
        return false;
    };
    matches!(fields.get("kind"), Some(Type::String))
        && fields.contains_key("routes")
        && fields.contains_key("max_active_requests")
        && fields.contains_key("max_body_bytes")
}

fn assign_target_root_name(target: &AssignTarget) -> Option<&str> {
    match target {
        AssignTarget::Variable(name) => Some(name),
        AssignTarget::Index { target, .. } | AssignTarget::Field { target, .. } => {
            expr_root_name(target)
        }
    }
}

fn expr_root_name(expr: &Expr) -> Option<&str> {
    match &expr.kind {
        ExprKind::Variable(name) => Some(name),
        ExprKind::Index { target, .. } | ExprKind::Field { target, .. } => expr_root_name(target),
        _ => None,
    }
}

/// Reject the directly visible strong-reference cycles that local RC cannot
/// collect: assigning a closure (or a closure nested in an array/object value)
/// back into the same captured binding. Named local functions have a dedicated
/// self-recursion lowering that threads `__env` without capturing themselves, so
/// the diagnostic points recursive code to that cycle-free form.
fn reject_direct_closure_cycle(target: &str, value: &Expr, span: Span) -> KuResult<()> {
    if expression_contains_closure_capturing(value, target) {
        return Err(KuError::runtime(
            format!(
                "cannot store a closure that captures '{target}' back into '{target}': this would create a reference cycle; use a named local function for recursion"
            ),
            span,
        ));
    }
    Ok(())
}

fn expression_contains_closure_capturing(expr: &Expr, target: &str) -> bool {
    match &expr.kind {
        ExprKind::Function { params, body, .. } => {
            crate::runtime::interpreter::closure_capture_names(params, body)
                .map_or(true, |names| names.contains(target))
        }
        ExprKind::TryUnwrap { expr } => expression_contains_closure_capturing(expr, target),
        ExprKind::Array(values) => values
            .iter()
            .any(|value| expression_contains_closure_capturing(value, target)),
        ExprKind::StructLiteral { fields, .. } | ExprKind::ObjectLiteral { fields } => fields
            .iter()
            .any(|(_, value)| expression_contains_closure_capturing(value, target)),
        ExprKind::Match { arms, .. } => arms
            .iter()
            .any(|arm| expression_contains_closure_capturing(&arm.value, target)),
        // Calls and projections do not structurally preserve their input. A
        // closure passed to a function may be consumed and dropped before the
        // returned value is assigned, so recursively rejecting call arguments
        // would reject acyclic code. Alias-mediated cycles require a fuller
        // ownership graph and are intentionally outside this direct containment.
        ExprKind::Unary { .. }
        | ExprKind::Binary { .. }
        | ExprKind::Call { .. }
        | ExprKind::Index { .. }
        | ExprKind::Field { .. }
        | ExprKind::OptionalField { .. }
        | ExprKind::Await(_)
        | ExprKind::Variable(_)
        | ExprKind::Literal(_) => false,
    }
}

struct TemplateInterpolation {
    source: String,
    span: Span,
}

fn template_interpolations(raw: &str, span: Span) -> KuResult<Vec<TemplateInterpolation>> {
    let mut expressions = Vec::new();
    let mut chars = raw.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if ch == '\\' {
            chars.next();
            continue;
        }
        if ch != '{' {
            continue;
        }

        let expr_start = index + ch.len_utf8();
        let mut expr_source = String::new();
        let mut expr_end = expr_start;
        let mut found_end = false;
        while let Some((inner_index, inner)) = chars.next() {
            if inner == '\\' {
                if let Some((next_index, next)) = chars.next() {
                    expr_source.push('\\');
                    expr_source.push(next);
                    expr_end = next_index + next.len_utf8();
                }
                continue;
            }
            if inner == '}' {
                expr_end = inner_index;
                found_end = true;
                break;
            }
            expr_source.push(inner);
            expr_end = inner_index + inner.len_utf8();
        }
        if !found_end {
            return Err(KuError::runtime(
                "unterminated template interpolation",
                span,
            ));
        }
        if expr_source.trim().is_empty() {
            return Err(KuError::runtime("empty template interpolation", span));
        }
        let content_start = advance_position(span.start, "`");
        let start = advance_position(content_start, &raw[..expr_start]);
        let end = advance_position(content_start, &raw[..expr_end]);
        expressions.push(TemplateInterpolation {
            source: expr_source,
            span: Span::new(start, end),
        });
    }
    Ok(expressions)
}

fn map_template_error(err: KuError, interpolation: &TemplateInterpolation) -> KuError {
    if err.span == Span::default() {
        return err;
    }
    let diagnostic = err.diagnostic_id();
    KuError::new(
        err.kind,
        err.message,
        Span::new(
            advance_position(
                interpolation.span.start,
                prefix_by_offset(&interpolation.source, err.span.start.offset),
            ),
            advance_position(
                interpolation.span.start,
                prefix_by_offset(&interpolation.source, err.span.end.offset),
            ),
        ),
    )
    .with_diagnostic_id(diagnostic)
}

fn template_position(
    base: crate::span::Position,
    inner: crate::span::Position,
) -> crate::span::Position {
    crate::span::Position::new(
        base.line + inner.line.saturating_sub(1),
        if inner.line <= 1 {
            base.column + inner.column.saturating_sub(1)
        } else {
            inner.column
        },
        base.offset + inner.offset,
    )
}

fn prefix_by_offset(source: &str, offset: usize) -> &str {
    let mut end = offset.min(source.len());
    while end > 0 && !source.is_char_boundary(end) {
        end -= 1;
    }
    &source[..end]
}

fn advance_position(mut position: crate::span::Position, text: &str) -> crate::span::Position {
    for ch in text.chars() {
        position.offset += ch.len_utf8();
        if ch == '\n' {
            position.line += 1;
            position.column = 1;
        } else {
            position.column += 1;
        }
    }
    position
}

impl Default for Checker {
    fn default() -> Self {
        Self::new()
    }
}

fn calendar_date_type() -> Type {
    Type::Object(HashMap::from([
        ("kind".into(), Type::String),
        ("year".into(), Type::Int),
        ("month".into(), Type::Int),
        ("day".into(), Type::Int),
    ]))
}

fn calendar_parts_type() -> Type {
    let Type::Object(mut fields) = calendar_date_type() else {
        unreachable!()
    };
    for field in ["hour", "minute", "second", "millis", "weekday"] {
        fields.insert(field.into(), Type::Int);
    }
    fields.insert("zone".into(), Type::String);
    Type::Object(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_formal_shadows_only_its_own_name_when_marking_captures() {
        use crate::{lexer::Lexer, parser::Parser};
        for (moved, ok) in [("title", true), ("prefix", false)] {
            let source = format!(
                r#"fn main() {{
                    title = "outer"
                    prefix = "kept"
                    f = fn(title:str):int {{ return title.len() + prefix.len() }}
                    println(f("inside"))
                    transferred = {moved}
                    println(transferred)
                    println(f("x"))
                }}"#
            );
            let program = Parser::new(Lexer::new(&source).lex().unwrap())
                .parse_program()
                .unwrap();
            for result in [
                Checker::new().check(&program),
                Checker::new().check_with_native_fields(&program).map(drop),
            ] {
                if ok {
                    result.unwrap();
                } else {
                    let error = result.unwrap_err();
                    assert!(error.message.contains("closure captured it"), "{error}");
                    assert!(error.message.contains("prefix"), "{error}");
                }
            }
        }
    }

    #[test]
    fn deep_match_patterns_keep_type_binding_capture_and_key_behavior() {
        const CHILD: &str = "KU_CHECKER_DEEP_MATCH_PATTERN_CHILD";
        const COMPLETED: &str = "checker deep match pattern completed";
        if std::env::var_os(CHILD).is_none() {
            use crate::registry_server::native_test_harness::{run_bounded, OutputLimits};
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "checker::tests::deep_match_patterns_keep_type_binding_capture_and_key_behavior",
                    "--nocapture",
                ])
                .env(CHILD, "1");
            let output = run_bounded(
                &mut command,
                std::time::Duration::from_secs(15),
                OutputLimits::new(64 * 1024, 128 * 1024),
            )
            .expect("deep pattern check has a bounded subprocess");
            assert!(
                output.status.success(),
                "deep pattern child failed: {:?}\n{}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stderr)
                .lines()
                .any(|line| line == COMPLETED));
            return;
        }

        const DEPTH: usize = 16_384;
        let mut pattern = MatchPattern::EnumVariant {
            enum_name: "Node".into(),
            variant: "End".into(),
            fields: vec![MatchPattern::Binding("leaf".into())],
        };
        for _ in 0..DEPTH {
            pattern = MatchPattern::EnumVariant {
                enum_name: "Node".into(),
                variant: "Next".into(),
                fields: vec![pattern],
            };
        }
        let pattern = MatchPattern::EnumVariant {
            enum_name: "Pair".into(),
            variant: "Both".into(),
            fields: vec![pattern, MatchPattern::Binding("tail".into())],
        };
        let mut checker = Checker::new();
        checker.enums.insert(
            "Node".into(),
            EnumType {
                variants: HashMap::from([
                    ("Next".into(), vec![Type::Enum("Node".into())]),
                    ("End".into(), vec![Type::Int]),
                ]),
            },
        );
        checker.enums.insert(
            "Pair".into(),
            EnumType {
                variants: HashMap::from([(
                    "Both".into(),
                    vec![Type::Enum("Node".into()), Type::Bool],
                )]),
            },
        );
        checker
            .check_match_pattern(&pattern, &Type::Enum("Pair".into()), Span::default())
            .expect("deep match remains valid without a new pattern depth limit");
        assert_eq!(checker.get("leaf", Span::default()).unwrap().ty, Type::Int);
        assert_eq!(checker.get("tail", Span::default()).unwrap().ty, Type::Bool);
        assert!(pattern_binds_name(&pattern, "leaf"));
        assert!(pattern_binds_name(&pattern, "tail"));
        assert!(!pattern_binds_name(&pattern, "missing"));
        let mut bound = HashSet::from(["outer".into()]);
        bind_match_pattern_names(&pattern, &mut bound);
        assert_eq!(
            bound,
            HashSet::from(["outer".into(), "leaf".into(), "tail".into()])
        );
        let mut selected = ClosureProvenance::empty();
        selected.dependencies.extend([7, 11]);
        let mut symbolic = HashMap::from([("outer".into(), ClosureProvenance::unknown())]);
        bind_match_pattern_closure_provenance(&pattern, &selected, &mut symbolic);
        assert_eq!(symbolic.get("leaf"), Some(&selected));
        assert_eq!(symbolic.get("tail"), Some(&selected));
        assert!(!symbolic.get("outer").unwrap().complete);
        let expected_key = format!(
            "enum:Pair.Both({}enum:Node.End($binding){},$binding)",
            "enum:Node.Next(".repeat(DEPTH),
            ")".repeat(DEPTH)
        );
        assert_eq!(pattern_key(&pattern), expected_key);
        drop(pattern);
        eprintln!("{COMPLETED}");
    }

    #[test]
    fn match_pattern_keys_and_first_error_still_follow_field_order() {
        let pattern = MatchPattern::EnumVariant {
            enum_name: "Mod.Tree".into(),
            variant: "Branch".into(),
            fields: vec![
                MatchPattern::Wildcard,
                MatchPattern::Binding("ignored_name".into()),
                MatchPattern::Literal(Literal::Int(-3)),
                MatchPattern::Literal(Literal::Float(0.5)),
                MatchPattern::Literal(Literal::Bool(true)),
                MatchPattern::Literal(Literal::String("中,(文)".into())),
                MatchPattern::Literal(Literal::TemplateString("模板".into())),
                MatchPattern::Literal(Literal::Null),
                MatchPattern::EnumVariant {
                    enum_name: "Empty".into(),
                    variant: "Unit".into(),
                    fields: vec![],
                },
            ],
        };
        assert_eq!(
            pattern_key(&pattern),
            "enum:Mod.Tree.Branch(_,$binding,int:-3,float:0.5,bool:true,str:中,(文),str:模板,null,enum:Empty.Unit())"
        );

        let mut checker = Checker::new();
        checker.enums.insert(
            "Pair".into(),
            EnumType {
                variants: HashMap::from([("Both".into(), vec![Type::Int, Type::Bool])]),
            },
        );
        let mismatch_before_binding = MatchPattern::EnumVariant {
            enum_name: "Pair".into(),
            variant: "Both".into(),
            fields: vec![
                MatchPattern::Literal(Literal::Bool(true)),
                MatchPattern::Binding("later".into()),
            ],
        };
        let error = checker
            .check_match_pattern(
                &mismatch_before_binding,
                &Type::Enum("Pair".into()),
                Span::default(),
            )
            .expect_err("first payload has the wrong type");
        assert_eq!(
            error.message,
            type_error(Span::default(), &Type::Int, &Type::Bool).message
        );
        assert!(!checker.contains("later"));

        let binding_before_mismatch = MatchPattern::EnumVariant {
            enum_name: "Pair".into(),
            variant: "Both".into(),
            fields: vec![
                MatchPattern::Binding("earlier".into()),
                MatchPattern::Literal(Literal::Int(1)),
            ],
        };
        let error = checker
            .check_match_pattern(
                &binding_before_mismatch,
                &Type::Enum("Pair".into()),
                Span::default(),
            )
            .expect_err("second payload has the wrong type");
        assert_eq!(
            error.message,
            type_error(Span::default(), &Type::Bool, &Type::Int).message
        );
        assert_eq!(
            checker.get("earlier", Span::default()).unwrap().ty,
            Type::Int
        );
    }

    #[test]
    fn native_resource_detection_is_recursive_and_cycle_safe() {
        const CHILD: &str = "KU_CHECKER_NAMED_TYPE_GRAPH_CHILD";
        const COMPLETED: &str = "checker named type graph completed";
        if std::env::var_os(CHILD).is_none() {
            use crate::registry_server::native_test_harness::{run_bounded, OutputLimits};
            let mut command = std::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "checker::tests::native_resource_detection_is_recursive_and_cycle_safe",
                    "--nocapture",
                ])
                .env(CHILD, "1");
            let output = run_bounded(
                &mut command,
                std::time::Duration::from_secs(15),
                OutputLimits::new(64 * 1024, 128 * 1024),
            )
            .expect("named type graph check has a bounded subprocess");
            assert!(
                output.status.success(),
                "named type graph child failed: {:?}\n{}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stderr)
                .lines()
                .any(|line| line == COMPLETED));
            return;
        }

        let mut checker = Checker::new();
        checker.structs.insert(
            "Recursive".to_string(),
            StructType {
                fields: HashMap::from([(
                    "next".to_string(),
                    Type::Struct("Recursive".to_string()),
                )]),
            },
        );
        assert!(!checker.type_contains_native_resource(&Type::Struct("Recursive".into())));

        checker
            .structs
            .get_mut("Recursive")
            .expect("recursive layout")
            .fields
            .insert(
                "connection".to_string(),
                Type::Native(metadata::PG_RESULT.to_string()),
            );
        assert!(checker.type_contains_native_resource(&Type::Struct("Recursive".into())));

        checker.enums.insert(
            "RecursiveEnum".to_string(),
            EnumType {
                variants: HashMap::from([
                    (
                        "Next".to_string(),
                        vec![Type::Enum("RecursiveEnum".to_string())],
                    ),
                    (
                        "Connection".to_string(),
                        vec![Type::Native(metadata::MYSQL_CLIENT.to_string())],
                    ),
                ]),
            },
        );
        assert!(checker.type_contains_native_resource(&Type::Enum("RecursiveEnum".into())));

        let nested = Type::Union(vec![
            Type::Int,
            Type::Result(Box::new(Type::Array(Box::new(Type::Native(
                metadata::REDIS_CLIENT.to_string(),
            ))))),
        ]);
        assert!(checker.type_contains_native_resource(&nested));

        // The struct and enum intentionally share a name. A single visited
        // namespace would incorrectly suppress the enum payload below it.
        checker.structs.insert(
            "Shared".into(),
            StructType {
                fields: HashMap::from([("child".into(), Type::Enum("Shared".into()))]),
            },
        );
        checker.enums.insert(
            "Shared".into(),
            EnumType {
                variants: HashMap::from([
                    ("Cycle".into(), vec![Type::Struct("Shared".into())]),
                    ("End".into(), vec![Type::Int]),
                ]),
            },
        );
        const DEPTH: usize = 4_000;
        for index in 0..DEPTH {
            let previous = if index == 0 {
                Type::Struct("Shared".into())
            } else {
                Type::Enum(format!("Deep{}", index - 1))
            };
            checker.enums.insert(
                format!("Deep{index}"),
                EnumType {
                    variants: HashMap::from([("Next".into(), vec![previous.clone(), previous])]),
                },
            );
        }
        let root = Type::Enum(format!("Deep{}", DEPTH - 1));
        let function = Type::FunctionValue {
            params: vec![FunctionValueParam {
                name: "handle".into(),
                mode: ParamMode::Owned,
                ty: Some(Type::Native(metadata::PG_RESULT.into())),
            }],
            return_type: Some(Box::new(Type::Native(metadata::MYSQL_CLIENT.into()))),
            body: vec![],
            body_id: None,
            is_async: false,
        };
        for (leaf, contains_function, contains_native) in [
            (Type::Int, false, false),
            (function, true, false),
            (Type::Unknown, true, false),
            (Type::Generic("T".into()), true, false),
            (Type::DynamicObject, true, false),
            (Type::KuValue, true, false),
            (Type::Native(metadata::BYTES.into()), false, false),
            (Type::Native(metadata::PG_RESULT.into()), false, true),
        ] {
            let payload = Type::Result(Box::new(Type::Task(Box::new(Type::Array(Box::new(
                Type::Object(HashMap::from([(
                    "payload".into(),
                    Type::Union(vec![Type::Bool, leaf]),
                )])),
            ))))));
            checker
                .enums
                .get_mut("Shared")
                .unwrap()
                .variants
                .insert("End".into(), vec![payload]);
            assert_eq!(
                checker.type_may_contain_function_value(&root),
                contains_function
            );
            assert_eq!(
                checker.type_contains_native_resource(&root),
                contains_native
            );
        }

        // A deep diamond DAG has exponentially many paths but only linearly
        // many nodes/edges. Each named layout is expanded once per query.
        let visited = std::cell::Cell::new(0usize);
        assert!(!checker.type_graph_any(&root, |_| {
            visited.set(visited.get() + 1);
            false
        }));
        assert!(visited.get() <= DEPTH * 3 + 32);
        for absent in [Type::Struct("Missing".into()), Type::Enum("Missing".into())] {
            assert!(!checker.type_may_contain_function_value(&absent));
            assert!(!checker.type_contains_native_resource(&absent));
        }
        eprintln!("{COMPLETED}");
    }
}
