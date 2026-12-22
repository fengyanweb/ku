use crate::span::Span;

mod compiled;
#[doc(hidden)]
pub mod input;
mod match_pattern;
pub(crate) use compiled::{reject_compiled_async, reject_compiled_async_expression};

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub items: Vec<Item>,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Import(ImportDecl),
    Function(FnDecl),
    Struct(StructDecl),
    Enum(EnumDecl),
    Module(ModuleDecl),
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub struct ImportDecl {
    pub kind: ImportKind,
    pub path: String,
    pub span: Span,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub enum ImportKind {
    Namespace(String),
    Named(Vec<ImportName>),
    Glob,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportName {
    pub source: String,
    pub alias: Option<String>,
    pub span: Span,
}

impl ImportName {
    pub fn local_name(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.source)
    }
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub struct FnDecl {
    pub name: String,
    pub is_async: bool,
    pub type_params: Vec<String>,
    pub params: Vec<Param>,
    pub return_type: Option<TypeName>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ParamMode {
    #[default]
    Owned,
    View,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub mode: ParamMode,
    pub name: String,
    pub ty: Option<TypeName>,
    pub span: Span,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub struct StructDecl {
    pub name: String,
    pub fields: Vec<Param>,
    pub span: Span,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub struct EnumDecl {
    pub name: String,
    pub variants: Vec<EnumVariant>,
    pub span: Span,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub struct EnumVariant {
    pub name: String,
    pub fields: Vec<Param>,
    pub span: Span,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub struct ModuleDecl {
    pub name: String,
    pub span: Span,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeName {
    Int,
    Float,
    Bool,
    String,
    Null,
    Array(Box<TypeName>),
    Result(Box<TypeName>),
    Function {
        params: Vec<TypeName>,
        /// One mode per parameter slot; this is not a first-class reference type.
        param_modes: Vec<ParamMode>,
        return_type: Box<TypeName>,
        is_async: bool,
    },
    Union(Vec<TypeName>),
    Custom(String),
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    VarDecl {
        name: String,
        mutable: bool,
        ty: Option<TypeName>,
        value: Expr,
        span: Span,
    },
    Assign {
        name: String,
        value: Expr,
        span: Span,
    },
    AssignTarget {
        target: AssignTarget,
        value: Expr,
        span: Span,
    },
    CompoundAssign {
        target: AssignTarget,
        op: BinaryOp,
        value: Expr,
        span: Span,
    },
    DestructureAssign {
        names: Vec<Option<String>>,
        values: Vec<Expr>,
        span: Span,
    },
    ObjectDestructureAssign {
        bindings: Vec<ObjectDestructureBinding>,
        rest: Option<ObjectDestructureRest>,
        value: Expr,
        span: Span,
    },
    If {
        condition: Expr,
        then_branch: Vec<Stmt>,
        else_branch: Vec<Stmt>,
        span: Span,
    },
    While {
        condition: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    For {
        name: String,
        iterable: Expr,
        body: Vec<Stmt>,
        span: Span,
    },
    Break {
        span: Span,
    },
    Continue {
        span: Span,
    },
    Function(FnDecl),
    Try {
        body: Vec<Stmt>,
        catch_name: Option<String>,
        catch_body: Vec<Stmt>,
        finally_body: Vec<Stmt>,
        span: Span,
    },
    Fail {
        value: Expr,
        span: Span,
    },
    Panic {
        value: Expr,
        span: Span,
    },
    Return {
        value: Option<Expr>,
        span: Span,
    },
    Print {
        value: Expr,
        span: Span,
    },
    Expr {
        expr: Expr,
        span: Span,
    },
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self { kind, span }
    }
}

/// A deliberately small effect-free subset used by the interpreter and native
/// lowering for local array self-appends. Calls (including clone), templates,
/// captures and Result propagation must keep the ordinary evaluation path.
pub(crate) fn is_pure_append_argument(expr: &Expr, receiver: &str) -> bool {
    match &expr.kind {
        ExprKind::Literal(literal) => !matches!(literal, Literal::TemplateString(_)),
        ExprKind::Variable(name) => name != receiver,
        ExprKind::Unary { expr, .. } | ExprKind::Field { target: expr, .. } => {
            is_pure_append_argument(expr, receiver)
        }
        ExprKind::Binary { left, right, .. } => {
            is_pure_append_argument(left, receiver) && is_pure_append_argument(right, receiver)
        }
        // Only the self-append proof has a receiver. Do not expand the
        // more general snapshot/alias checks that use the empty sentinel.
        ExprKind::StructLiteral { fields, .. } if !receiver.is_empty() => fields
            .iter()
            .all(|(_, field)| is_pure_append_argument(field, receiver)),
        ExprKind::Index { target, index } => {
            is_pure_append_argument(target, receiver) && is_pure_append_argument(index, receiver)
        }
        _ => false,
    }
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub enum AssignTarget {
    Variable(String),
    Index { target: Expr, index: Expr },
    Field { target: Expr, name: String },
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectDestructureBinding {
    pub field: String,
    pub local: Option<String>,
    pub default: Option<Expr>,
    pub span: Span,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectDestructureRest {
    pub local: Option<String>,
    pub span: Span,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Literal(Literal),
    Variable(String),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        left: Box<Expr>,
        op: BinaryOp,
        right: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Array(Vec<Expr>),
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    Field {
        target: Box<Expr>,
        name: String,
    },
    OptionalField {
        target: Box<Expr>,
        name: String,
    },
    StructLiteral {
        name: String,
        fields: Vec<(String, Expr)>,
    },
    ObjectLiteral {
        fields: Vec<(String, Expr)>,
    },
    Match {
        value: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Await(Box<Expr>),
    TryUnwrap {
        expr: Box<Expr>,
    },
    Function {
        params: Vec<FunctionParam>,
        return_type: Option<TypeName>,
        body: Vec<Stmt>,
    },
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub pattern: MatchPattern,
    pub guard: Option<Expr>,
    pub value: Expr,
    pub span: Span,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
pub enum MatchPattern {
    Wildcard,
    Binding(String),
    Literal(Literal),
    EnumVariant {
        enum_name: String,
        variant: String,
        fields: Vec<MatchPattern>,
    },
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionParam {
    pub mode: ParamMode,
    pub name: String,
    pub ty: Option<TypeName>,
    pub span: Span,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    Int(i64),
    Float(#[cfg_attr(not(target_arch = "wasm32"), serde(with = "float_bits"))] f64),
    Bool(bool),
    String(String),
    TemplateString(String),
    InputTemplate(Box<input::Template>),
    Null,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Negate,
    Not,
}

#[cfg_attr(
    not(target_arch = "wasm32"),
    derive(serde::Serialize, serde::Deserialize)
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    And,
    Or,
}

#[cfg(not(target_arch = "wasm32"))]
mod float_bits {
    use serde::{Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(value: &f64, encoder: S) -> Result<S::Ok, S::Error> {
        encoder.serialize_u64(value.to_bits())
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(decoder: D) -> Result<f64, D::Error> {
        u64::deserialize(decoder).map(f64::from_bits)
    }
}
