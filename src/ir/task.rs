//! Experimental typed frame IR. This is deliberately separate from synchronous
//! IR. Source lowering and execution remain separate consumers of this model.
//! Limits bound validation and planning of an already constructed frame graph.

use std::collections::{HashMap, VecDeque};

use super::IrType;
mod nullable;
use crate::{error::KuError, error::KuResult, span::Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TaskFunctionId(pub usize);
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SlotId(pub usize);
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StateId(pub usize);
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TaskScopeId(pub usize);
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TaskScopeExitId(pub usize);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskProgram {
    pub functions: Vec<TaskFunction>,
}

impl TaskProgram {
    pub(crate) fn uses_time_op(&self, method: TaskTime) -> bool {
        self.functions
            .iter()
            .flat_map(|f| &f.states)
            .flat_map(|s| &s.operations)
            .any(|op| {
                matches!(
                    op,
                    TaskOp::Collection {
                        operation: TaskCollectionOperation::Time(kind),
                        ..
                    } if *kind == method
                )
            })
    }

    pub(crate) fn text_ops(&self) -> impl Iterator<Item = TaskText> + '_ {
        self.functions
            .iter()
            .flat_map(|f| &f.states)
            .flat_map(|s| &s.operations)
            .filter_map(|op| match op {
                TaskOp::Collection {
                    operation: TaskCollectionOperation::Text(method),
                    ..
                } => Some(*method),
                TaskOp::TextSpan { kind, .. } => Some(match kind {
                    TaskSpan::TrimStep | TaskSpan::TrimCopy => TaskText::Trim,
                    TaskSpan::Slice => TaskText::Slice,
                    TaskSpan::Replace => TaskText::Replace,
                }),
                _ => None,
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskFunction {
    pub id: TaskFunctionId,
    pub name: String,
    pub slots: Vec<TaskSlot>,
    pub parameters: Vec<SlotId>,
    pub entry: StateId,
    pub states: Vec<TaskState>,
    /// The completion payload, including its single Result layer.
    pub result: IrType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSlot {
    pub ty: TaskSlotType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskSlotType {
    Value {
        ty: IrType,
        borrowed: bool,
    },
    /// Unique task owner, typed by its single-layer Result, not its callee ID.
    Task {
        result: IrType,
    },
    /// A top-level async function identity. No synchronous closure ABI or env.
    Callable {
        parameters: Vec<IrType>,
        result: IrType,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskState {
    pub operations: Vec<TaskOp>,
    pub terminator: TaskTerminator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskConstant {
    Int(i64),
    /// Preserve signed zero and keep equality reflexive. Only finite literals are lowered.
    FloatBits(u64),
    Bool(bool),
    Null,
    Str(String),
    UnitEnum {
        tag: i32,
    },
    Ok(Box<TaskConstant>),
    Err {
        result: IrType,
        domain: String,
        code: String,
        message: String,
    },
}

/// Frame-local binary operations; opaque values never enter Task outcomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskBytesOperation {
    FromStr,
    FromArray,
    Clone,
    Len,
    Get,
    ToStr,
}

/// The fixed configuration order is host, port, connect/read/write timeout,
/// maximum read, TLS, TLS server name, and TLS CA PEM. Other operations use
/// only client at index zero and optional data/length at index one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskNetOperation {
    Connect,
    Read,
    Write,
    Close,
    HttpGet,
    HttpPost,
    HttpRequest,
    /// A read-only frame-owned object, normalized when publishing the job.
    HttpRequestObject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskPgResultOperation {
    Rows,
    Cols,
    Value,
    ValueInt,
    ValueBool,
    IsNull,
}

/// Frame-local JSON only. Access follows the existing dynamic-value contract:
/// Encode/Get borrow; Take/AsInt/AsStr consume their source owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskJsonOperation {
    Encode,
    /// Eagerly evaluated, separate default. On a miss its string storage
    /// moves to dst. A following Drop retires the original or empty slot.
    GetOr(SlotId),
    Get,
    /// Structural object lookup without ? returns a scalar, failing hard on a missing key.
    RequiredGet,
    Take,
    AsInt,
    AsStr,
}

/// Unary operations read a Value slot without consuming it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskUnaryOp {
    Negate,
    Not,
    EnumTag,
    EnumFromInt { tag: i32 },
    EnumPayloadInt { tag: i32 },
}

/// Logical And/Or are intentionally absent: they require Branch/Jump control
/// flow so a raw producer cannot hide eager side effects in a binary operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskBinaryOp {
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskText {
    Trim,
    Lower,
    Upper,
    Split,
    Lines,
    Chars,
    Join,
    IndexOf,
    StartsWith,
    EndsWith,
    ParseInt,
    ParseFloat,
    Slice,
    Replace,
}

impl TaskText {
    pub(crate) fn intrinsic(self) -> &'static str {
        use TaskText::*;
        match self {
            Trim => "string.trim",
            Lower => "string.lower",
            Upper => "string.upper",
            Split => "string.split",
            Lines => "string.lines",
            Chars => "string.chars",
            Join => "array.join",
            IndexOf => "string.index_of",
            StartsWith => "string.starts_with",
            EndsWith => "string.ends_with",
            ParseInt => "string.parse_int",
            ParseFloat => "string.parse_float",
            Slice => "string.slice",
            Replace => "string.replace",
        }
    }
    pub(crate) fn signature(self) -> (IrType, bool, IrType) {
        use TaskText::*;
        let strings = || IrType::Array(Box::new(IrType::Str));
        let number = |ty| IrType::Result(Box::new(ty));
        match self {
            Trim | Lower | Upper => (IrType::Str, false, IrType::Str),
            Split | Lines | Chars => (IrType::Str, self == Split, strings()),
            Join => (strings(), true, IrType::Str),
            IndexOf => (IrType::Str, true, IrType::Int),
            StartsWith | EndsWith => (IrType::Str, true, IrType::Bool),
            ParseInt => (IrType::Str, false, number(IrType::Int)),
            ParseFloat => (IrType::Str, false, number(IrType::Float)),
            Slice => (IrType::Str, false, number(IrType::Str)),
            Replace => (IrType::Str, true, IrType::Str),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskSpan {
    TrimStep,
    TrimCopy,
    Slice,
    Replace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskTime {
    IsLeap,
    DaysInMonth,
    SteadyMillis,
    Now,
    UnixNow,
    Instant,
    FromUnix,
    FromMillis,
    Unix,
    Millis,
    Elapsed,
    Compare,
}

impl TaskTime {
    /// Arity, homogeneous input type, output type. Both lowering and untrusted
    /// IR validation use the same signature. No clock value is an integer slot.
    pub(crate) fn signature(self) -> (usize, IrType, IrType) {
        let time = || IrType::Named(super::TIME_TYPE.into());
        match self {
            Self::IsLeap => (1, IrType::Int, IrType::Bool),
            Self::DaysInMonth => (2, IrType::Int, IrType::Result(Box::new(IrType::Int))),
            Self::SteadyMillis | Self::Now | Self::UnixNow => (0, IrType::Int, IrType::Int),
            Self::Instant => (0, IrType::Int, time()),
            Self::FromUnix | Self::FromMillis => (1, IrType::Int, time()),
            Self::Unix | Self::Millis | Self::Elapsed => (1, time(), IrType::Int),
            Self::Compare => (2, time(), IrType::Int),
        }
    }
}

pub(crate) fn local_time_type(ty: &IrType) -> bool {
    matches!(ty, IrType::Named(name) if name == super::TIME_TYPE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskCollectionOperation {
    Time(TaskTime),
    Text(TaskText),
    Math(u8),
    MapBuffer,
    /// Read a homogeneous field selected by a runtime string, without
    /// boxing the record or borrowing a pointer across a suspension.
    MapField,
    Concat,
    Push,
    First,
    Last,
    NullableNull,
    NullableSome,
    NullableClone,
    NullableView,
    NullableViewEnd,
    NullableTake,
    NullableIsNull,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskOp {
    /// A checked, finite ordinary computation. C generation must bind this
    /// identity and signature to the same ordinary IR program before emitting it.
    SyncCall {
        dst: SlotId,
        callsite: Span,
        function: super::FunctionId,
        name: String,
        parameters: Vec<IrType>,
        result: IrType,
        arguments: Vec<SlotId>,
        /// Bit i passes argument i as a read-only pointer for this call only.
        /// An owned string in a frame remains owned and live on both exits.
        string_views: u64,
    },
    /// Move the sole owned string between its enum alternative and a string slot.
    EnumStringMove {
        dst: SlotId,
        src: SlotId,
        tag: i32,
    },
    /// Assemble the exact generated layout in declaration order.
    RecordMake {
        dst: SlotId,
        elements: Vec<SlotId>,
    },
    /// Read a checked field path, moving only during consuming destructure.
    RecordField {
        dst: SlotId,
        src: SlotId,
        path: Vec<(String, bool)>,
        take: bool,
    },
    /// Bounded synchronous collection work inside the existing Task frame.
    Collection {
        dst: SlotId,
        source: Option<SlotId>,
        other: Option<SlotId>,
        operation: TaskCollectionOperation,
    },
    /// Dedicated Jump marker. Cancellation enters cleanup with this marker's
    /// parent chain, so the body cannot be replayed by a later cancellation.
    FinallyEnter {
        cleanup: StateId,
    },
    FinallyLeave {
        cleanup: StateId,
    },
    /// A nonlocal ordinary exit carries one deadline through all its finally
    /// bodies and intervening lexical Task drains. Nested overrides reuse it.
    FinallyUnwindBegin,
    FinallyUnwindEnd,
    /// Internal nonlocal cleanup boundary, not a deadline or suspension.
    ScopeExitBegin {
        exit: TaskScopeExitId,
        retain: Option<TaskScopeId>,
    },
    ScopeExitEnd {
        exit: TaskScopeExitId,
    },
    /// Lexical owner declaration only: no initialization, allocation or deadline.
    ScopeEnter {
        scope: TaskScopeId,
        tasks: Vec<SlotId>,
    },
    Init {
        dst: SlotId,
        value: TaskConstant,
    },
    InitCallable {
        dst: SlotId,
        function: TaskFunctionId,
    },
    /// Explicit clone or read-only call snapshot; the fixed identity allocates nothing.
    CloneCallable {
        dst: SlotId,
        src: SlotId,
    },
    /// Typed vector. Move owned strings or rows only after allocation.
    ArrayMake {
        dst: SlotId,
        elements: Vec<SlotId>,
    },
    /// Independent read-only snapshot; successful leaves become dst owners.
    ArrayClone {
        dst: SlotId,
        src: SlotId,
    },
    ArrayLen {
        dst: SlotId,
        src: SlotId,
    },
    /// Read-only Unicode scalar count, or stored UTF-8 byte length.
    StringLen {
        dst: SlotId,
        src: SlotId,
        bytes: bool,
    },
    /// Source plus two operands. Only TrimStep mutates its two private cursors.
    TextSpan {
        dst: SlotId,
        source: SlotId,
        left: SlotId,
        right: SlotId,
        kind: TaskSpan,
    },
    /// Advance a bounded substring search and write its status. The two Copy
    /// cursors are already initialized and the input strings stay owned.
    StringContainsStep {
        dst: SlotId,
        haystack: SlotId,
        needle: SlotId,
        offset: SlotId,
        matched: SlotId,
    },
    /// Independent string owner; static strings retain their immutable storage.
    StringClone {
        dst: SlotId,
        src: SlotId,
    },
    /// Existing str() primitive: read the source once without consuming it.
    /// Integer output uses the allocation host; str output is an owned clone.
    PrimitiveString {
        dst: SlotId,
        src: SlotId,
    },
    /// Read both completed operands without consuming either input owner.
    StringConcat {
        dst: SlotId,
        left: SlotId,
        right: SlotId,
    },
    /// Recoverable read: primitive payloads copy, strings become independent owners.
    /// Neither the array nor the materialized integer index is consumed.
    ArrayTryGet {
        dst: SlotId,
        array: SlotId,
        index: SlotId,
    },
    /// Copy a scalar, read one owned string, or create a checked local view.
    ArrayRead {
        dst: SlotId,
        array: SlotId,
        index: SlotId,
    },
    /// Write a scalar or append one managed result to its bounded map output.
    ArrayStore {
        array: SlotId,
        index: SlotId,
        value: SlotId,
    },
    /// Loop extraction copies scalars or moves and clears managed elements.
    ArrayTake {
        dst: SlotId,
        array: SlotId,
        index: SlotId,
    },
    Bytes {
        operation: TaskBytesOperation,
        dst: SlotId,
        src: SlotId,
        index: Option<SlotId>,
    },
    Copy {
        dst: SlotId,
        src: SlotId,
    },
    Move {
        dst: SlotId,
        src: SlotId,
    },
    Unary {
        dst: SlotId,
        op: TaskUnaryOp,
        src: SlotId,
    },
    Binary {
        dst: SlotId,
        op: TaskBinaryOp,
        left: SlotId,
        right: SlotId,
    },
    /// Construct ok(source): Copy primitives remain initialized, owned payloads move.
    WrapOk {
        dst: SlotId,
        src: SlotId,
    },
    /// Move a string into the language's ordinary ku/fail Error payload.
    MakeError {
        dst: SlotId,
        message: SlotId,
    },
    /// Move one bare Error into a Result, without changing its fields.
    WrapError {
        dst: SlotId,
        src: SlotId,
    },
    /// Project an Error field as an independent owned string.
    ErrorField {
        dst: SlotId,
        src: SlotId,
        field: String,
    },
    HttpMapGet {
        dst: SlotId,
        request: SlotId,
        key: SlotId,
        map: String,
    },
    PgResult {
        dst: SlotId,
        source: SlotId,
        row: Option<SlotId>,
        col: Option<SlotId>,
        operation: TaskPgResultOperation,
    },
    /// Parse with the existing strict engine; the text is read, never consumed.
    JsonDecode {
        dst: SlotId,
        text: SlotId,
    },
    JsonValue {
        dst: SlotId,
        source: SlotId,
        key: Option<SlotId>,
        operation: TaskJsonOperation,
    },
    /// Fields are materialized once, in source order. Owned field payloads move
    /// even on construction failure; no frame retains aliases into the object.
    JsonObject {
        dst: SlotId,
        fields: Vec<(String, SlotId)>,
    },
    /// Static scalar object keys are canonicalized only after every source
    /// expression has been materialized, left to right, exactly once.
    JsonEncodeObject {
        dst: SlotId,
        fields: Vec<(String, SlotId)>,
    },
    /// Mutate only an owned HTTP response's string header map. Key/value remain
    /// independently owned operands, and allocation is hosted and prepaid.
    HttpHeaderSet {
        response: SlotId,
        key: SlotId,
        value: SlotId,
    },
    /// HTTP response construction moves an optional string payload. `kind`
    /// uses 0=text, 1=html, 2=empty, 3=redirect; status is a Copy int.
    HttpResponse {
        dst: SlotId,
        body: Option<SlotId>,
        status: Option<SlotId>,
        kind: u32,
    },
    Read {
        slot: SlotId,
    },
    /// Reject a negative, already materialized integer iteration bound.
    /// This is a read-only runtime guard, not a new loop or scheduling ABI.
    CheckForLimit {
        slot: SlotId,
    },
    Drop {
        slot: SlotId,
    },
    DropIfInit {
        slot: SlotId,
    },
    Start {
        dst: SlotId,
        function: TaskFunctionId,
        arguments: Vec<SlotId>,
    },
    StartIndirect {
        dst: SlotId,
        callee: SlotId,
        arguments: Vec<SlotId>,
    },
    Print {
        value: SlotId,
        newline: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskTerminator {
    /// Stop for normal inner-scope handoff/ACK. Ready clears this scope's Task
    /// owners; cancellation hands off ALL Task owners before cleanup. This may
    /// finish immediately and is not a guaranteed-progress suspension.
    ScopeDrain {
        scope: TaskScopeId,
        ready: StateId,
        cleanup: StateId,
    },
    Jump {
        target: StateId,
    },
    Branch {
        condition: SlotId,
        then_state: StateId,
        else_state: StateId,
    },
    Suspend {
        resume: StateId,
        cleanup: StateId,
    },
    /// Pending retains the hidden owner without entering either successor.
    /// Ready consumes it and initializes dst; host cleanup first transfers all
    /// Task slots before entering the Value-only cleanup successor.
    Await {
        task: SlotId,
        dst: SlotId,
        ready: StateId,
        cleanup: StateId,
    },
    /// Wait for one integer-millisecond std.time.sleep call. The argument is
    /// already materialized; only ready initializes the null Result destination.
    Timer {
        millis: SlotId,
        dst: SlotId,
        ready: StateId,
        cleanup: StateId,
    },
    /// A synchronous std.fs write is executed by the fixed native blocking
    /// pool. Inputs are read-only views; a private instance token owns copies.
    /// Only ready initializes dst, and cancellation must retire the real job.
    BlockingWrite {
        path: SlotId,
        content: SlotId,
        dst: SlotId,
        ready: StateId,
        cleanup: StateId,
    },
    /// A read-only path produces an independently owned string Result. A
    /// refined nullable string uses its owning slot and must be present.
    BlockingRead {
        path: SlotId,
        dst: SlotId,
        ready: StateId,
        cleanup: StateId,
    },
    /// A directory read owns its independently allocated, sorted string array.
    BlockingReadDir {
        path: SlotId,
        dst: SlotId,
        ready: StateId,
        cleanup: StateId,
    },
    /// A path check runs in the same fixed pool and initializes a Copy bool.
    /// Missing or invalid paths are false; admission failures are runtime exits.
    BlockingExists {
        path: SlotId,
        dst: SlotId,
        ready: StateId,
        cleanup: StateId,
    },
    /// A bounded pool job takes the client's physical owner while Pending.
    /// The logical slot remains initialized but contains NULL; normal DONE
    /// restores it before ready, while cancellation drops the job owner later.
    BlockingNet {
        operation: TaskNetOperation,
        inputs: [Option<SlotId>; 9],
        dst: SlotId,
        ready: StateId,
        cleanup: StateId,
    },
    /// One shared-pool lease, suspended on socket readiness or pool admission.
    /// The captured-client token pins its existing closure cell; it is never a
    /// fresh per-request pool or an arbitrary reference crossing suspension.
    PgQuery {
        client: SlotId,
        sql: SlotId,
        params: SlotId,
        /// Present only for native binary exact-one queries. These owned
        /// schema arrays remain pinned with SQL/params until physical retirement.
        typed: Option<(SlotId, SlotId)>,
        dst: SlotId,
        ready: StateId,
        cleanup: StateId,
    },
    TryResult {
        src: SlotId,
        ok_value: SlotId,
        err_result: SlotId,
        ok: StateId,
        err: StateId,
    },
    Complete {
        value: SlotId,
    },
    /// Stage a whole-function user Result without publishing or dropping Values.
    /// The generated adapter must hand off all Task owners before finish-exit
    /// glue clears remaining Owned Values. This has no normal successor.
    Exit {
        value: SlotId,
    },
    /// Only valid in cancellation regions reached from suspension cleanup.
    Terminate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskLimits {
    pub max_functions: usize,
    pub max_states: usize,
    pub max_slots: usize,
    pub max_operations: usize,
    pub max_literal_bytes: usize,
    pub max_analysis_work: usize,
}

impl Default for TaskLimits {
    fn default() -> Self {
        Self {
            max_functions: 64,
            max_states: 256,
            max_slots: 64,
            max_operations: 4096,
            max_literal_bytes: 1_000_000,
            max_analysis_work: 1_000_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskFramePlan {
    pub functions: Vec<TaskFunctionFrame>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskFunctionFrame {
    pub function: TaskFunctionId,
    /// Requires adapter host services (Task slots, Start/Await, or staged Exit).
    pub hosted: bool,
    /// Derived from actual Exit terminators, never a caller-supplied IR switch.
    /// The backend must implement staged exit and mandatory finish-exit glue.
    pub exit_bridge: bool,
    /// Every declared Task slot. The host owns their final-drain responsibility.
    pub scope_task_mask: u64,
    /// Dense immutable descriptors; implicit ROOT uses scope_task_mask at Exit.
    pub scopes: Vec<TaskScopeFrame>,
    /// Derived operation boundaries only. Runtime lowering remains gated.
    pub scope_exits: TaskScopeExitPlan,
    /// Original dense SlotIds: parameters plus live values crossing suspension.
    pub slots: Vec<SlotId>,
    /// Additional storage for cooperative yields at any verified state edge.
    /// Scalar intermediates dead at every edge remain ordinary C locals.
    pub cooperative_slots: Vec<SlotId>,
    pub suspensions: Vec<TaskSuspensionLive>,
    /// Verified reaching identities for each indirect Start, in source CFG order.
    pub indirect_calls: Vec<TaskIndirectCallPlan>,
    /// Exact identities proved at admitted direct Start sites. Empty domains
    /// make a callable-parameter factory unavailable, rather than inventing IDs.
    pub callable_parameters: Vec<TaskCallableParameterPlan>,
    pub finally: TaskFinallyPlan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskCallableParameterPlan {
    pub slot: SlotId,
    pub targets: Vec<TaskFunctionId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskFinallyPlan {
    /// Cancellation/failure continuation at each dispatch boundary.
    pub state_cleanup: Vec<Option<StateId>>,
    /// A protected body owns only the temporaries born in its own region.
    pub regions: Vec<Option<StateId>>,
    pub region_slots: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskIndirectCallPlan {
    pub state: StateId,
    pub operation: usize,
    pub targets: Vec<TaskFunctionId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskScopeFrame {
    pub scope: TaskScopeId,
    pub task_mask: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskScopeExitFrame {
    pub exit: TaskScopeExitId,
    pub begin: StateId,
    pub end: StateId,
    pub retain: Option<TaskScopeId>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskScopeExitPlan {
    pub operations: Vec<TaskScopeExitFrame>,
    /// Active operation on normal state entry; cleanup states are None.
    /// Empty when no marker exists, avoiding a legacy-path allocation.
    pub state_operations: Vec<Option<TaskScopeExitId>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskSuspensionLive {
    pub state: StateId,
    /// Union of normal-resume and cancellation-cleanup live values. Includes
    /// ScopeDrain storage boundaries, not a proof of mandatory suspension.
    pub slots: Vec<SlotId>,
}

fn invalid(message: &str) -> KuError {
    KuError::runtime(format!("invalid task frame IR: {message}"), Span::default())
}

fn primitive(ty: &IrType) -> bool {
    matches!(ty, IrType::Int | IrType::Bool | IrType::Null | IrType::Str)
}

pub(crate) fn local_bytes_type(ty: &IrType) -> bool {
    matches!(ty, IrType::Named(name) if name == "__ku_bytes")
        || matches!(ty, IrType::Result(inner) if matches!(inner.as_ref(), IrType::Named(name) if name == "__ku_bytes"))
}
pub(crate) fn local_net_type(ty: &IrType) -> bool {
    matches!(ty, IrType::Named(name) if name == "__ku_net_client")
        || matches!(ty, IrType::Result(inner) if matches!(inner.as_ref(), IrType::Named(name) if name == "__ku_net_client"))
}
pub(crate) fn pg_capture_type(ty: &IrType) -> bool {
    matches!(ty, IrType::Named(name) if name == "__ku_pg_capture")
}
pub(crate) fn local_pg_type(ty: &IrType) -> bool {
    pg_capture_type(ty)
        || matches!(ty, IrType::Named(name) if name == "__ku_pg_result")
        || matches!(ty, IrType::Result(inner) if matches!(inner.as_ref(), IrType::Named(name) if name == "__ku_pg_result"))
}
pub(crate) fn json_scalar(ty: &IrType) -> bool {
    primitive(ty) || *ty == IrType::Float
}

pub(crate) fn json_value_type(ty: &IrType) -> bool {
    matches!(ty, IrType::Named(name) if name == "__ku_value")
}
pub(crate) fn local_json_type(ty: &IrType) -> bool {
    json_value_type(ty) || matches!(ty, IrType::Result(inner) if json_value_type(inner))
}
pub(crate) fn nullable_leaf(ty: &IrType) -> bool {
    matches!(ty, IrType::Nullable(inner) if primitive(inner))
}
pub(crate) fn record_type(ty: &IrType) -> bool {
    matches!(ty, IrType::Named(name) if name.starts_with("__ku_task_record_"))
}

/// Nominal identity, independent of the supported Task layout of its variants.
pub(crate) fn enum_name(ty: &IrType) -> Option<&str> {
    match ty {
        IrType::Named(name) => super::enum_type_name(name),
        _ => None,
    }
}

fn enum_result(ty: &IrType) -> bool {
    matches!(ty, IrType::Result(inner) if enum_name(inner).is_some())
}

pub(crate) fn enum_layout<'a>(
    layouts: &'a super::IrLayoutTable,
    ty: &IrType,
) -> Option<&'a super::IrEnumLayout> {
    let name = enum_name(ty)?;
    layouts.enums.iter().find(|layout| layout.name == name)
}

fn single_payload_variant(layout: &super::IrEnumLayout) -> Option<&super::IrVariantLayout> {
    if layout.variants.len() > 64 {
        return None;
    }
    let mut payloads = layout
        .variants
        .iter()
        .filter(|variant| !variant.fields.is_empty());
    let variant = payloads.next()?;
    match variant.fields.as_slice() {
        [field] if field.offset == 0 && !field.is_async_callable && payloads.next().is_none() => {
            Some(variant)
        }
        _ => None,
    }
}

pub(crate) fn enum_int_variant(layout: &super::IrEnumLayout) -> Option<&super::IrVariantLayout> {
    single_payload_variant(layout).filter(|variant| variant.fields[0].ty == IrType::Int)
}

pub(crate) fn enum_str_variant(layout: &super::IrEnumLayout) -> Option<&super::IrVariantLayout> {
    single_payload_variant(layout).filter(|variant| variant.fields[0].ty == IrType::Str)
}

pub(crate) fn enum_variant_layout_supported(layout: &super::IrEnumLayout) -> bool {
    layout
        .variants
        .iter()
        .all(|variant| variant.fields.is_empty())
        || single_payload_variant(layout)
            .is_some_and(|variant| matches!(variant.fields[0].ty, IrType::Int | IrType::Str))
}

pub(crate) fn unit_enum_layout<'a>(
    layouts: &'a super::IrLayoutTable,
    ty: &IrType,
) -> Option<&'a super::IrEnumLayout> {
    // The caller uses a table already checked for supported variant layouts.
    enum_layout(layouts, ty).filter(|layout| single_payload_variant(layout).is_none())
}

pub(crate) fn enum_int_layout<'a>(
    layouts: &'a super::IrLayoutTable,
    ty: &IrType,
) -> Option<&'a super::IrVariantLayout> {
    enum_layout(layouts, ty).and_then(enum_int_variant)
}

pub(crate) fn enum_str_layout<'a>(
    layouts: &'a super::IrLayoutTable,
    ty: &IrType,
) -> Option<&'a super::IrVariantLayout> {
    enum_layout(layouts, ty).and_then(enum_str_variant)
}

pub(crate) fn string_enum_value(layouts: &super::IrLayoutTable, ty: &IrType) -> bool {
    enum_str_layout(
        layouts,
        match ty {
            IrType::Result(payload) => payload,
            ty => ty,
        },
    )
    .is_some()
}

/// This check also bounds generated traversal of owned storage and byte ranges.
pub(crate) fn record_layout_supported(layouts: &super::IrLayoutTable, name: &str) -> bool {
    fn visit(
        layouts: &super::IrLayoutTable,
        name: &str,
        depth: usize,
        remaining: &mut usize,
    ) -> bool {
        if depth == 0 {
            return false;
        }
        let Some(layout) = layouts.structs.iter().find(|layout| layout.name == name) else {
            return false;
        };
        if layout.fields.len() > *remaining {
            return false;
        }
        *remaining -= layout.fields.len();
        layout.fields.iter().all(|field| match &field.ty {
            IrType::Named(name) if record_type(&field.ty) => {
                visit(layouts, name, depth - 1, remaining)
            }
            IrType::Nullable(inner) if record_type(inner) => match inner.as_ref() {
                IrType::Named(name) => visit(layouts, name, depth - 1, remaining),
                _ => false,
            },
            IrType::Float => {
                super::task_lower::sums::valid_layout(&IrType::Named(name.into()), layouts)
            }
            ty => primitive(ty) || nullable_leaf(ty) || unit_enum_layout(layouts, ty).is_some(),
        })
    }
    visit(layouts, name, 8, &mut 64)
}

pub(crate) fn nullable_record(ty: &IrType) -> bool {
    matches!(ty, IrType::Nullable(inner) if record_type(inner))
}

fn verify_record_reference(layouts: &super::IrLayoutTable, ty: &IrType) -> bool {
    let ty = if let IrType::Array(element) = ty {
        element
    } else {
        ty
    };
    let ty = if let IrType::Result(inner) = ty {
        inner
    } else {
        ty
    };
    let ty = if let IrType::Nullable(inner) = ty {
        inner
    } else {
        ty
    };
    if enum_name(ty).is_some() {
        return enum_layout(layouts, ty).is_some();
    }
    !record_type(ty)
        || matches!(ty, IrType::Named(name)
        if layouts.structs.iter().any(|layout| layout.name == *name))
}

fn parameter_type(ty: &IrType) -> bool {
    *ty == IrType::Float
        || primitive(ty)
        || nullable_leaf(ty)
        || error_type(ty)
        || frame_array(ty)
        || (result_type(ty) && !enum_result(ty))
        || http_type(ty)
        || pg_capture_type(ty)
        || record_type(ty)
        || nullable_record(ty)
        || enum_name(ty).is_some()
}
fn value_type(ty: &IrType) -> bool {
    parameter_type(ty)
        || local_map_array(ty)
        || local_time_type(ty)
        || enum_result(ty)
        || pg_params_array(ty)
        || local_bytes_type(ty)
        || local_net_type(ty)
        || local_pg_type(ty)
        || local_json_type(ty)
}

fn verified_parameter_type(layouts: &super::IrLayoutTable, ty: &IrType) -> bool {
    parameter_type(ty)
        && (enum_name(ty).is_none() || unit_enum_layout(layouts, ty).is_some())
        && verify_record_reference(layouts, ty)
}

/// A local-only typed PostgreSQL parameter vector. It cannot become a Task
/// parameter/result, and its construction accepts only scalar tagged leaves.
pub(crate) fn pg_params_array(ty: &IrType) -> bool {
    matches!(ty, IrType::Array(inner) if matches!(inner.as_ref(), IrType::Named(name) if name == "__ku_value"))
}

pub(crate) fn flat_array(ty: &IrType) -> bool {
    matches!(ty, IrType::Array(inner) if matches!(inner.as_ref(), IrType::Int | IrType::Bool | IrType::Str | IrType::Float))
}

/// Float-only vectors opt into typed layout generation and display helpers.
pub(crate) fn float_array(mut ty: &IrType) -> bool {
    let depth = array_layers(ty);
    if depth == 0 {
        return false;
    }
    for _ in 0..depth {
        let IrType::Array(inner) = ty else {
            return false;
        };
        ty = inner;
    }
    *ty == IrType::Float
}

/// Two-level arrays have their own transfer guards. Their leaf types exclude
/// tagged PostgreSQL parameters, arbitrary records and unbounded nesting.
pub(crate) fn local_rows(ty: &IrType) -> bool {
    matches!(ty, IrType::Array(element) if flat_array(element) && !float_array(element))
}

/// Match the language's type-depth bound even for synthetic Task IR. Only
/// the listed leaf representations have an owned vector transfer ABI.
pub(crate) const MAX_ARRAY_LAYERS: usize = 32;

pub(crate) fn array_layers(mut ty: &IrType) -> usize {
    let mut depth = 0;
    while let IrType::Array(item) = ty {
        depth += 1;
        if depth > MAX_ARRAY_LAYERS {
            return 0;
        }
        ty = item;
    }
    if matches!(ty, IrType::Int | IrType::Bool | IrType::Str | IrType::Float) {
        depth
    } else {
        0
    }
}

pub(crate) fn local_layers(ty: &IrType) -> bool {
    // Use generated typed guards for new row layouts, preserving the
    // existing fixed scalar-row ABI for older programs.
    array_layers(ty) >= 3 || (array_layers(ty) == 2 && float_array(ty))
}

pub(crate) fn frame_array(ty: &IrType) -> bool {
    array_layers(ty) != 0
}

/// Local-only element layouts reuse their typed C move/drop operations.
/// They may be suspended in an owning frame but do not enter the outcome
/// union or the public adapter's parameter ABI.
pub(crate) fn local_map_element(ty: &IrType) -> bool {
    record_type(ty)
        || matches!(ty, IrType::Nullable(inner) if matches!(**inner,IrType::Int | IrType::Bool | IrType::Str))
        || matches!(ty, IrType::Result(inner) if json_scalar(inner))
}

pub(crate) fn local_map_array(ty: &IrType) -> bool {
    matches!(ty, IrType::Array(element) if local_map_element(element))
}

pub(crate) fn stored_array(ty: &IrType) -> bool {
    frame_array(ty) || local_map_array(ty)
}

pub(crate) fn element_needs_move(ty: &IrType) -> bool {
    matches!(ty, IrType::Str | IrType::Result(_))
        || matches!(ty, IrType::Nullable(inner) if **inner==IrType::Str)
        || frame_array(ty)
        || record_type(ty)
}

pub(crate) fn array_result(ty: &IrType) -> bool {
    matches!(ty, IrType::Result(inner) if frame_array(inner))
}

pub(crate) fn error_type(ty: &IrType) -> bool {
    matches!(ty, IrType::Named(name) if name == "__ku_error_type")
}
pub(crate) fn http_request_type(ty: &IrType) -> bool {
    matches!(ty,IrType::Named(name) if name=="__ku_http_request")
}
pub(crate) fn http_response_type(ty: &IrType) -> bool {
    matches!(ty,IrType::Named(name) if name=="__ku_http_response")
}
pub(crate) fn http_type(ty: &IrType) -> bool {
    http_request_type(ty)
        || http_response_type(ty)
        || matches!(ty,IrType::Result(inner) if http_response_type(inner))
}

fn result_type(ty: &IrType) -> bool {
    matches!(ty, IrType::Result(inner) if **inner == IrType::Float || primitive(inner) || nullable_leaf(inner) || frame_array(inner) || http_response_type(inner) || record_type(inner) || enum_name(inner).is_some() || matches!(inner.as_ref(), IrType::Named(name) if name == "__ku_pg_result"))
}

fn copy_type(ty: &IrType) -> bool {
    matches!(
        ty,
        IrType::Float | IrType::Int | IrType::Bool | IrType::Null
    ) || local_time_type(ty)
        || matches!(ty, IrType::Nullable(inner) if copy_type(inner))
}

pub(crate) fn sync_call_value_type(ty: &IrType) -> bool {
    primitive(ty) || *ty == IrType::Float || nullable_leaf(ty)
}

// A read-only scalar view and an owned scalar have identical C calling
// conventions. No pointer to a frame slot can cross this call or a yield.
// Resource-bearing views need a different bridge and remain inadmissible.
pub(crate) fn sync_call_mode(ty: &IrType, mode: crate::ast::ParamMode) -> bool {
    match mode {
        crate::ast::ParamMode::Owned => true,
        crate::ast::ParamMode::View => copy_type(ty),
    }
}

pub(crate) fn sync_call_result_type(ty: &IrType) -> bool {
    *ty == IrType::Void
        || sync_call_value_type(ty)
        || matches!(ty, IrType::Result(inner) if sync_call_value_type(inner))
}

/// These operations need the current allocation host even in a leaf Task.
/// Share this selection with C frame validation and adapter charge projection.
pub(crate) fn requires_string_allocation_host(operation: &TaskOp) -> bool {
    // A valid ArrayTryGet already has a flat array slot requiring hosted storage.
    // Only its str branch clones; int/bool branches neither clone nor allocate.
    matches!(
        operation,
        TaskOp::SyncCall { .. }
            | TaskOp::Collection {
                operation: TaskCollectionOperation::Time(TaskTime::DaysInMonth)
                    | TaskCollectionOperation::Text(_)
                    | TaskCollectionOperation::MapBuffer
                    | TaskCollectionOperation::MapField
                    | TaskCollectionOperation::Concat
                    | TaskCollectionOperation::Push
                    | TaskCollectionOperation::First
                    | TaskCollectionOperation::Last
                    | TaskCollectionOperation::NullableClone,
                ..
            }
            | TaskOp::Bytes { .. }
            | TaskOp::ErrorField { .. }
            | TaskOp::RecordField { take: false, .. }
            | TaskOp::HttpMapGet { .. }
            | TaskOp::HttpHeaderSet { .. }
            | TaskOp::PgResult { .. }
            | TaskOp::JsonEncodeObject { .. }
            | TaskOp::JsonDecode { .. }
            | TaskOp::JsonValue { .. }
            | TaskOp::JsonObject { .. }
            | TaskOp::StringClone { .. }
            | TaskOp::PrimitiveString { .. }
            | TaskOp::TextSpan { .. }
            | TaskOp::StringConcat { .. }
            | TaskOp::ArrayRead { .. }
            | TaskOp::ArrayTryGet { .. }
    )
}

/// The source lowering commits an owned replacement through this exact pair.
/// Share the bounded predicate with the adapter so typed charge reconciliation
/// never references owned locals omitted from the persistent frame plan.
pub(crate) fn replaces_owned_value(
    function: &TaskFunction,
    previous: Option<&TaskOp>,
    operation: &TaskOp,
) -> bool {
    let (Some(TaskOp::DropIfInit { slot }), TaskOp::Move { dst, .. }) = (previous, operation)
    else {
        return false;
    };
    slot == dst
        && matches!(function.slots.get(dst.0), Some(TaskSlot {
            ty: TaskSlotType::Value { ty, borrowed: false }
        }) if matches!(ty, IrType::Str | IrType::Result(_)) || stored_array(ty) || pg_params_array(ty) || error_type(ty) || http_type(ty))
}

fn slot_type(slot: &TaskSlot) -> KuResult<(&IrType, bool)> {
    match &slot.ty {
        TaskSlotType::Value { ty, borrowed } => Ok((ty, *borrowed)),
        TaskSlotType::Task { .. } => Err(invalid("operation requires a Value slot, not a Task")),
        TaskSlotType::Callable { .. } => {
            Err(invalid("operation requires a Value slot, not a callable"))
        }
    }
}

fn bit(slot: SlotId) -> u64 {
    1u64 << slot.0
}

fn slots(mask: u64) -> Vec<SlotId> {
    (0..64)
        .filter(|index| mask & (1u64 << index) != 0)
        .map(SlotId)
        .collect()
}

fn add_bounded(total: &mut usize, amount: usize, limit: usize, message: &str) -> KuResult<()> {
    *total = total
        .checked_add(amount)
        .filter(|sum| *sum <= limit)
        .ok_or_else(|| invalid(message))?;
    Ok(())
}

struct Budget {
    remaining: usize,
}

impl Budget {
    fn spend(&mut self) -> KuResult<()> {
        self.spend_many(1)
    }

    fn spend_many(&mut self, work: usize) -> KuResult<()> {
        self.remaining = self
            .remaining
            .checked_sub(work)
            .ok_or_else(|| invalid("analysis work limit exceeded"))?;
        Ok(())
    }
}

fn constant_type(value: &TaskConstant) -> KuResult<IrType> {
    fn scalar(value: &TaskConstant) -> KuResult<IrType> {
        match value {
            TaskConstant::Int(_) => Ok(IrType::Int),
            TaskConstant::FloatBits(bits) if f64::from_bits(*bits).is_finite() => Ok(IrType::Float),
            TaskConstant::Bool(_) => Ok(IrType::Bool),
            TaskConstant::Null => Ok(IrType::Null),
            TaskConstant::Str(_) => Ok(IrType::Str),
            _ => Err(invalid("constant supports only one Result layer")),
        }
    }
    match value {
        TaskConstant::Ok(inner) => Ok(IrType::Result(Box::new(scalar(inner)?))),
        TaskConstant::Err { result, .. } if result_type(result) => Ok(result.clone()),
        TaskConstant::Err { .. } => Err(invalid("error constant has an unsupported result type")),
        _ => scalar(value),
    }
}

fn preflight(
    program: &TaskProgram,
    limits: TaskLimits,
    layouts: &super::IrLayoutTable,
) -> KuResult<()> {
    let hard = TaskLimits::default();
    if limits.max_functions > hard.max_functions
        || limits.max_states > hard.max_states
        || limits.max_slots > hard.max_slots
        || limits.max_operations > hard.max_operations
        || limits.max_literal_bytes > hard.max_literal_bytes
        || limits.max_analysis_work > hard.max_analysis_work
    {
        return Err(invalid("custom limits may only tighten hard limits"));
    }
    if program.functions.len() > limits.max_functions {
        return Err(invalid("function limit exceeded"));
    }
    let mut state_count = 0;
    let mut slot_count = 0;
    let mut operation_count = 0;
    let mut literal_bytes = 0;
    let state_limit = limits
        .max_functions
        .checked_mul(limits.max_states)
        .ok_or_else(|| invalid("state budget overflow"))?;
    let slot_limit = limits
        .max_functions
        .checked_mul(limits.max_slots)
        .ok_or_else(|| invalid("slot budget overflow"))?;
    for function in &program.functions {
        if function.states.len() > limits.max_states || function.slots.len() > limits.max_slots {
            return Err(invalid("per-function state or slot limit exceeded"));
        }
        if function.parameters.len() > function.slots.len() {
            return Err(invalid("parameter count exceeds slot count"));
        }
        add_bounded(
            &mut state_count,
            function.states.len(),
            state_limit,
            "total state limit exceeded",
        )?;
        add_bounded(
            &mut slot_count,
            function.slots.len(),
            slot_limit,
            "total slot limit exceeded",
        )?;
        add_bounded(
            &mut literal_bytes,
            function.name.len(),
            limits.max_literal_bytes,
            "literal byte limit exceeded",
        )?;
        // Inspect the shape without recursively formatting or cloning raw types.
        if !result_type(&function.result)
            || local_pg_type(&function.result)
            || !verify_record_reference(layouts, &function.result)
        {
            return Err(invalid(
                "function completion must be Result of a supported primitive or flat array",
            ));
        }
        for slot in &function.slots {
            let supported = match &slot.ty {
                TaskSlotType::Value { ty, .. } => {
                    value_type(ty) && verify_record_reference(layouts, ty)
                }
                TaskSlotType::Task { result } => {
                    result_type(result) && verify_record_reference(layouts, result)
                }
                TaskSlotType::Callable { parameters, result } => {
                    parameters.len() <= limits.max_slots
                        && parameters
                            .iter()
                            .all(|ty| verified_parameter_type(layouts, ty))
                        && result_type(result)
                        && verify_record_reference(layouts, result)
                }
            };
            if !supported {
                return Err(invalid("unsupported slot payload type"));
            }
        }
        for state in &function.states {
            add_bounded(
                &mut operation_count,
                state.operations.len(),
                limits.max_operations,
                "operation limit exceeded",
            )?;
            for operation in &state.operations {
                if let TaskOp::JsonEncodeObject { fields, .. } | TaskOp::JsonObject { fields, .. } =
                    operation
                {
                    if fields.len() > limits.max_slots {
                        return Err(invalid("JSON literal field limit exceeded"));
                    }
                    add_bounded(
                        &mut operation_count,
                        fields.len(),
                        limits.max_operations,
                        "operation limit exceeded",
                    )?;
                    for (key, _) in fields {
                        add_bounded(
                            &mut literal_bytes,
                            key.len(),
                            limits.max_literal_bytes,
                            "literal byte limit exceeded",
                        )?;
                    }
                }
                if let TaskOp::ScopeEnter { tasks, .. } = operation {
                    if tasks.len() > limits.max_slots {
                        return Err(invalid("ScopeEnter member limit exceeded"));
                    }
                    add_bounded(
                        &mut operation_count,
                        tasks.len(),
                        limits.max_operations,
                        "operation limit exceeded",
                    )?;
                }
                if let TaskOp::ArrayMake { elements, .. } | TaskOp::RecordMake { elements, .. } =
                    operation
                {
                    if elements.len() > limits.max_slots {
                        return Err(invalid("array element limit exceeded"));
                    }
                    add_bounded(
                        &mut operation_count,
                        elements.len(),
                        limits.max_operations,
                        "operation limit exceeded",
                    )?;
                }
                if let TaskOp::Start { arguments, .. }
                | TaskOp::StartIndirect { arguments, .. }
                | TaskOp::SyncCall { arguments, .. } = operation
                {
                    if arguments.len() > limits.max_slots {
                        return Err(invalid("Start argument limit exceeded"));
                    }
                    add_bounded(
                        &mut operation_count,
                        arguments.len(),
                        limits.max_operations,
                        "operation limit exceeded",
                    )?;
                }
                if let TaskOp::SyncCall {
                    name, parameters, ..
                } = operation
                {
                    add_bounded(
                        &mut literal_bytes,
                        name.len(),
                        limits.max_literal_bytes,
                        "literal byte limit exceeded",
                    )?;
                    add_bounded(
                        &mut operation_count,
                        parameters.len(),
                        limits.max_operations,
                        "operation limit exceeded",
                    )?;
                }
                if let TaskOp::Init { value, .. } = operation {
                    let leaf = match value {
                        TaskConstant::Ok(inner) => inner.as_ref(),
                        other => other,
                    };
                    match leaf {
                        TaskConstant::Str(text) => add_bounded(
                            &mut literal_bytes,
                            text.len(),
                            limits.max_literal_bytes,
                            "literal byte limit exceeded",
                        )?,
                        TaskConstant::Err {
                            result,
                            domain,
                            code,
                            message,
                        } => {
                            if !result_type(result) || matches!(value, TaskConstant::Ok(_)) {
                                return Err(invalid("constant supports only one Result layer"));
                            }
                            for text in [domain, code, message] {
                                add_bounded(
                                    &mut literal_bytes,
                                    text.len(),
                                    limits.max_literal_bytes,
                                    "literal byte limit exceeded",
                                )?;
                            }
                        }
                        TaskConstant::Ok(_) => {
                            return Err(invalid("constant supports only one Result layer"))
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    Ok(())
}

fn successors(term: &TaskTerminator) -> [Option<StateId>; 2] {
    match term {
        TaskTerminator::Jump { target } => [Some(*target), None],
        TaskTerminator::Branch {
            then_state,
            else_state,
            ..
        } => [Some(*then_state), Some(*else_state)],
        TaskTerminator::Suspend { resume, cleanup } => [Some(*resume), Some(*cleanup)],
        TaskTerminator::Await { ready, cleanup, .. }
        | TaskTerminator::Timer { ready, cleanup, .. }
        | TaskTerminator::BlockingWrite { ready, cleanup, .. }
        | TaskTerminator::BlockingRead { ready, cleanup, .. }
        | TaskTerminator::BlockingReadDir { ready, cleanup, .. }
        | TaskTerminator::BlockingExists { ready, cleanup, .. }
        | TaskTerminator::BlockingNet { ready, cleanup, .. }
        | TaskTerminator::PgQuery { ready, cleanup, .. }
        | TaskTerminator::ScopeDrain { ready, cleanup, .. } => [Some(*ready), Some(*cleanup)],
        TaskTerminator::TryResult { ok, err, .. } => [Some(*ok), Some(*err)],
        TaskTerminator::Complete { .. }
        | TaskTerminator::Exit { .. }
        | TaskTerminator::Terminate => [None, None],
    }
}

#[derive(Clone, Copy)]
struct SlotMasks {
    parameters: u64,
    owned: u64,
    borrowed: u64,
    tasks: u64,
    callables: u64,
    exit_bridge: bool,
    scope_count: usize,
    scope_exit_count: usize,
    has_scope_exit: bool,
    has_timer: bool,
    has_blocking: bool,
    has_error_projection: bool,
    has_finally: bool,
}

fn callable_matches(slot: &TaskSlot, target: &TaskFunction, budget: &mut Budget) -> KuResult<bool> {
    let TaskSlotType::Callable { parameters, result } = &slot.ty else {
        return Ok(false);
    };
    if result != &target.result || parameters.len() != target.parameters.len() {
        return Ok(false);
    }
    for (expected, parameter) in parameters.iter().zip(&target.parameters) {
        budget.spend()?;
        if !matches!(target.slots.get(parameter.0), Some(TaskSlot {
            ty: TaskSlotType::Value { ty, borrowed: false }
        }) if ty == expected)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn validate_shape(
    function: &TaskFunction,
    program: &TaskProgram,
    functions: &HashMap<TaskFunctionId, usize>,
    budget: &mut Budget,
    layouts: &super::IrLayoutTable,
) -> KuResult<SlotMasks> {
    nullable::validate_views(function, budget)?;
    let get_slot = |id: SlotId| {
        function
            .slots
            .get(id.0)
            .ok_or_else(|| invalid("unknown slot"))
    };
    if function.entry.0 >= function.states.len() {
        return Err(invalid("unknown entry state"));
    }
    let mut parameters = 0;
    let mut owned = 0;
    let mut borrowed = 0;
    let mut tasks = 0;
    let mut callables = 0;
    let mut exit_bridge = false;
    let mut legacy_complete = false;
    let mut scope_count = 0;
    let mut has_scope_drain = false;
    let mut scope_exit_count = 0;
    let mut has_scope_exit = false;
    let mut has_timer = false;
    let mut has_blocking = false;
    let mut has_error_projection = http_type(&function.result) || array_result(&function.result) || string_enum_value(layouts, &function.result) || function
        .slots
        .iter()
        .any(|slot| matches!(&slot.ty, TaskSlotType::Value { ty, .. } if stored_array(ty) || pg_params_array(ty) || array_result(ty) || http_type(ty) || local_json_type(ty) || string_enum_value(layouts, ty)));
    let mut has_finally = false;
    for (index, slot) in function.slots.iter().enumerate() {
        if let TaskSlotType::Callable { parameters, .. } = &slot.ty {
            budget.spend_many(parameters.len())?;
        }
        match &slot.ty {
            TaskSlotType::Value { borrowed: true, .. } => borrowed |= bit(SlotId(index)),
            TaskSlotType::Value { ty, .. } if !copy_type(ty) => owned |= bit(SlotId(index)),
            TaskSlotType::Task { .. } => {
                tasks |= bit(SlotId(index));
                owned |= bit(SlotId(index));
            }
            TaskSlotType::Callable { .. } => {
                owned |= bit(SlotId(index));
                callables |= bit(SlotId(index));
            }
            _ => {}
        }
    }
    for &parameter in &function.parameters {
        match &get_slot(parameter)?.ty {
            TaskSlotType::Value {
                ty,
                borrowed: false,
            } if verified_parameter_type(layouts, ty) => {}
            TaskSlotType::Value {
                borrowed: false, ..
            } => {
                return Err(invalid(
                    "opaque network values cannot enter async parameters",
                ));
            }
            TaskSlotType::Callable { .. } => {}
            TaskSlotType::Value { borrowed: true, .. } => {
                return Err(invalid("borrowed parameter cannot enter a task frame"));
            }
            TaskSlotType::Task { .. } => return Err(invalid("Task parameters are unsupported")),
        }
        if parameters & bit(parameter) != 0 {
            return Err(invalid("duplicate parameter slot"));
        }
        parameters |= bit(parameter);
    }
    for state in &function.states {
        budget.spend()?;
        for (operation_index, operation) in state.operations.iter().enumerate() {
            budget.spend()?;
            match operation {
                TaskOp::Collection {
                    dst,
                    source,
                    other,
                    operation: kind,
                } => {
                    has_error_projection |= requires_string_allocation_host(operation);
                    if (source == &Some(*dst) && *kind != TaskCollectionOperation::NullableViewEnd)
                        || other == &Some(*dst)
                    {
                        return Err(invalid("collection destination aliases input"));
                    }
                    let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                    let source = source.map(|slot| slot_type(get_slot(slot)?)).transpose()?;
                    let other = other.map(|slot| slot_type(get_slot(slot)?)).transpose()?;
                    let valid = match kind {
                        TaskCollectionOperation::MapField => {
                            !destination_borrowed
                                && primitive(destination)
                                && other == Some((&IrType::Str, false))
                                && matches!(source, Some((ty @ IrType::Named(name),_))
                                    if record_type(ty) && layouts.structs.iter().any(|entry|
                                        entry.name==*name && !entry.fields.is_empty() &&
                                        entry.fields.iter().all(|field|&field.ty==destination)))
                        }
                        TaskCollectionOperation::MapBuffer => {
                            !destination_borrowed
                                && stored_array(destination)
                                && other.is_none()
                                && source.is_some_and(|(ty, borrow)| {
                                    if borrow {
                                        frame_array(ty)
                                    } else {
                                        stored_array(ty)
                                    }
                                })
                        }
                        TaskCollectionOperation::Time(method) => {
                            let (count, input, output) = method.signature();
                            destination == &output
                                && !destination_borrowed
                                && source == (count > 0).then_some((&input, false))
                                && other == (count > 1).then_some((&input, false))
                        }
                        TaskCollectionOperation::Math(id) => {
                            let &(name, count) = crate::stdlib::math::OPERATIONS
                                .get(*id as usize)
                                .ok_or_else(|| invalid("unknown math operation"))?;
                            let output = if matches!(name, "is_nan" | "is_finite") {
                                IrType::Bool
                            } else {
                                IrType::Float
                            };
                            destination == &output
                                && !destination_borrowed
                                && source == (count > 0).then_some((&IrType::Float, false))
                                && other == (count > 1).then_some((&IrType::Float, false))
                        }
                        TaskCollectionOperation::Text(method) => {
                            if matches!(method, TaskText::Slice | TaskText::Replace) {
                                return Err(invalid(
                                    "text operation requires two additional operands",
                                ));
                            }
                            let (input, binary, output) = method.signature();
                            source.is_some_and(|(ty, _)| ty == &input)
                                && !destination_borrowed
                                && destination == &output
                                && if binary {
                                    matches!(other, Some((IrType::Str, _)))
                                } else {
                                    other.is_none()
                                }
                        }
                        TaskCollectionOperation::Push => {
                            !destination_borrowed
                                && flat_array(destination)
                                && source == Some((destination, false))
                                && matches!((destination, other), (IrType::Array(element), Some((value, borrowed)))
                                    if element.as_ref() == value && (!borrowed || *value == IrType::Str))
                        }
                        TaskCollectionOperation::Concat => {
                            matches!((source, other), (Some((left,false)), Some((right,false))) if flat_array(left) && left == right && destination == left && !destination_borrowed)
                        }
                        TaskCollectionOperation::First | TaskCollectionOperation::Last => {
                            matches!(source, Some((IrType::Array(inner),false)) if flat_array(&IrType::Array(inner.clone())) && destination == &super::nullable::nullable_type(*inner.clone()) && !destination_borrowed && other.is_none())
                        }
                        TaskCollectionOperation::NullableNull => {
                            (nullable_leaf(destination) || nullable_record(destination))
                                && !destination_borrowed
                                && source.is_none()
                                && other.is_none()
                        }
                        TaskCollectionOperation::NullableSome => {
                            matches!((source,destination), (Some((source,false)),IrType::Nullable(inner)) if source == inner.as_ref() && !destination_borrowed && other.is_none())
                        }
                        TaskCollectionOperation::NullableClone => {
                            matches!(source, Some((source,false)) if nullable_leaf(source) && source == destination && !destination_borrowed && other.is_none())
                        }
                        TaskCollectionOperation::NullableView => {
                            matches!(source, Some((IrType::Nullable(inner),false)) if destination == inner.as_ref() && destination_borrowed == !copy_type(inner) && other.is_none())
                        }
                        TaskCollectionOperation::NullableViewEnd => {
                            matches!(source, Some((ty, true)) if ty == &IrType::Str || frame_array(ty) || record_type(ty))
                                && destination_borrowed
                                && other.is_none()
                                && matches!(operation, TaskOp::Collection {source:Some(source),..} if source==dst)
                        }
                        TaskCollectionOperation::NullableTake => {
                            matches!(source, Some((IrType::Nullable(inner),false)) if destination == inner.as_ref() && !destination_borrowed && other.is_none())
                        }
                        TaskCollectionOperation::NullableIsNull => {
                            matches!(source, Some((source,false)) if (nullable_leaf(source) || nullable_record(source) || json_value_type(source)) && destination == &IrType::Bool && !destination_borrowed && other.is_none())
                        }
                    };
                    if !valid {
                        return Err(invalid(
                            "invalid collection source, destination or ownership",
                        ));
                    }
                }
                TaskOp::FinallyEnter { cleanup } | TaskOp::FinallyLeave { cleanup } => {
                    has_finally = true;
                    if cleanup.0 >= function.states.len() {
                        return Err(invalid(
                            "finally marker references an unknown cleanup state",
                        ));
                    }
                }
                TaskOp::FinallyUnwindBegin | TaskOp::FinallyUnwindEnd => has_finally = true,
                TaskOp::ScopeExitBegin { .. } => {
                    has_scope_exit = true;
                    scope_exit_count += 1; // Preflight bounds all operations.
                }
                TaskOp::ScopeExitEnd { .. } => has_scope_exit = true,
                TaskOp::ScopeEnter { tasks, .. } => {
                    scope_count += 1; // Already bounded by preflight operations.
                    budget.spend_many(tasks.len())?;
                    for &task in tasks {
                        if !matches!(get_slot(task)?.ty, TaskSlotType::Task { .. }) {
                            return Err(invalid("ScopeEnter members must be Task slots"));
                        }
                    }
                }
                TaskOp::Init { dst, value } => {
                    let ty = slot_type(get_slot(*dst)?)?.0;
                    if let TaskConstant::UnitEnum { tag } = value {
                        if !enum_layout(layouts, ty).is_some_and(|layout| {
                            usize::try_from(*tag)
                                .ok()
                                .and_then(|index| layout.variants.get(index))
                                .is_some_and(|variant| variant.fields.is_empty())
                        }) {
                            return Err(invalid(
                                "Task enum initializer requires a declared variant",
                            ));
                        }
                    } else if ty != &constant_type(value)? {
                        return Err(invalid("initializer type does not match slot"));
                    }
                }
                TaskOp::InitCallable {
                    dst,
                    function: callee,
                } => {
                    let Some(&index) = functions.get(callee) else {
                        return Err(invalid("callable references an unknown function"));
                    };
                    if callee.0 > u32::MAX as usize
                        || !callable_matches(get_slot(*dst)?, &program.functions[index], budget)?
                    {
                        return Err(invalid(
                            "callable identity does not match its complete signature",
                        ));
                    }
                }
                TaskOp::CloneCallable { dst, src } => {
                    if dst == src
                        || !matches!(&get_slot(*src)?.ty, TaskSlotType::Callable { .. })
                        || get_slot(*dst)?.ty != get_slot(*src)?.ty
                    {
                        return Err(invalid(
                            "callable clone requires distinct matching callable slots",
                        ));
                    }
                }
                TaskOp::ArrayMake { dst, elements } => {
                    let (destination, borrowed) = slot_type(get_slot(*dst)?)?;
                    let IrType::Array(element) = destination else {
                        return Err(invalid("ArrayMake requires an array destination"));
                    };
                    if borrowed || !(stored_array(destination) || pg_params_array(destination)) {
                        return Err(invalid("ArrayMake requires an owned, supported array"));
                    }
                    budget.spend_many(elements.len())?;
                    let mut consumed = 0;
                    for source in elements {
                        let (ty, borrowed) = slot_type(get_slot(*source)?)?;
                        if source == dst
                            || borrowed
                            || if pg_params_array(destination) {
                                !primitive(ty)
                            } else {
                                ty != element.as_ref()
                            }
                        {
                            return Err(invalid("ArrayMake element type mismatch"));
                        }
                        if !copy_type(ty) {
                            if consumed & bit(*source) != 0 {
                                return Err(invalid("ArrayMake consumes an Owned element twice"));
                            }
                            consumed |= bit(*source);
                        }
                    }
                }
                TaskOp::ArrayClone { dst, src } | TaskOp::ArrayLen { dst, src } => {
                    let (source, borrowed) = slot_type(get_slot(*src)?)?;
                    let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                    if dst == src
                        || (borrowed && !matches!(operation, TaskOp::ArrayLen { .. }))
                        || destination_borrowed
                        || !stored_array(source)
                        || (matches!(operation, TaskOp::ArrayClone { .. })
                            && (destination != source || local_map_array(source)))
                        || (matches!(operation, TaskOp::ArrayLen { .. })
                            && destination != &IrType::Int)
                    {
                        return Err(invalid("array operation has invalid source or destination"));
                    }
                }
                TaskOp::Bytes {
                    operation,
                    dst,
                    src,
                    index,
                } => {
                    has_error_projection = true;
                    let (source, borrowed) = slot_type(get_slot(*src)?)?;
                    let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                    let bytes = IrType::Named("__ku_bytes".into());
                    let (expected_source, expected_destination) = match operation {
                        TaskBytesOperation::FromStr => {
                            (IrType::Str, IrType::Result(Box::new(bytes)))
                        }
                        TaskBytesOperation::FromArray => (
                            IrType::Array(Box::new(IrType::Int)),
                            IrType::Result(Box::new(bytes)),
                        ),
                        TaskBytesOperation::Clone => (bytes.clone(), bytes),
                        TaskBytesOperation::Len => (bytes, IrType::Int),
                        TaskBytesOperation::Get => (bytes, IrType::Result(Box::new(IrType::Int))),
                        TaskBytesOperation::ToStr => (bytes, IrType::Result(Box::new(IrType::Str))),
                    };
                    if dst == src
                        || borrowed
                        || destination_borrowed
                        || source != &expected_source
                        || destination != &expected_destination
                        || (matches!(operation, TaskBytesOperation::Get) != index.is_some())
                    {
                        return Err(invalid(
                            "Bytes operation has invalid local source or destination",
                        ));
                    }
                    if let Some(index) = index {
                        let (ty, borrowed) = slot_type(get_slot(*index)?)?;
                        if index == dst || borrowed || ty != &IrType::Int {
                            return Err(invalid("Bytes.get requires a distinct int index"));
                        }
                    }
                }
                TaskOp::PrimitiveString { dst, src } => {
                    has_error_projection |= requires_string_allocation_host(operation);
                    let (source, _source_borrowed) = slot_type(get_slot(*src)?)?;
                    let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                    if dst == src
                        || destination_borrowed
                        || !primitive(source)
                        || destination != &IrType::Str
                    {
                        return Err(invalid("PrimitiveString requires a primitive source and distinct owned str destination"));
                    }
                }
                TaskOp::StringLen { dst, src, .. } | TaskOp::StringClone { dst, src } => {
                    has_error_projection |= requires_string_allocation_host(operation);
                    let (source, _source_borrowed) = slot_type(get_slot(*src)?)?;
                    let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                    let expected = if matches!(operation, TaskOp::StringLen { .. }) {
                        &IrType::Int
                    } else {
                        &IrType::Str
                    };
                    if dst == src
                        || destination_borrowed
                        || source != &IrType::Str
                        || destination != expected
                    {
                        return Err(invalid(
                            "string operation has invalid source or destination",
                        ));
                    }
                }
                TaskOp::TextSpan {
                    dst,
                    source,
                    left,
                    right,
                    kind,
                } => {
                    budget.spend_many(3)?;
                    has_error_projection |= requires_string_allocation_host(operation);
                    let (src, borrowed) = slot_type(get_slot(*source)?)?;
                    let (a, ab) = slot_type(get_slot(*left)?)?;
                    let (b, bb) = slot_type(get_slot(*right)?)?;
                    let (out, ob) = slot_type(get_slot(*dst)?)?;
                    let indices = a == &IrType::Int && b == &IrType::Int && !ab && !bb;
                    let valid = match kind {
                        TaskSpan::TrimStep => {
                            indices && !borrowed && left != right && out == &IrType::Bool
                        }
                        TaskSpan::TrimCopy => indices && !borrowed && out == &IrType::Str,
                        TaskSpan::Slice => {
                            indices && matches!(out,IrType::Result(t) if **t==IrType::Str)
                        }
                        TaskSpan::Replace => {
                            a == &IrType::Str && b == &IrType::Str && out == &IrType::Str
                        }
                    };
                    if !valid || src != &IrType::Str || ob || [source, left, right].contains(&dst) {
                        return Err(invalid("invalid string span input, alias or destination"));
                    }
                }
                TaskOp::StringContainsStep {
                    dst,
                    haystack,
                    needle,
                    offset,
                    matched,
                } => {
                    budget.spend_many(4)?;
                    for slot in [haystack, needle] {
                        if slot_type(get_slot(*slot)?)? != (&IrType::Str, false) {
                            return Err(invalid("StringContainsStep requires owned string inputs"));
                        }
                    }
                    for slot in [dst, offset, matched] {
                        if slot_type(get_slot(*slot)?)? != (&IrType::Int, false) {
                            return Err(invalid(
                                "StringContainsStep requires int status and cursors",
                            ));
                        }
                    }
                    if dst == offset || dst == matched || offset == matched {
                        return Err(invalid(
                            "StringContainsStep requires distinct status and cursors",
                        ));
                    }
                }
                TaskOp::StringConcat { dst, left, right } => {
                    has_error_projection |= requires_string_allocation_host(operation);
                    budget.spend_many(2)?;
                    for source in [left, right] {
                        let (ty, _borrowed) = slot_type(get_slot(*source)?)?;
                        if source == dst || ty != &IrType::Str {
                            return Err(invalid("StringConcat requires distinct owned str destination and str inputs"));
                        }
                    }
                    let (ty, borrowed) = slot_type(get_slot(*dst)?)?;
                    if borrowed || ty != &IrType::Str {
                        return Err(invalid("StringConcat requires an owned str destination"));
                    }
                }
                TaskOp::ArrayTryGet { dst, array, index } => {
                    has_error_projection |= requires_string_allocation_host(operation);
                    budget.spend_many(2)?;
                    let (source, source_borrowed) = slot_type(get_slot(*array)?)?;
                    let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                    let (index_type, index_borrowed) = slot_type(get_slot(*index)?)?;
                    if dst == array
                        || dst == index
                        || source_borrowed
                        || destination_borrowed
                        || index_borrowed
                        || !flat_array(source)
                        || index_type != &IrType::Int
                        || !matches!((source,destination), (IrType::Array(element),IrType::Result(inner)) if element==inner)
                    {
                        return Err(invalid("ArrayTryGet requires a flat owned array, int index and matching Result destination"));
                    }
                }
                TaskOp::ArrayStore {
                    array,
                    index,
                    value,
                } => {
                    budget.spend_many(3)?;
                    let (ty, borrowed) = slot_type(get_slot(*value)?)?;
                    if borrowed
                        || !stored_array(slot_type(get_slot(*array)?)?.0)
                        || slot_type(get_slot(*index)?)? != (&IrType::Int, false)
                        || slot_type(get_slot(*array)?)?
                            != (&IrType::Array(Box::new(ty.clone())), false)
                    {
                        return Err(invalid(
                            "array store requires an owned array, int index and matching element",
                        ));
                    }
                }
                TaskOp::ArrayRead { dst, array, index }
                | TaskOp::ArrayTake { dst, array, index } => {
                    if matches!(operation, TaskOp::ArrayRead { .. }) {
                        has_error_projection = true;
                        if slot_type(get_slot(*index)?)?.1 {
                            return Err(invalid("array read requires a scalar index"));
                        }
                    }
                    let (source, borrowed) = slot_type(get_slot(*array)?)?;
                    let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                    if dst == array
                        || dst == index
                        // Reprojecting a row reads the owner's header only.
                        // validate_views enforces the full chain's lifetime.
                        || (borrowed && !(matches!(operation, TaskOp::ArrayRead { .. })
                            && frame_array(source)))
                        || (destination_borrowed
                            && !(matches!(operation, TaskOp::ArrayRead { .. })
                                && (frame_array(destination)
                                    || record_type(destination)
                                    || *destination == IrType::Str)))
                        || (!destination_borrowed
                            && matches!(operation, TaskOp::ArrayRead { .. })
                            && (frame_array(destination)
                                || record_type(destination)))
                        || !stored_array(source)
                        || !matches!(source,IrType::Array(element) if element.as_ref()==destination)
                        || slot_type(get_slot(*index)?)?.0 != &IrType::Int
                    {
                        return Err(invalid("ArrayTake requires an owned flat array or typed rows, int index and matching element destination"));
                    }
                }
                TaskOp::Copy { dst, src } | TaskOp::Move { dst, src } => {
                    let destination_slot = get_slot(*dst)?;
                    let source_slot = get_slot(*src)?;
                    if matches!(&destination_slot.ty, TaskSlotType::Callable { .. })
                        || matches!(&source_slot.ty, TaskSlotType::Callable { .. })
                    {
                        if dst == src
                            || destination_slot.ty != source_slot.ty
                            || !matches!(operation, TaskOp::Move { .. })
                        {
                            return Err(invalid(
                                "callable move requires distinct matching owned slots",
                            ));
                        }
                        continue;
                    }
                    if let (
                        TaskSlotType::Task {
                            result: destination,
                        },
                        TaskSlotType::Task { result: source },
                    ) = (&destination_slot.ty, &source_slot.ty)
                    {
                        if dst == src
                            || destination != source
                            || !matches!(operation, TaskOp::Move { .. })
                        {
                            return Err(invalid(
                                "Task move requires distinct matching owned slots",
                            ));
                        }
                        continue;
                    }
                    let (destination, destination_borrowed) = slot_type(destination_slot)?;
                    let (source, source_borrowed) = slot_type(source_slot)?;
                    if pg_capture_type(source) {
                        return Err(invalid("a pinned PostgreSQL capture is read-only and cannot be moved or copied"));
                    }
                    if dst == src || destination != source || destination_borrowed {
                        return Err(invalid("copy or move has invalid source/destination types"));
                    }
                    match operation {
                        TaskOp::Copy { .. } if !copy_type(source) => {
                            return Err(invalid("owned payload cannot be implicitly copied"))
                        }
                        TaskOp::Move { .. } if source_borrowed || copy_type(source) => {
                            return Err(invalid("move requires an owned source"))
                        }
                        _ => {}
                    }
                    // Replacing a Value can reduce its active capacity without
                    // an allocating projection. The adapter must reconcile that
                    // change, which requires every owned slot to be persistent.
                    // Validate the Move first; the prior-op lookup is O(1) in
                    // this existing budgeted traversal, not another graph scan.
                    if replaces_owned_value(
                        function,
                        operation_index
                            .checked_sub(1)
                            .and_then(|index| state.operations.get(index)),
                        operation,
                    ) {
                        has_error_projection = true;
                    }
                }
                TaskOp::EnumStringMove { dst, src, tag } => {
                    let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                    let (source, source_borrowed) = slot_type(get_slot(*src)?)?;
                    let variant = if source == &IrType::Str {
                        enum_str_layout(layouts, destination)
                    } else if destination == &IrType::Str {
                        enum_str_layout(layouts, source)
                    } else {
                        None
                    };
                    if dst == src
                        || destination_borrowed
                        || source_borrowed
                        || !variant.is_some_and(|variant| usize::try_from(*tag) == Ok(variant.tag))
                    {
                        return Err(invalid("enum string transfer requires its declared tag and distinct owned enum and string slots"));
                    }
                }
                TaskOp::Unary { dst, op, src } => {
                    budget.spend()?;
                    let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                    let (source, source_borrowed) = slot_type(get_slot(*src)?)?;
                    let valid = match op {
                        TaskUnaryOp::Negate => {
                            matches!(source, IrType::Int | IrType::Float) && destination == source
                        }
                        TaskUnaryOp::Not => source == &IrType::Bool && destination == &IrType::Bool,
                        TaskUnaryOp::EnumTag => {
                            enum_layout(layouts, source).is_some() && destination == &IrType::Int
                        }
                        TaskUnaryOp::EnumFromInt { tag } => {
                            source == &IrType::Int
                                && enum_int_layout(layouts, destination)
                                    .is_some_and(|variant| usize::try_from(*tag) == Ok(variant.tag))
                        }
                        TaskUnaryOp::EnumPayloadInt { tag } => {
                            !source_borrowed
                                && destination == &IrType::Int
                                && enum_int_layout(layouts, source)
                                    .is_some_and(|variant| usize::try_from(*tag) == Ok(variant.tag))
                        }
                    };
                    if dst == src || destination_borrowed || !valid {
                        return Err(invalid(
                            "Unary requires distinct slots with matching scalar or enum types and tags",
                        ));
                    }
                }
                TaskOp::Binary {
                    dst,
                    op,
                    left,
                    right,
                } => {
                    budget.spend_many(2)?;
                    let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                    let (left_type, _) = slot_type(get_slot(*left)?)?;
                    let (right_type, _) = slot_type(get_slot(*right)?)?;
                    let floating = matches!(left_type, IrType::Int | IrType::Float)
                        && matches!(right_type, IrType::Int | IrType::Float)
                        && (left_type == &IrType::Float || right_type == &IrType::Float);
                    let valid_types = match op {
                        TaskBinaryOp::Add
                        | TaskBinaryOp::Subtract
                        | TaskBinaryOp::Multiply
                        | TaskBinaryOp::Divide
                            if floating =>
                        {
                            destination == &IrType::Float
                        }
                        TaskBinaryOp::Less
                        | TaskBinaryOp::LessEqual
                        | TaskBinaryOp::Greater
                        | TaskBinaryOp::GreaterEqual
                            if floating =>
                        {
                            destination == &IrType::Bool
                        }
                        TaskBinaryOp::Equal | TaskBinaryOp::NotEqual if floating => {
                            left_type == right_type && destination == &IrType::Bool
                        }
                        TaskBinaryOp::Add
                        | TaskBinaryOp::Subtract
                        | TaskBinaryOp::Multiply
                        | TaskBinaryOp::Divide
                        | TaskBinaryOp::Remainder => {
                            left_type == &IrType::Int
                                && right_type == &IrType::Int
                                && destination == &IrType::Int
                        }
                        TaskBinaryOp::Equal | TaskBinaryOp::NotEqual => {
                            let left_payload = match left_type {
                                IrType::Nullable(inner) => inner.as_ref(),
                                ty => ty,
                            };
                            let right_payload = match right_type {
                                IrType::Nullable(inner) => inner.as_ref(),
                                ty => ty,
                            };
                            matches!(left_payload, IrType::Int | IrType::Bool | IrType::Str)
                                && left_payload == right_payload
                                && destination == &IrType::Bool
                        }
                        TaskBinaryOp::Less
                        | TaskBinaryOp::LessEqual
                        | TaskBinaryOp::Greater
                        | TaskBinaryOp::GreaterEqual => {
                            left_type == &IrType::Int
                                && right_type == &IrType::Int
                                && destination == &IrType::Bool
                        }
                    };
                    if dst == left || dst == right || destination_borrowed || !valid_types {
                        return Err(invalid(
                            "Binary requires distinct destination and matching int, bool or str Value types",
                        ));
                    }
                }
                TaskOp::Read { slot } => {
                    get_slot(*slot)?;
                }
                TaskOp::CheckForLimit { slot } => {
                    if slot_type(get_slot(*slot)?)?.0 != &IrType::Int {
                        return Err(invalid("CheckForLimit requires an int Value slot"));
                    }
                }
                TaskOp::WrapOk { dst, src } => {
                    let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                    let (source, source_borrowed) = slot_type(get_slot(*src)?)?;
                    if dst == src
                        || destination_borrowed
                        || !(source == &IrType::Float
                            || primitive(source)
                            || nullable_leaf(source)
                            || frame_array(source)
                            || http_response_type(source)
                            || record_type(source)
                            || enum_name(source).is_some())
                        || !matches!(destination, IrType::Result(inner) if inner.as_ref() == source)
                        || (source_borrowed && !copy_type(source))
                    {
                        return Err(invalid(
                            "ok requires a matching supported payload without an owned borrow",
                        ));
                    }
                }
                TaskOp::MakeError { dst, message } => {
                    let (destination, borrowed) = slot_type(get_slot(*dst)?)?;
                    let (source, source_borrowed) = slot_type(get_slot(*message)?)?;
                    if dst == message
                        || borrowed
                        || source_borrowed
                        || !error_type(destination)
                        || source != &IrType::Str
                    {
                        return Err(invalid(
                            "MakeError requires distinct owned Error and str slots",
                        ));
                    }
                }
                TaskOp::WrapError { dst, src } => {
                    let (destination, borrowed) = slot_type(get_slot(*dst)?)?;
                    let (source, source_borrowed) = slot_type(get_slot(*src)?)?;
                    if dst == src
                        || borrowed
                        || source_borrowed
                        || !(result_type(destination)
                            || matches!(destination, IrType::Result(inner) if json_value_type(inner)))
                        || !error_type(source)
                    {
                        return Err(invalid(
                            "WrapError requires distinct owned Result and Error slots",
                        ));
                    }
                }
                TaskOp::RecordMake { dst, elements } => {
                    budget.spend_many(elements.len())?;
                    let (ty, borrowed) = slot_type(get_slot(*dst)?)?;
                    let layout = match ty {
                        _ if error_type(ty) => None,
                        IrType::Named(name) if record_type(ty) => Some(
                            layouts
                                .structs
                                .iter()
                                .find(|layout| layout.name == *name)
                                .ok_or_else(|| {
                                    invalid("RecordMake requires a checked named layout")
                                })?,
                        ),
                        _ => return Err(invalid("RecordMake requires a checked named layout")),
                    };
                    let len =
                        layout.map_or(super::ERROR_FIELDS.len(), |layout| layout.fields.len());
                    if borrowed || elements.len() != len {
                        return Err(invalid("RecordMake layout mismatch"));
                    }
                    let mut moved = 0;
                    for (index, source) in elements.iter().enumerate() {
                        let expected =
                            layout.map_or(&IrType::Str, |layout| &layout.fields[index].ty);
                        if source == dst
                            || slot_type(get_slot(*source)?)? != (expected, false)
                            || (!copy_type(expected) && moved & bit(*source) != 0)
                        {
                            return Err(invalid("RecordMake field type or ownership mismatch"));
                        }
                        if !copy_type(expected) {
                            moved |= bit(*source);
                        }
                    }
                }
                TaskOp::RecordField {
                    dst,
                    src,
                    path,
                    take,
                } => {
                    if src == dst || path.is_empty() || path.len() > 8 {
                        return Err(invalid("invalid Task record field path"));
                    }
                    budget.spend_many(path.len())?;
                    let (mut ty, borrowed) = slot_type(get_slot(*src)?)?;
                    if borrowed && *take {
                        return Err(invalid("moving a field requires an owned base"));
                    }
                    let mut guarded = false;
                    for (field, optional) in path {
                        if let IrType::Nullable(inner) = ty {
                            if !optional || *take {
                                return Err(invalid(
                                    "nullable Task record field requires optional projection",
                                ));
                            }
                            guarded = true;
                            ty = inner;
                        }
                        let IrType::Named(name) = ty else {
                            return Err(invalid("record path crosses a non-record type"));
                        };
                        if !record_type(ty) {
                            return Err(invalid("record field requires a checked record layout"));
                        }
                        ty = layouts
                            .structs
                            .iter()
                            .find(|layout| layout.name == *name)
                            .and_then(|layout| {
                                layout
                                    .fields
                                    .iter()
                                    .find(|candidate| candidate.name == *field)
                            })
                            .map(|field| &field.ty)
                            .ok_or_else(|| invalid("unknown Task record field"))?;
                    }
                    let output = if guarded {
                        super::nullable::nullable_type(ty.clone())
                    } else {
                        ty.clone()
                    };
                    if slot_type(get_slot(*dst)?)? != (&output, false)
                        || (!take
                            && !copy_type(ty)
                            && ty != &IrType::Str
                            && !matches!(ty, IrType::Nullable(inner) if inner.as_ref() == &IrType::Str)
                            && !record_type(ty)
                            && !nullable_record(ty)
                            && unit_enum_layout(layouts, ty).is_none())
                    {
                        return Err(invalid("unsupported Task record projection ownership"));
                    }
                    has_error_projection |= !take;
                }
                TaskOp::ErrorField { dst, src, field } => {
                    has_error_projection = true;
                    let (destination, borrowed) = slot_type(get_slot(*dst)?)?;
                    let (source, _) = slot_type(get_slot(*src)?)?;
                    if dst == src
                        || borrowed
                        || destination
                            != &(if http_response_type(source) && field == "status" {
                                IrType::Int
                            } else {
                                IrType::Str
                            })
                        || !(error_type(source)
                            && matches!(field.as_str(), "domain" | "code" | "message")
                            || http_request_type(source)
                                && matches!(field.as_str(), "method" | "path" | "body")
                            || http_response_type(source)
                                && matches!(field.as_str(), "status" | "body"))
                    {
                        return Err(invalid(
                            "ErrorField requires an Error, owned str destination and known field",
                        ));
                    }
                }
                TaskOp::HttpHeaderSet {
                    response,
                    key,
                    value,
                } => {
                    let (ty, borrowed) = slot_type(get_slot(*response)?)?;
                    if borrowed
                        || !http_response_type(ty)
                        || response == key
                        || response == value
                        || slot_type(get_slot(*key)?)?.0 != &IrType::Str
                        || slot_type(get_slot(*value)?)?.0 != &IrType::Str
                    {
                        return Err(invalid(
                            "HttpHeaderSet requires an owned response and string operands",
                        ));
                    }
                }
                TaskOp::HttpResponse {
                    dst,
                    body,
                    status,
                    kind,
                } => {
                    let (destination, borrowed) = slot_type(get_slot(*dst)?)?;
                    if borrowed
                        || !http_response_type(destination)
                        || *kind > 3u32
                        || (*kind == 2 && body.is_some())
                        || (*kind != 2 && body.is_none())
                        || body == &Some(*dst)
                        || status == &Some(*dst)
                    {
                        return Err(invalid("HttpResponse requires an owned response and valid constructor operands"));
                    }
                    if let Some(body) = body {
                        let (ty, borrowed) = slot_type(get_slot(*body)?)?;
                        if borrowed || ty != &IrType::Str {
                            return Err(invalid("HttpResponse body must be an owned str"));
                        }
                    }
                    if let Some(status) = status {
                        if slot_type(get_slot(*status)?)?.0 != &IrType::Int {
                            return Err(invalid("HttpResponse status must be int"));
                        }
                    }
                }
                TaskOp::HttpMapGet {
                    dst,
                    request,
                    key,
                    map,
                } => {
                    has_error_projection = true;
                    if dst == request
                        || dst == key
                        || slot_type(get_slot(*dst)?)?.1
                        || slot_type(get_slot(*dst)?)?.0 != &IrType::Str
                        || !(http_request_type(slot_type(get_slot(*request)?)?.0)
                            || http_response_type(slot_type(get_slot(*request)?)?.0)
                                && map == "headers")
                        || slot_type(get_slot(*key)?)?.0 != &IrType::Str
                        || !matches!(map.as_str(), "params" | "query" | "headers")
                    {
                        return Err(invalid("HttpMapGet requires an owned str destination, request, string key and known map"));
                    }
                }
                TaskOp::PgResult {
                    dst,
                    source,
                    row,
                    col,
                    operation,
                } => {
                    let (source_type, source_borrowed) = slot_type(get_slot(*source)?)?;
                    let (destination, borrowed) = slot_type(get_slot(*dst)?)?;
                    let indexed = !matches!(
                        operation,
                        TaskPgResultOperation::Rows | TaskPgResultOperation::Cols
                    );
                    let expected = match operation {
                        TaskPgResultOperation::Rows | TaskPgResultOperation::Cols => IrType::Int,
                        TaskPgResultOperation::Value => IrType::Result(Box::new(IrType::Str)),
                        TaskPgResultOperation::ValueInt => IrType::Result(Box::new(IrType::Int)),
                        TaskPgResultOperation::ValueBool | TaskPgResultOperation::IsNull => {
                            IrType::Result(Box::new(IrType::Bool))
                        }
                    };
                    if source == dst
                        || source_borrowed
                        || borrowed
                        || destination != &expected
                        || !matches!(source_type, IrType::Named(name) if name == "__ku_pg_result")
                        || indexed != row.is_some()
                        || indexed != col.is_some()
                    {
                        return Err(invalid(
                            "PgResult requires its owned result and matching typed operands",
                        ));
                    }
                    for input in [row, col].into_iter().flatten() {
                        if input == dst || slot_type(get_slot(*input)?)? != (&IrType::Int, false) {
                            return Err(invalid("PgResult indexes must be Copy integers"));
                        }
                    }
                }
                TaskOp::SyncCall {
                    dst,
                    name,
                    parameters,
                    result,
                    arguments,
                    string_views,
                    ..
                } => {
                    has_error_projection = true;
                    if name.is_empty()
                        || name.len() > 4096
                        || arguments.len() > 64
                        || (arguments.len() < 64 && string_views >> arguments.len() != 0)
                        || parameters.len() != arguments.len()
                        || !parameters.iter().all(sync_call_value_type)
                        || !sync_call_result_type(result)
                        || slot_type(get_slot(*dst)?)?
                            != (
                                if *result == IrType::Void {
                                    &IrType::Null
                                } else {
                                    result
                                },
                                false,
                            )
                    {
                        return Err(invalid("SyncCall requires a bounded scalar signature"));
                    }
                    let mut owners = 0u64;
                    let mut loans = 0u64;
                    for (i, (argument, expected)) in arguments.iter().zip(parameters).enumerate() {
                        let by_ref = string_views & (1u64 << i) != 0;
                        let (actual, view) = slot_type(get_slot(*argument)?)?;
                        if argument == dst
                            || actual != expected
                            || (view && !by_ref)
                            || (by_ref && *expected != IrType::Str)
                        {
                            return Err(invalid(
                                "SyncCall argument type does not match its signature",
                            ));
                        }
                        if by_ref {
                            if owners & bit(*argument) != 0 {
                                return Err(invalid("SyncCall borrows a consumed argument"));
                            }
                            loans |= bit(*argument);
                        } else if !copy_type(expected) {
                            if (owners | loans) & bit(*argument) != 0 {
                                return Err(invalid("SyncCall repeats an owned argument"));
                            }
                            owners |= bit(*argument);
                        }
                    }
                }
                TaskOp::JsonDecode { dst, text } => {
                    has_error_projection = true;
                    if dst == text
                        || slot_type(get_slot(*text)?)?.0 != &IrType::Str
                        || slot_type(get_slot(*dst)?)?
                            != (
                                &IrType::Result(Box::new(IrType::Named("__ku_value".into()))),
                                false,
                            )
                    {
                        return Err(invalid(
                            "JsonDecode requires text and an owned JSON Result destination",
                        ));
                    }
                }
                TaskOp::JsonValue {
                    dst,
                    source,
                    key,
                    operation,
                } => {
                    has_error_projection = true;
                    let (source_type, borrowed) = slot_type(get_slot(*source)?)?;
                    let (result, result_borrowed) = slot_type(get_slot(*dst)?)?;
                    let valid_result = match operation {
                        TaskJsonOperation::RequiredGet => {
                            use super::task_lower::sums;
                            primitive(result)
                                || (sums::valid_layout(result, layouts)
                                    && sums::mask(result)
                                        == Some(sums::INT | sums::BOOL | sums::STR | sums::NIL))
                        }
                        TaskJsonOperation::GetOr(fallback) => {
                            let (ty, view) = slot_type(get_slot(*fallback)?)?;
                            !view
                                && json_scalar(ty)
                                && fallback != dst
                                && fallback != source
                                && Some(*fallback) != *key
                                && json_value_type(result)
                        }
                        TaskJsonOperation::Encode | TaskJsonOperation::AsStr => {
                            matches!(result, IrType::Result(t) if **t == IrType::Str)
                        }
                        TaskJsonOperation::AsInt => {
                            matches!(result, IrType::Result(t) if **t == IrType::Int)
                        }
                        TaskJsonOperation::Get | TaskJsonOperation::Take => {
                            matches!(result, IrType::Result(t) if json_value_type(t))
                        }
                    };
                    if dst == source
                        || borrowed
                        || !(json_value_type(source_type)
                            || (matches!(operation, TaskJsonOperation::Encode)
                                && json_scalar(source_type)))
                        || result_borrowed
                        || !valid_result
                        || key.is_some()
                            != matches!(
                                operation,
                                TaskJsonOperation::Get
                                    | TaskJsonOperation::GetOr(_)
                                    | TaskJsonOperation::RequiredGet
                                    | TaskJsonOperation::Take
                            )
                    {
                        return Err(invalid(
                            "JsonValue requires a JSON owner and matching Result/key operands",
                        ));
                    }
                    if let Some(key) = key {
                        if key == dst
                            || key == source
                            || slot_type(get_slot(*key)?)?.0 != &IrType::Str
                        {
                            return Err(invalid("JsonValue requires a separate string key"));
                        }
                    }
                }
                TaskOp::JsonObject { dst, fields } => {
                    has_error_projection = true;
                    if slot_type(get_slot(*dst)?)? != (&IrType::Named("__ku_value".into()), false) {
                        return Err(invalid("JsonObject requires an owned JSON destination"));
                    }
                    let mut owners = 0u64;
                    for (_, source) in fields {
                        let (ty, borrowed) = slot_type(get_slot(*source)?)?;
                        if source == dst
                            || borrowed
                            || !(primitive(ty) || nullable_leaf(ty) || json_value_type(ty))
                            || (!copy_type(ty) && owners & bit(*source) != 0)
                        {
                            return Err(invalid(
                                "JsonObject requires distinct materialized scalar/JSON owners",
                            ));
                        }
                        if !copy_type(ty) {
                            owners |= bit(*source);
                        }
                    }
                }
                TaskOp::JsonEncodeObject { dst, fields } => {
                    has_error_projection = true;
                    if slot_type(get_slot(*dst)?)?
                        != (&IrType::Result(Box::new(IrType::Str)), false)
                    {
                        return Err(invalid("JSON literal requires an owned string Result"));
                    }
                    let mut previous: Option<&str> = None;
                    for (key, input) in fields {
                        let (ty, borrowed) = slot_type(get_slot(*input)?)?;
                        if input == dst
                            || borrowed
                            || !primitive(ty)
                            || previous.is_some_and(|previous| previous >= key.as_str())
                        {
                            return Err(invalid("JSON literal requires distinct sorted keys and materialized scalar values"));
                        }
                        previous = Some(key);
                    }
                }
                TaskOp::Drop { slot } | TaskOp::DropIfInit { slot } => {
                    if matches!(&get_slot(*slot)?.ty, TaskSlotType::Callable { .. }) {
                        continue;
                    }
                    if slot_type(get_slot(*slot)?)?.1 {
                        return Err(invalid("cannot drop a borrowed slot"));
                    }
                }
                TaskOp::Print { value, .. } => {
                    if slot_type(get_slot(*value)?)?.0 != &IrType::Float
                        && !primitive(slot_type(get_slot(*value)?)?.0)
                        && !frame_array(slot_type(get_slot(*value)?)?.0)
                        && !json_value_type(slot_type(get_slot(*value)?)?.0)
                        && !nullable_leaf(slot_type(get_slot(*value)?)?.0)
                        && !super::task_lower::sums::valid_layout(
                            slot_type(get_slot(*value)?)?.0,
                            layouts,
                        )
                    {
                        return Err(invalid(
                            "Print requires a scalar, typed array or tagged primitive Value",
                        ));
                    }
                }
                TaskOp::Start {
                    dst,
                    function: callee,
                    arguments,
                } => {
                    let Some(&callee_index) = functions.get(callee) else {
                        return Err(invalid("Start references an unknown function"));
                    };
                    let callee = &program.functions[callee_index];
                    if !matches!(&get_slot(*dst)?.ty, TaskSlotType::Task { result } if result == &callee.result)
                    {
                        return Err(invalid(
                            "Start destination must be a Task of the callee Result",
                        ));
                    }
                    if arguments.len() != callee.parameters.len() {
                        return Err(invalid("Start argument count does not match parameters"));
                    }
                    let mut moved = 0u64;
                    for (&argument, &parameter) in arguments.iter().zip(&callee.parameters) {
                        budget.spend()?;
                        let parameter = callee
                            .slots
                            .get(parameter.0)
                            .ok_or_else(|| invalid("unknown callee parameter slot"))?;
                        let argument_slot = get_slot(argument)?;
                        let consumed = match (&parameter.ty, &argument_slot.ty) {
                            (TaskSlotType::Callable { .. }, TaskSlotType::Callable { .. })
                                if parameter.ty == argument_slot.ty =>
                            {
                                true
                            }
                            (
                                TaskSlotType::Value {
                                    ty: expected,
                                    borrowed: false,
                                },
                                TaskSlotType::Value {
                                    ty: actual,
                                    borrowed,
                                },
                            ) if actual == expected && (!*borrowed || copy_type(actual)) => {
                                !copy_type(actual)
                            }
                            _ => {
                                return Err(invalid(
                                    "Start argument type or ownership does not match parameter",
                                ))
                            }
                        };
                        if argument == *dst {
                            return Err(invalid("Start argument aliases its destination"));
                        }
                        if consumed {
                            if moved & bit(argument) != 0 {
                                return Err(invalid(
                                    "Start cannot consume an owned argument twice",
                                ));
                            }
                            moved |= bit(argument);
                        }
                    }
                }
                TaskOp::StartIndirect {
                    dst,
                    callee,
                    arguments,
                } => {
                    let TaskSlotType::Callable { parameters, result } = &get_slot(*callee)?.ty
                    else {
                        return Err(invalid("indirect Start requires a callable identity"));
                    };
                    if !matches!(&get_slot(*dst)?.ty, TaskSlotType::Task { result: actual } if actual == result)
                        || arguments.len() != parameters.len()
                    {
                        return Err(invalid(
                            "indirect Start destination or argument count does not match callable",
                        ));
                    }
                    let mut moved = 0u64;
                    for (&argument, expected) in arguments.iter().zip(parameters) {
                        budget.spend()?;
                        let (actual, borrowed) = slot_type(get_slot(argument)?)?;
                        if actual != expected
                            || argument == *dst
                            || (borrowed && !copy_type(actual))
                        {
                            return Err(invalid(
                                "indirect Start argument type or ownership does not match callable",
                            ));
                        }
                        if !copy_type(actual) {
                            if moved & bit(argument) != 0 {
                                return Err(invalid(
                                    "indirect Start cannot consume an owned argument twice",
                                ));
                            }
                            moved |= bit(argument);
                        }
                    }
                }
            }
        }
        for target in successors(&state.terminator).into_iter().flatten() {
            if target.0 >= function.states.len() {
                return Err(invalid("unknown successor state"));
            }
        }
        match &state.terminator {
            TaskTerminator::ScopeDrain { .. } => has_scope_drain = true,
            TaskTerminator::Branch { condition, .. }
                if slot_type(get_slot(*condition)?)?.0 != &IrType::Bool =>
            {
                return Err(invalid("branch condition must be bool"))
            }
            TaskTerminator::Complete { value } => {
                legacy_complete = true;
                let (ty, is_borrowed) = slot_type(get_slot(*value)?)?;
                if ty != &function.result || is_borrowed {
                    return Err(invalid("completion must move the matching owned Result"));
                }
            }
            TaskTerminator::Exit { value } => {
                // This mode derivation is part of the already charged state walk.
                exit_bridge = true;
                let (ty, is_borrowed) = slot_type(get_slot(*value)?)?;
                if ty != &function.result || is_borrowed {
                    return Err(invalid("Exit must move the matching owned Result"));
                }
            }
            TaskTerminator::Timer { millis, dst, .. } => {
                has_timer = true;
                let (argument, argument_borrowed) = slot_type(get_slot(*millis)?)?;
                let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                if argument != &IrType::Int
                    || argument_borrowed
                    || destination_borrowed
                    || destination != &IrType::Result(Box::new(IrType::Null))
                {
                    return Err(invalid(
                        "Timer requires an owned int and owned null Result destination",
                    ));
                }
            }
            TaskTerminator::BlockingWrite {
                path, content, dst, ..
            } => {
                has_blocking = true;
                let (path_ty, path_borrowed) = slot_type(get_slot(*path)?)?;
                let (content_ty, content_borrowed) = slot_type(get_slot(*content)?)?;
                let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                if path_ty != &IrType::Str
                    || content_ty != &IrType::Str
                    || path_borrowed
                    || content_borrowed
                    || destination_borrowed
                    || destination != &IrType::Result(Box::new(IrType::Null))
                {
                    return Err(invalid(
                        "BlockingWrite requires owned string sources and a null Result destination",
                    ));
                }
            }
            TaskTerminator::BlockingRead { path, dst, .. }
            | TaskTerminator::BlockingReadDir { path, dst, .. } => {
                has_blocking = true;
                let directory = matches!(state.terminator, TaskTerminator::BlockingReadDir { .. });
                let payload = if directory {
                    IrType::Array(Box::new(IrType::Str))
                } else {
                    IrType::Str
                };
                let (path_ty, path_borrowed) = slot_type(get_slot(*path)?)?;
                let refined_string = !directory
                    && matches!(path_ty, IrType::Nullable(inner) if inner.as_ref() == &IrType::Str);
                let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                if (path_ty != &IrType::Str && !refined_string)
                    || path_borrowed
                    || destination_borrowed
                    || destination != &IrType::Result(Box::new(payload))
                {
                    return Err(invalid("BlockingRead/ReadDir requires an owned string source and matching Result destination"));
                }
            }
            TaskTerminator::BlockingExists { path, dst, .. } => {
                has_blocking = true;
                let (path_ty, path_borrowed) = slot_type(get_slot(*path)?)?;
                let (destination, destination_borrowed) = slot_type(get_slot(*dst)?)?;
                if path_ty != &IrType::Str
                    || path_borrowed
                    || destination_borrowed
                    || destination != &IrType::Bool
                {
                    return Err(invalid(
                        "BlockingExists requires an owned string source and bool destination",
                    ));
                }
            }
            TaskTerminator::BlockingNet {
                operation,
                inputs,
                dst,
                ..
            } => {
                has_blocking = true;
                budget.spend_many(inputs.len())?;
                let net = IrType::Named("__ku_net_client".into());
                let bytes = IrType::Named("__ku_bytes".into());
                let destination_type = match operation {
                    TaskNetOperation::Connect => IrType::Result(Box::new(net.clone())),
                    TaskNetOperation::Read => IrType::Result(Box::new(bytes.clone())),
                    TaskNetOperation::Write => IrType::Result(Box::new(IrType::Null)),
                    TaskNetOperation::Close => IrType::Null,
                    TaskNetOperation::HttpGet
                    | TaskNetOperation::HttpPost
                    | TaskNetOperation::HttpRequest
                    | TaskNetOperation::HttpRequestObject => {
                        IrType::Result(Box::new(IrType::Named("__ku_http_response".into())))
                    }
                };
                if matches!(operation, TaskNetOperation::HttpRequest)
                    && inputs[5].is_some() != inputs[6].is_some()
                {
                    return Err(invalid("HTTP header name/value arrays must be paired"));
                }
                let (destination, borrowed) = slot_type(get_slot(*dst)?)?;
                if borrowed || destination != &destination_type {
                    return Err(invalid("BlockingNet result type mismatch"));
                }
                for (index, input) in inputs.iter().enumerate() {
                    let expected = match operation {
                        TaskNetOperation::Connect => Some(match index {
                            0 | 7 | 8 => IrType::Str,
                            6 => IrType::Bool,
                            _ => IrType::Int,
                        }),
                        TaskNetOperation::HttpGet => {
                            if index == 0 {
                                Some(IrType::Str)
                            } else {
                                None
                            }
                        }
                        TaskNetOperation::HttpPost => {
                            if index < 2 {
                                Some(IrType::Str)
                            } else {
                                None
                            }
                        }
                        TaskNetOperation::HttpRequestObject => {
                            (index == 0).then(|| IrType::Named("__ku_value".into()))
                        }
                        TaskNetOperation::HttpRequest => match index {
                            0..=2 => Some(IrType::Str),
                            3 | 4 | 8 => Some(IrType::Int),
                            5 | 6 => Some(IrType::Array(Box::new(IrType::Str))),
                            _ => None,
                        },
                        _ if index == 0 => Some(net.clone()),
                        TaskNetOperation::Read if index == 1 => Some(IrType::Int),
                        TaskNetOperation::Write if index == 1 => Some(bytes.clone()),
                        _ => None,
                    };
                    if let Some(input) = input {
                        let (ty, borrowed) = slot_type(get_slot(*input)?)?;
                        if *input == *dst || borrowed || expected.as_ref() != Some(ty) {
                            return Err(invalid("BlockingNet has an invalid input slot"));
                        }
                    } else if index == 0
                        || (index == 1
                            && matches!(
                                operation,
                                TaskNetOperation::Connect
                                    | TaskNetOperation::Read
                                    | TaskNetOperation::Write
                                    | TaskNetOperation::HttpPost
                            ))
                    {
                        return Err(invalid("BlockingNet is missing a required input"));
                    }
                }
            }
            TaskTerminator::PgQuery {
                client,
                sql,
                params,
                typed,
                dst,
                ..
            } => {
                has_blocking = true;
                let expected_params = if typed.is_some() {
                    IrType::Array(Box::new(IrType::Named("__ku_value".into())))
                } else {
                    IrType::Array(Box::new(IrType::Str))
                };
                if let Some((param_types, result_types)) = typed {
                    for schema in [param_types, result_types] {
                        if schema == dst
                            || slot_type(get_slot(*schema)?)?
                                != (&IrType::Array(Box::new(IrType::Str)), false)
                        {
                            return Err(invalid(
                                "typed PgQuery requires initialized owned string schema arrays",
                            ));
                        }
                    }
                }
                let (client_type, client_borrowed) = slot_type(get_slot(*client)?)?;
                if client_borrowed
                    || !pg_capture_type(client_type)
                    || slot_type(get_slot(*sql)?)? != (&IrType::Str, false)
                    || slot_type(get_slot(*params)?)? != (&expected_params, false)
                    || slot_type(get_slot(*dst)?)?
                        != (
                            &IrType::Result(Box::new(IrType::Named("__ku_pg_result".into()))),
                            false,
                        )
                    || [client, sql, params].contains(&dst)
                {
                    return Err(invalid("PgQuery requires a pinned captured client, SQL, correctly typed params and owned result"));
                }
            }
            TaskTerminator::Await { task, dst, .. } => {
                let (destination, borrowed) = slot_type(get_slot(*dst)?)?;
                if borrowed
                    || !matches!(&get_slot(*task)?.ty, TaskSlotType::Task { result } if result == destination)
                {
                    return Err(invalid(
                        "Await requires a Task and matching owned Result destination",
                    ));
                }
            }
            TaskTerminator::TryResult {
                src,
                ok_value,
                err_result,
                ..
            } => {
                let (source, source_borrowed) = slot_type(get_slot(*src)?)?;
                let (ok_type, ok_borrowed) = slot_type(get_slot(*ok_value)?)?;
                let (error_type, error_borrowed) = slot_type(get_slot(*err_result)?)?;
                if src == ok_value
                    || src == err_result
                    || ok_value == err_result
                    || source_borrowed
                    || ok_borrowed
                    || error_borrowed
                    || !matches!(source, IrType::Result(inner) if inner.as_ref() == ok_type)
                    || (error_type != &function.result && !self::error_type(error_type))
                {
                    return Err(invalid(
                        "TryResult requires distinct matching owned Result and branch destinations",
                    ));
                }
            }
            _ => {}
        }
    }
    if (exit_bridge || scope_count != 0 || has_scope_drain) && legacy_complete {
        return Err(invalid("Exit bridge cannot contain legacy Complete"));
    }
    if has_scope_drain && scope_count == 0 {
        return Err(invalid("ScopeDrain references an unknown scope"));
    }
    if scope_count != 0 && !exit_bridge {
        return Err(invalid("scope graph requires typed Exit"));
    }
    if has_finally && !exit_bridge {
        return Err(invalid("finally graph requires typed Exit"));
    }
    Ok(SlotMasks {
        parameters,
        owned,
        borrowed,
        tasks,
        callables,
        exit_bridge,
        scope_count,
        scope_exit_count,
        has_scope_exit,
        has_timer,
        has_blocking,
        has_error_projection,
        has_finally,
    })
}

fn validate_regions_and_progress(
    function: &TaskFunction,
    scoped: bool,
    has_finally: bool,
    budget: &mut Budget,
) -> KuResult<Vec<bool>> {
    let count = function.states.len();
    let mut normal = vec![false; count];
    let mut pending = vec![function.entry];
    while let Some(id) = pending.pop() {
        budget.spend()?;
        if normal[id.0] {
            continue;
        }
        normal[id.0] = true;
        match &function.states[id.0].terminator {
            TaskTerminator::Suspend { resume, .. } => pending.push(*resume),
            TaskTerminator::Await { ready, .. }
            | TaskTerminator::Timer { ready, .. }
            | TaskTerminator::BlockingWrite { ready, .. }
            | TaskTerminator::BlockingRead { ready, .. }
            | TaskTerminator::BlockingReadDir { ready, .. }
            | TaskTerminator::BlockingExists { ready, .. }
            | TaskTerminator::BlockingNet { ready, .. }
            | TaskTerminator::PgQuery { ready, .. } => pending.push(*ready),
            TaskTerminator::ScopeDrain { ready, .. } => {
                budget.spend()?;
                pending.push(*ready);
            }
            TaskTerminator::Terminate => {
                return Err(invalid(
                    "normal execution cannot terminate without a cancellation context",
                ))
            }
            term => pending.extend(successors(term).into_iter().flatten()),
        }
    }
    let mut cleanup = vec![false; count];
    for state in &function.states {
        if has_finally {
            for operation in &state.operations {
                budget.spend()?;
                if let TaskOp::FinallyEnter { cleanup } = operation {
                    pending.push(*cleanup);
                }
            }
        }
        if let TaskTerminator::Suspend {
            cleanup: target, ..
        }
        | TaskTerminator::Await {
            cleanup: target, ..
        }
        | TaskTerminator::Timer {
            cleanup: target, ..
        }
        | TaskTerminator::BlockingWrite {
            cleanup: target, ..
        }
        | TaskTerminator::BlockingRead {
            cleanup: target, ..
        }
        | TaskTerminator::BlockingReadDir {
            cleanup: target, ..
        }
        | TaskTerminator::BlockingExists {
            cleanup: target, ..
        }
        | TaskTerminator::BlockingNet {
            cleanup: target, ..
        }
        | TaskTerminator::PgQuery {
            cleanup: target, ..
        }
        | TaskTerminator::ScopeDrain {
            cleanup: target, ..
        } = state.terminator
        {
            if matches!(state.terminator, TaskTerminator::ScopeDrain { .. }) {
                budget.spend()?;
            }
            pending.push(target);
        }
    }
    while let Some(id) = pending.pop() {
        budget.spend()?;
        if normal[id.0] {
            return Err(invalid("cleanup cannot reenter normal execution"));
        }
        if cleanup[id.0] {
            continue;
        }
        cleanup[id.0] = true;
        for operation in &function.states[id.0].operations {
            budget.spend()?;
            if matches!(
                operation,
                TaskOp::Start { .. } | TaskOp::StartIndirect { .. }
            ) {
                return Err(invalid("cleanup cannot Start a task"));
            }
            if matches!(operation, TaskOp::ScopeEnter { .. }) {
                return Err(invalid("cleanup cannot enter a scope"));
            }
            if matches!(
                operation,
                TaskOp::ScopeExitBegin { .. } | TaskOp::ScopeExitEnd { .. }
            ) {
                return Err(invalid(
                    "cleanup cannot enter a normal scope-exit operation",
                ));
            }
            if !has_finally
                && matches!(
                    operation,
                    TaskOp::Unary {
                        op: TaskUnaryOp::Negate,
                        ..
                    } | TaskOp::Binary {
                        op: TaskBinaryOp::Add
                            | TaskBinaryOp::Subtract
                            | TaskBinaryOp::Multiply
                            | TaskBinaryOp::Divide
                            | TaskBinaryOp::Remainder,
                        ..
                    }
                )
            {
                // A checked arithmetic failure must not replace the cleanup's
                // original cancellation/timeout with a normal runtime exit.
                return Err(invalid("cleanup cannot perform trapping arithmetic"));
            }
            if matches!(operation, TaskOp::CheckForLimit { .. }) {
                return Err(invalid("cleanup cannot validate a for iteration bound"));
            }
        }
        match &function.states[id.0].terminator {
            TaskTerminator::Jump { .. }
            | TaskTerminator::Branch { .. }
            | TaskTerminator::TryResult { .. } => pending.extend(
                successors(&function.states[id.0].terminator)
                    .into_iter()
                    .flatten(),
            ),
            TaskTerminator::Terminate => {}
            TaskTerminator::Exit { .. } => {
                return Err(invalid("cleanup cannot stage a normal Exit"))
            }
            _ => return Err(invalid("cleanup cannot complete or suspend")),
        }
    }
    // Every cycle must cross an unconditional raw-frame return: only Suspend
    // guarantees that. Source cooperative emission may combine such latches
    // inside its separate finite 64-dispatch quantum. Await may consume an already-ready/INLINE_FAILED value
    // and continue dispatching in this same poll, so it is not a progress cut.
    // ScopeDrain can also be immediately ready and is not a progress cut.
    // Scope stacks and carried ownership are checked on the original graph.
    if scoped {
        budget.spend_many(count)?;
    }
    let mut incoming = vec![0usize; count];
    for state in &function.states {
        if scoped {
            budget.spend()?;
        }
        if matches!(state.terminator, TaskTerminator::Suspend { .. }) {
            continue;
        }
        for target in successors(&state.terminator).into_iter().flatten() {
            if scoped
                || matches!(
                    state.terminator,
                    TaskTerminator::Await { .. }
                        | TaskTerminator::Timer { .. }
                        | TaskTerminator::BlockingWrite { .. }
                        | TaskTerminator::BlockingRead { .. }
                        | TaskTerminator::BlockingReadDir { .. }
                        | TaskTerminator::BlockingExists { .. }
                        | TaskTerminator::BlockingNet { .. }
                        | TaskTerminator::PgQuery { .. }
                )
            {
                budget.spend()?;
            }
            incoming[target.0] += 1;
        }
    }
    if scoped {
        budget.spend_many(count)?;
    }
    let mut ready: VecDeque<usize> = incoming
        .iter()
        .enumerate()
        .filter_map(|(id, &edges)| (edges == 0).then_some(id))
        .collect();
    let mut visited = 0;
    while let Some(id) = ready.pop_front() {
        budget.spend()?;
        visited += 1;
        if matches!(
            function.states[id].terminator,
            TaskTerminator::Suspend { .. }
        ) {
            continue;
        }
        for target in successors(&function.states[id].terminator)
            .into_iter()
            .flatten()
        {
            if scoped
                || matches!(
                    function.states[id].terminator,
                    TaskTerminator::Await { .. }
                        | TaskTerminator::Timer { .. }
                        | TaskTerminator::BlockingWrite { .. }
                        | TaskTerminator::BlockingRead { .. }
                        | TaskTerminator::BlockingReadDir { .. }
                        | TaskTerminator::BlockingExists { .. }
                        | TaskTerminator::BlockingNet { .. }
                        | TaskTerminator::PgQuery { .. }
                )
            {
                budget.spend()?;
            }
            incoming[target.0] -= 1;
            if incoming[target.0] == 0 {
                if scoped {
                    budget.spend()?;
                }
                ready.push_back(target.0);
            }
        }
    }
    if visited != count {
        return Err(invalid("cycle without suspension is not supported"));
    }
    Ok(normal)
}

/// One top plus each declaration's unique parent represents the entire stack.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScopeTop {
    Root,
    Scope(TaskScopeId),
}

#[derive(Clone, Copy)]
enum ScopeParent {
    Undeclared,
    Declared,
    Bound(ScopeTop),
}

struct ScopeLayout {
    descriptors: Vec<TaskScopeFrame>,
    // Retain already-computed facts only for the marker-enabled path.
    exit_parents: Vec<ScopeParent>,
    exit_inputs: Vec<Option<ScopeTop>>,
}

impl ScopeLayout {
    fn mask(&self, scope: TaskScopeId) -> u64 {
        // IDs and every ScopeDrain reference were checked before dataflow.
        self.descriptors[scope.0].task_mask
    }
}

/// Exhaustive: adding an owner-producing operation must update this selection.
fn operation_destination(operation: &TaskOp) -> Option<SlotId> {
    match operation {
        TaskOp::Collection {
            operation: TaskCollectionOperation::NullableViewEnd,
            ..
        } => None,
        TaskOp::Collection { dst, .. }
        | TaskOp::Init { dst, .. }
        | TaskOp::InitCallable { dst, .. }
        | TaskOp::CloneCallable { dst, .. }
        | TaskOp::ArrayClone { dst, .. }
        | TaskOp::ArrayLen { dst, .. }
        | TaskOp::StringLen { dst, .. }
        | TaskOp::TextSpan { dst, .. }
        | TaskOp::StringContainsStep { dst, .. }
        | TaskOp::StringClone { dst, .. }
        | TaskOp::PrimitiveString { dst, .. }
        | TaskOp::Bytes { dst, .. }
        | TaskOp::StringConcat { dst, .. }
        | TaskOp::ArrayTake { dst, .. }
        | TaskOp::ArrayRead { dst, .. }
        | TaskOp::ArrayTryGet { dst, .. }
        | TaskOp::Copy { dst, .. }
        | TaskOp::Move { dst, .. }
        | TaskOp::EnumStringMove { dst, .. }
        | TaskOp::WrapOk { dst, .. }
        | TaskOp::MakeError { dst, .. }
        | TaskOp::WrapError { dst, .. }
        | TaskOp::ErrorField { dst, .. }
        | TaskOp::RecordField { dst, .. }
        | TaskOp::HttpResponse { dst, .. }
        | TaskOp::HttpMapGet { dst, .. }
        | TaskOp::PgResult { dst, .. }
        | TaskOp::JsonEncodeObject { dst, .. }
        | TaskOp::JsonDecode { dst, .. }
        | TaskOp::SyncCall { dst, .. }
        | TaskOp::JsonValue { dst, .. }
        | TaskOp::JsonObject { dst, .. }
        | TaskOp::ArrayMake { dst, .. }
        | TaskOp::RecordMake { dst, .. }
        | TaskOp::Start { dst, .. }
        | TaskOp::StartIndirect { dst, .. }
        | TaskOp::Unary { dst, .. }
        | TaskOp::Binary { dst, .. } => Some(*dst),
        TaskOp::HttpHeaderSet { .. }
        | TaskOp::ScopeEnter { .. }
        | TaskOp::ScopeExitBegin { .. }
        | TaskOp::ScopeExitEnd { .. }
        | TaskOp::ArrayStore { .. }
        | TaskOp::Read { .. }
        | TaskOp::CheckForLimit { .. }
        | TaskOp::Drop { .. }
        | TaskOp::DropIfInit { .. }
        | TaskOp::Print { .. }
        | TaskOp::FinallyEnter { .. }
        | TaskOp::FinallyLeave { .. }
        | TaskOp::FinallyUnwindBegin
        | TaskOp::FinallyUnwindEnd => None,
    }
}

fn validate_scope_layout(
    function: &TaskFunction,
    count: usize,
    normal: &[bool],
    capture_exits: bool,
    budget: &mut Budget,
) -> KuResult<ScopeLayout> {
    if count == 0 {
        // No new walk, allocation or analysis charge on the legacy path.
        return Ok(ScopeLayout {
            descriptors: Vec::new(),
            exit_parents: Vec::new(),
            exit_inputs: Vec::new(),
        });
    }
    budget.spend_many(count)?;
    let mut descriptors: Vec<_> = (0..count)
        .map(|index| TaskScopeFrame {
            scope: TaskScopeId(index),
            task_mask: 0,
        })
        .collect();
    budget.spend_many(count)?;
    let mut parents = vec![ScopeParent::Undeclared; count];
    budget.spend_many(64)?;
    let mut owners = [None; 64];
    for (id, state) in function.states.iter().enumerate() {
        budget.spend()?;
        for operation in &state.operations {
            budget.spend()?;
            if let TaskOp::ScopeEnter { scope, tasks } = operation {
                if !normal[id] {
                    return Err(invalid("ScopeEnter must be normal-reachable"));
                }
                let Some(parent) = parents.get_mut(scope.0) else {
                    return Err(invalid("scope ids must be dense declaration indices"));
                };
                if !matches!(*parent, ScopeParent::Undeclared) {
                    return Err(invalid("duplicate scope declaration"));
                }
                *parent = ScopeParent::Declared;
                budget.spend_many(tasks.len())?;
                let mut mask = 0u64;
                for &task in tasks {
                    if owners[task.0].is_some() {
                        return Err(invalid("duplicate or overlapping scope Task member"));
                    }
                    owners[task.0] = Some(*scope);
                    mask |= bit(task);
                }
                descriptors[scope.0].task_mask = mask;
            }
        }
        if let TaskTerminator::ScopeDrain { scope, .. } = state.terminator {
            budget.spend()?;
            if !normal[id] {
                return Err(invalid("ScopeDrain must be normal-reachable"));
            }
            if scope.0 >= count {
                return Err(invalid("ScopeDrain references an unknown scope"));
            }
        }
    }
    // There are exactly count distinct declarations with IDs in 0..count.
    // Therefore no missing declaration or caller-sized sparse allocation exists.
    budget.spend_many(function.states.len())?;
    let mut inputs = vec![None; function.states.len()];
    inputs[function.entry.0] = Some(ScopeTop::Root);
    let mut pending = VecDeque::new();
    budget.spend()?;
    pending.push_back(function.entry);
    while let Some(id) = pending.pop_front() {
        budget.spend()?;
        let mut top = inputs[id.0].expect("queued scope states have a context");
        for operation in &function.states[id.0].operations {
            budget.spend()?;
            if let TaskOp::ScopeEnter { scope, .. } = operation {
                if !matches!(parents[scope.0], ScopeParent::Declared) {
                    return Err(invalid("scope declaration cannot be reentered"));
                }
                parents[scope.0] = ScopeParent::Bound(top);
                top = ScopeTop::Scope(*scope);
            }
            if let Some(dst) = operation_destination(operation) {
                if matches!(function.slots[dst.0].ty, TaskSlotType::Task { .. }) {
                    let owner = owners[dst.0].map_or(ScopeTop::Root, ScopeTop::Scope);
                    if owner != top {
                        return Err(invalid(
                            "Task destination must belong to the innermost active scope",
                        ));
                    }
                    if let TaskOp::Move { src, .. } = operation {
                        if owners[src.0] != owners[dst.0] {
                            return Err(invalid("Task Move cannot cross ownership scopes"));
                        }
                    }
                }
            }
        }
        let next = match function.states[id.0].terminator {
            TaskTerminator::ScopeDrain { scope, ready, .. } => {
                if top != ScopeTop::Scope(scope) {
                    return Err(invalid("ScopeDrain must close the innermost active scope"));
                }
                let ScopeParent::Bound(parent) = parents[scope.0] else {
                    return Err(invalid("ScopeDrain has no active declaration"));
                };
                top = parent;
                [Some(ready), None]
            }
            TaskTerminator::Suspend { resume, .. } => [Some(resume), None],
            TaskTerminator::Await { ready, .. }
            | TaskTerminator::Timer { ready, .. }
            | TaskTerminator::BlockingWrite { ready, .. }
            | TaskTerminator::BlockingRead { ready, .. }
            | TaskTerminator::BlockingReadDir { ready, .. }
            | TaskTerminator::BlockingExists { ready, .. }
            | TaskTerminator::BlockingNet { ready, .. }
            | TaskTerminator::PgQuery { ready, .. } => [Some(ready), None],
            ref term => successors(term),
        };
        for target in next.into_iter().flatten() {
            budget.spend()?;
            match inputs[target.0] {
                Some(existing) if existing != top => {
                    return Err(invalid("normal join has different active scope stacks"));
                }
                Some(_) => {}
                None => {
                    inputs[target.0] = Some(top);
                    budget.spend()?;
                    pending.push_back(target);
                }
            }
        }
    }
    Ok(ScopeLayout {
        descriptors,
        exit_parents: if capture_exits { parents } else { Vec::new() },
        exit_inputs: if capture_exits { inputs } else { Vec::new() },
    })
}

fn validate_scope_exits(
    function: &TaskFunction,
    masks: SlotMasks,
    normal: &[bool],
    scopes: &ScopeLayout,
    budget: &mut Budget,
) -> KuResult<TaskScopeExitPlan> {
    if !masks.has_scope_exit {
        return Ok(TaskScopeExitPlan::default());
    }
    let count = masks.scope_exit_count;
    if count == 0 || scopes.exit_inputs.len() != function.states.len() {
        return Err(invalid(
            "scope-exit operation requires a Begin and active scope",
        ));
    }
    budget.spend_many(count)?;
    let mut begins = vec![None; count];
    budget.spend_many(count)?;
    let mut ends = vec![None; count];
    for (id, state) in function.states.iter().enumerate() {
        budget.spend()?;
        for operation in &state.operations {
            budget.spend()?;
            let (exit, is_begin) = match operation {
                TaskOp::ScopeExitBegin { exit, .. } => (*exit, true),
                TaskOp::ScopeExitEnd { exit } => (*exit, false),
                _ => continue,
            };
            if !normal[id]
                || state.operations.len() != 1
                || !matches!(state.terminator, TaskTerminator::Jump { .. })
            {
                return Err(invalid(
                    "scope-exit marker requires a dedicated normal Jump state",
                ));
            }
            let table = if is_begin { &mut begins } else { &mut ends };
            let cell = table
                .get_mut(exit.0)
                .ok_or_else(|| invalid("scope-exit ids must be dense Begin indices"))?;
            if cell.replace(StateId(id)).is_some() {
                return Err(invalid("duplicate scope-exit marker"));
            }
        }
    }
    budget.spend_many(function.states.len())?;
    let mut state_operations = vec![None; function.states.len()];
    budget.spend_many(count)?;
    let mut operations = Vec::with_capacity(count);
    for index in 0..count {
        budget.spend()?;
        let begin = begins[index].ok_or_else(|| invalid("missing scope-exit Begin"))?;
        let end = ends[index].ok_or_else(|| invalid("missing scope-exit End"))?;
        let TaskOp::ScopeExitBegin { retain, .. } = function.states[begin.0].operations[0] else {
            return Err(invalid("scope-exit Begin descriptor mismatch"));
        };
        if retain.is_some_and(|scope| scope.0 >= scopes.descriptors.len()) {
            return Err(invalid("scope-exit retain references an unknown scope"));
        }
        let retained = retain.map_or(ScopeTop::Root, ScopeTop::Scope);
        let mut top = scopes.exit_inputs[begin.0]
            .ok_or_else(|| invalid("scope-exit Begin has no normal scope context"))?;
        if top == retained {
            return Err(invalid("scope-exit retain must be a proper ancestor"));
        }
        while top != retained {
            budget.spend()?;
            let ScopeTop::Scope(scope) = top else {
                return Err(invalid("scope-exit retain must be a proper ancestor"));
            };
            let Some(ScopeParent::Bound(parent)) = scopes.exit_parents.get(scope.0) else {
                return Err(invalid("scope-exit retain has no bound ancestor"));
            };
            top = *parent;
        }
        let TaskTerminator::Jump {
            target: mut current,
        } = function.states[begin.0].terminator
        else {
            return Err(invalid("scope-exit Begin must Jump"));
        };
        let exit = TaskScopeExitId(index);
        loop {
            budget.spend()?;
            if !normal[current.0] || state_operations[current.0].replace(exit).is_some() {
                return Err(invalid("overlapping or cyclic scope-exit operation"));
            }
            let state = &function.states[current.0];
            if current == end {
                if scopes.exit_inputs[current.0] != Some(retained) {
                    return Err(invalid("scope-exit End has not reached its retained scope"));
                }
                break;
            }
            for operation in &state.operations {
                budget.spend()?;
                if !matches!(operation, TaskOp::Drop { .. } | TaskOp::DropIfInit { .. }) {
                    return Err(invalid("scope-exit operation permits only Value drops"));
                }
            }
            current = match state.terminator {
                TaskTerminator::Jump { target } => target,
                TaskTerminator::ScopeDrain { ready, .. } => ready,
                _ => {
                    return Err(invalid(
                        "scope-exit operation requires a finite drain chain",
                    ))
                }
            };
        }
        budget.spend()?;
        operations.push(TaskScopeExitFrame {
            exit,
            begin,
            end,
            retain,
        });
    }
    // Check every incoming normal edge; a raw producer cannot bypass Begin
    // merely by targeting a state that was discovered by the linear walk.
    if state_operations[function.entry.0].is_some() {
        return Err(invalid("function entry bypasses scope-exit Begin"));
    }
    for (id, state) in function.states.iter().enumerate() {
        budget.spend()?;
        if !normal[id] {
            continue;
        }
        let mut outgoing = state_operations[id];
        match state.operations.as_slice() {
            [TaskOp::ScopeExitBegin { exit, .. }] => {
                if outgoing.is_some() {
                    return Err(invalid("nested scope-exit Begin"));
                }
                outgoing = Some(*exit);
            }
            [TaskOp::ScopeExitEnd { exit }] => {
                if outgoing != Some(*exit) {
                    return Err(invalid("scope-exit End identity mismatch"));
                }
                outgoing = None;
            }
            _ => {}
        }
        let next = match state.terminator {
            TaskTerminator::ScopeDrain { ready, .. }
            | TaskTerminator::Await { ready, .. }
            | TaskTerminator::Timer { ready, .. }
            | TaskTerminator::BlockingWrite { ready, .. }
            | TaskTerminator::BlockingRead { ready, .. }
            | TaskTerminator::BlockingReadDir { ready, .. }
            | TaskTerminator::BlockingExists { ready, .. }
            | TaskTerminator::BlockingNet { ready, .. }
            | TaskTerminator::PgQuery { ready, .. } => [Some(ready), None],
            TaskTerminator::Suspend { resume, .. } => [Some(resume), None],
            ref term => successors(term),
        };
        for target in next.into_iter().flatten() {
            budget.spend()?;
            if state_operations[target.0] != outgoing {
                return Err(invalid(
                    "normal edge crosses a scope-exit operation boundary",
                ));
            }
        }
    }
    Ok(TaskScopeExitPlan {
        operations,
        state_operations,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Initialized {
    must: u64,
    may: u64,
}

fn transfer(mut state: Initialized, operation: &TaskOp, owned: u64) -> Initialized {
    match operation {
        TaskOp::Collection {
            dst,
            operation: TaskCollectionOperation::NullableViewEnd,
            ..
        } => {
            state.must &= !bit(*dst);
            state.may &= !bit(*dst);
        }
        TaskOp::Collection {
            dst,
            source: Some(source),
            operation: TaskCollectionOperation::NullableSome,
            ..
        } => {
            state.must |= bit(*dst);
            state.may |= bit(*dst);
            if owned & bit(*source) != 0 {
                state.must &= !bit(*source);
                state.may &= !bit(*source);
            }
        }
        TaskOp::Collection { dst, .. }
        | TaskOp::Init { dst, .. }
        | TaskOp::InitCallable { dst, .. }
        | TaskOp::CloneCallable { dst, .. }
        | TaskOp::ArrayClone { dst, .. }
        | TaskOp::ArrayLen { dst, .. }
        | TaskOp::StringLen { dst, .. }
        | TaskOp::TextSpan { dst, .. }
        | TaskOp::StringContainsStep { dst, .. }
        | TaskOp::StringClone { dst, .. }
        | TaskOp::PrimitiveString { dst, .. }
        | TaskOp::Bytes { dst, .. }
        | TaskOp::StringConcat { dst, .. }
        | TaskOp::ArrayTake { dst, .. }
        | TaskOp::ArrayRead { dst, .. }
        | TaskOp::ArrayTryGet { dst, .. }
        | TaskOp::Copy { dst, .. }
        | TaskOp::Unary { dst, .. }
        | TaskOp::ErrorField { dst, .. }
        | TaskOp::RecordField { dst, .. }
        | TaskOp::HttpMapGet { dst, .. }
        | TaskOp::PgResult { dst, .. }
        | TaskOp::JsonEncodeObject { dst, .. }
        | TaskOp::JsonDecode { dst, .. }
        | TaskOp::Binary { dst, .. } => {
            state.must |= bit(*dst);
            state.may |= bit(*dst);
        }
        TaskOp::JsonValue {
            dst,
            source,
            operation,
            ..
        } => {
            let consumed = if matches!(
                operation,
                TaskJsonOperation::Take | TaskJsonOperation::AsInt | TaskJsonOperation::AsStr
            ) {
                bit(*source)
            } else {
                0
            };
            state.must = (state.must & !consumed) | bit(*dst);
            state.may = (state.may & !consumed) | bit(*dst);
        }
        TaskOp::JsonObject { dst, fields } => {
            let consumed = fields.iter().fold(0, |mask, (_, slot)| mask | bit(*slot)) & owned;
            state.must = (state.must & !consumed) | bit(*dst);
            state.may = (state.may & !consumed) | bit(*dst);
        }
        TaskOp::Move { dst, src } | TaskOp::EnumStringMove { dst, src, .. } => {
            state.must = (state.must & !bit(*src)) | bit(*dst);
            state.may = (state.may & !bit(*src)) | bit(*dst);
        }
        TaskOp::MakeError { dst, message: src } | TaskOp::WrapError { dst, src } => {
            state.must = (state.must & !bit(*src)) | bit(*dst);
            state.may = (state.may & !bit(*src)) | bit(*dst);
        }
        TaskOp::WrapOk { dst, src } => {
            let consumed = bit(*src) & owned;
            state.must = (state.must & !consumed) | bit(*dst);
            state.may = (state.may & !consumed) | bit(*dst);
        }
        TaskOp::HttpResponse { dst, body, .. } => {
            let consumed = body.map_or(0, bit);
            state.must = (state.must & !consumed) | bit(*dst);
            state.may = (state.may & !consumed) | bit(*dst);
        }
        TaskOp::Drop { slot } | TaskOp::DropIfInit { slot } => {
            state.must &= !bit(*slot);
            state.may &= !bit(*slot);
        }
        TaskOp::SyncCall {
            dst,
            arguments,
            string_views,
            ..
        } => {
            let consumed = arguments
                .iter()
                .enumerate()
                .filter(|(i, _)| string_views & (1u64 << i) == 0)
                .fold(0, |mask, (_, slot)| mask | bit(*slot))
                & owned;
            state.must = (state.must & !consumed) | bit(*dst);
            state.may = (state.may & !consumed) | bit(*dst);
        }
        TaskOp::ArrayMake {
            dst,
            elements: arguments,
        }
        | TaskOp::RecordMake {
            dst,
            elements: arguments,
        }
        | TaskOp::Start { dst, arguments, .. }
        | TaskOp::StartIndirect { dst, arguments, .. } => {
            let consumed = arguments.iter().fold(0, |mask, slot| mask | bit(*slot)) & owned;
            state.must = (state.must & !consumed) | bit(*dst);
            state.may = (state.may & !consumed) | bit(*dst);
        }
        TaskOp::ArrayStore { value, .. } => {
            let consumed = bit(*value) & owned;
            state.must &= !consumed;
            state.may &= !consumed;
        }
        TaskOp::HttpHeaderSet { .. }
        | TaskOp::Read { .. }
        | TaskOp::CheckForLimit { .. }
        | TaskOp::Print { .. }
        | TaskOp::ScopeEnter { .. }
        | TaskOp::ScopeExitBegin { .. }
        | TaskOp::ScopeExitEnd { .. }
        | TaskOp::FinallyEnter { .. }
        | TaskOp::FinallyLeave { .. }
        | TaskOp::FinallyUnwindBegin
        | TaskOp::FinallyUnwindEnd => {}
    }
    state
}

fn operation_work(operation: &TaskOp, budget: &mut Budget) -> KuResult<()> {
    budget.spend()?;
    match operation {
        TaskOp::ArrayMake {
            elements: arguments,
            ..
        }
        | TaskOp::RecordMake {
            elements: arguments,
            ..
        }
        | TaskOp::SyncCall { arguments, .. }
        | TaskOp::Start { arguments, .. }
        | TaskOp::StartIndirect { arguments, .. } => budget.spend_many(arguments.len())?,
        TaskOp::ArrayStore { .. } | TaskOp::TextSpan { .. } => budget.spend_many(3)?,
        TaskOp::Collection { .. } => budget.spend_many(2)?,
        TaskOp::Unary { .. } => budget.spend()?,
        TaskOp::JsonEncodeObject { fields, .. } | TaskOp::JsonObject { fields, .. } => {
            budget.spend_many(fields.len())?
        }
        TaskOp::Binary { .. }
        | TaskOp::StringConcat { .. }
        | TaskOp::ArrayRead { .. }
        | TaskOp::ArrayTryGet { .. } => budget.spend_many(2)?,
        _ => {}
    }
    Ok(())
}

fn edge_states(
    term: &TaskTerminator,
    input: Initialized,
    tasks: u64,
    scopes: &ScopeLayout,
) -> [Option<(StateId, Initialized)>; 2] {
    let changed = |removed: u64, added: u64| Initialized {
        must: (input.must & !removed) | added,
        may: (input.may & !removed) | added,
    };
    match term {
        TaskTerminator::ScopeDrain {
            scope,
            ready,
            cleanup,
        } => [
            Some((*ready, changed(scopes.mask(*scope), 0))),
            Some((*cleanup, changed(tasks, 0))),
        ],
        TaskTerminator::Suspend { resume, cleanup } => {
            [Some((*resume, input)), Some((*cleanup, changed(tasks, 0)))]
        }
        TaskTerminator::Timer {
            dst,
            ready,
            cleanup,
            ..
        }
        | TaskTerminator::BlockingWrite {
            dst,
            ready,
            cleanup,
            ..
        }
        | TaskTerminator::BlockingRead {
            dst,
            ready,
            cleanup,
            ..
        }
        | TaskTerminator::BlockingReadDir {
            dst,
            ready,
            cleanup,
            ..
        }
        | TaskTerminator::BlockingExists {
            dst,
            ready,
            cleanup,
            ..
        }
        | TaskTerminator::BlockingNet {
            dst,
            ready,
            cleanup,
            ..
        }
        | TaskTerminator::PgQuery {
            dst,
            ready,
            cleanup,
            ..
        } => [
            Some((
                *ready,
                changed(
                    match term {
                        TaskTerminator::BlockingNet {
                            operation: TaskNetOperation::Close,
                            inputs,
                            ..
                        } => inputs[0].map_or(0, bit),
                        _ => 0,
                    },
                    bit(*dst),
                ),
            )),
            Some((*cleanup, changed(tasks, 0))),
        ],
        TaskTerminator::Await {
            task,
            dst,
            ready,
            cleanup,
        } => [
            Some((*ready, changed(bit(*task), bit(*dst)))),
            Some((*cleanup, changed(tasks, 0))),
        ],
        TaskTerminator::TryResult {
            src,
            ok_value,
            err_result,
            ok,
            err,
        } => [
            Some((*ok, changed(bit(*src), bit(*ok_value)))),
            Some((*err, changed(bit(*src), bit(*err_result)))),
        ],
        _ => successors(term).map(|target| target.map(|target| (target, input))),
    }
}

fn initialized_states(
    function: &TaskFunction,
    masks: SlotMasks,
    scopes: &ScopeLayout,
    finally: &TaskFinallyPlan,
    budget: &mut Budget,
) -> KuResult<Vec<Option<Initialized>>> {
    let mut inputs = vec![None; function.states.len()];
    inputs[function.entry.0] = Some(Initialized {
        must: masks.parameters,
        may: masks.parameters,
    });
    let mut queued = vec![false; function.states.len()];
    queued[function.entry.0] = true;
    let mut pending = VecDeque::from([function.entry]);
    while let Some(id) = pending.pop_front() {
        budget.spend()?;
        queued[id.0] = false;
        let mut output = inputs[id.0].expect("queued states have input facts");
        let cancellation_input = output;
        for operation in &function.states[id.0].operations {
            operation_work(operation, budget)?;
            output = transfer(output, operation, masks.owned);
        }
        let cancellation = finally
            .state_cleanup
            .get(id.0)
            .copied()
            .flatten()
            .map(|target| {
                let removed = masks.tasks
                    | finally.regions[id.0].map_or(0, |region| finally.region_slots[region.0]);
                (
                    target,
                    Initialized {
                        must: cancellation_input.must & !removed,
                        may: cancellation_input.may & !removed,
                    },
                )
            });
        for (target, output) in edge_states(
            &function.states[id.0].terminator,
            output,
            masks.tasks,
            scopes,
        )
        .into_iter()
        .flatten()
        .chain(cancellation)
        {
            budget.spend()?;
            let merged = match inputs[target.0] {
                Some(existing) => Initialized {
                    must: existing.must & output.must,
                    may: existing.may | output.may,
                },
                None => output,
            };
            if inputs[target.0] != Some(merged) {
                inputs[target.0] = Some(merged);
                if !queued[target.0] {
                    queued[target.0] = true;
                    pending.push_back(target);
                }
            }
        }
    }
    Ok(inputs)
}

struct LiveStates {
    at_entry: Vec<u64>,
    before_terminator: Vec<u64>,
}

fn live_states(
    function: &TaskFunction,
    tasks: u64,
    scopes: &ScopeLayout,
    finally: &TaskFinallyPlan,
    budget: &mut Budget,
) -> KuResult<LiveStates> {
    let mut live_in = vec![0u64; function.states.len()];
    let mut live_out = vec![0u64; function.states.len()];
    loop {
        let mut changed = false;
        for (id, state) in function.states.iter().enumerate().rev() {
            budget.spend()?;
            let output = match state.terminator {
                TaskTerminator::ScopeDrain {
                    scope,
                    ready,
                    cleanup,
                } => (live_in[ready.0] & !scopes.mask(scope)) | (live_in[cleanup.0] & !tasks),
                TaskTerminator::Suspend { resume, cleanup } => {
                    live_in[resume.0] | (live_in[cleanup.0] & !tasks)
                }
                TaskTerminator::Await {
                    dst,
                    ready,
                    cleanup,
                    ..
                }
                | TaskTerminator::Timer {
                    dst,
                    ready,
                    cleanup,
                    ..
                }
                | TaskTerminator::BlockingWrite {
                    dst,
                    ready,
                    cleanup,
                    ..
                }
                | TaskTerminator::BlockingRead {
                    dst,
                    ready,
                    cleanup,
                    ..
                }
                | TaskTerminator::BlockingReadDir {
                    dst,
                    ready,
                    cleanup,
                    ..
                }
                | TaskTerminator::BlockingExists {
                    dst,
                    ready,
                    cleanup,
                    ..
                }
                | TaskTerminator::BlockingNet {
                    dst,
                    ready,
                    cleanup,
                    ..
                }
                | TaskTerminator::PgQuery {
                    dst,
                    ready,
                    cleanup,
                    ..
                } => (live_in[ready.0] & !bit(dst)) | (live_in[cleanup.0] & !tasks),
                TaskTerminator::TryResult {
                    ok_value,
                    err_result,
                    ok,
                    err,
                    ..
                } => (live_in[ok.0] & !bit(ok_value)) | (live_in[err.0] & !bit(err_result)),
                _ => successors(&state.terminator)
                    .into_iter()
                    .flatten()
                    .fold(0, |live, next| live | live_in[next.0]),
            };
            let mut live = output;
            match state.terminator {
                TaskTerminator::Branch { condition, .. } => live |= bit(condition),
                TaskTerminator::Complete { value } | TaskTerminator::Exit { value } => {
                    live |= bit(value)
                }
                TaskTerminator::Await { task, .. } => live |= bit(task),
                TaskTerminator::Timer { millis, .. } => live |= bit(millis),
                TaskTerminator::BlockingWrite { path, content, .. } => {
                    live |= bit(path) | bit(content)
                }
                TaskTerminator::BlockingRead { path, .. }
                | TaskTerminator::BlockingReadDir { path, .. }
                | TaskTerminator::BlockingExists { path, .. } => live |= bit(path),
                TaskTerminator::PgQuery {
                    client,
                    sql,
                    params,
                    typed,
                    ..
                } => {
                    live |= bit(client)
                        | bit(sql)
                        | bit(params)
                        | typed.map_or(0, |(a, b)| bit(a) | bit(b))
                }
                TaskTerminator::BlockingNet { inputs, .. } => {
                    live |= inputs
                        .iter()
                        .flatten()
                        .fold(0, |mask, slot| mask | bit(*slot));
                }
                TaskTerminator::ScopeDrain { scope, .. } => live |= scopes.mask(scope),
                TaskTerminator::TryResult { src, .. } => live |= bit(src),
                _ => {}
            }
            for operation in state.operations.iter().rev() {
                operation_work(operation, budget)?;
                match operation {
                    TaskOp::FinallyEnter { .. }
                    | TaskOp::FinallyLeave { .. }
                    | TaskOp::FinallyUnwindBegin
                    | TaskOp::FinallyUnwindEnd
                    | TaskOp::ScopeEnter { .. }
                    | TaskOp::ScopeExitBegin { .. }
                    | TaskOp::ScopeExitEnd { .. } => {}
                    TaskOp::Collection {
                        dst, source, other, ..
                    } => {
                        live = (live & !bit(*dst)) | source.map_or(0, bit) | other.map_or(0, bit);
                    }
                    TaskOp::Init { dst, .. } | TaskOp::InitCallable { dst, .. } => {
                        live &= !bit(*dst)
                    }
                    TaskOp::Copy { dst, src }
                    | TaskOp::CloneCallable { dst, src }
                    | TaskOp::ArrayClone { dst, src }
                    | TaskOp::ArrayLen { dst, src }
                    | TaskOp::StringLen { dst, src, .. }
                    | TaskOp::StringClone { dst, src }
                    | TaskOp::PrimitiveString { dst, src }
                    | TaskOp::Move { dst, src }
                    | TaskOp::EnumStringMove { dst, src, .. }
                    | TaskOp::WrapOk { dst, src }
                    | TaskOp::WrapError { dst, src }
                    | TaskOp::MakeError { dst, message: src }
                    | TaskOp::ErrorField { dst, src, .. }
                    | TaskOp::RecordField { dst, src, .. }
                    | TaskOp::Unary { dst, src, .. } => live = (live & !bit(*dst)) | bit(*src),
                    TaskOp::Bytes {
                        dst, src, index, ..
                    } => {
                        live = (live & !bit(*dst)) | bit(*src) | index.map_or(0, bit);
                    }
                    TaskOp::TextSpan {
                        dst,
                        source,
                        left,
                        right,
                        ..
                    } => {
                        live = (live & !bit(*dst)) | bit(*source) | bit(*left) | bit(*right);
                    }
                    TaskOp::StringContainsStep {
                        dst,
                        haystack,
                        needle,
                        offset,
                        matched,
                    } => {
                        live = (live & !bit(*dst))
                            | bit(*haystack)
                            | bit(*needle)
                            | bit(*offset)
                            | bit(*matched);
                    }
                    TaskOp::HttpResponse {
                        dst, body, status, ..
                    } => {
                        live = (live & !bit(*dst)) | body.map_or(0, bit) | status.map_or(0, bit);
                    }
                    TaskOp::JsonEncodeObject { dst, fields }
                    | TaskOp::JsonObject { dst, fields } => {
                        live = (live & !bit(*dst))
                            | fields.iter().fold(0, |mask, (_, slot)| mask | bit(*slot));
                    }
                    TaskOp::SyncCall { dst, arguments, .. } => {
                        live = (live & !bit(*dst))
                            | arguments
                                .iter()
                                .fold(0, |mask, argument| mask | bit(*argument));
                    }
                    TaskOp::JsonDecode { dst, text } => live = (live & !bit(*dst)) | bit(*text),
                    TaskOp::JsonValue {
                        dst,
                        source,
                        key,
                        operation,
                    } => {
                        live = (live & !bit(*dst)) | bit(*source) | key.map_or(0, bit);
                        if let TaskJsonOperation::GetOr(fallback) = operation {
                            live |= bit(*fallback);
                        }
                    }
                    TaskOp::PgResult {
                        dst,
                        source,
                        row,
                        col,
                        ..
                    } => {
                        live = (live & !bit(*dst))
                            | bit(*source)
                            | row.map_or(0, bit)
                            | col.map_or(0, bit);
                    }
                    TaskOp::HttpHeaderSet {
                        response,
                        key,
                        value,
                    } => {
                        live |= bit(*response) | bit(*key) | bit(*value);
                    }
                    TaskOp::HttpMapGet {
                        dst, request, key, ..
                    } => {
                        live = (live & !bit(*dst)) | bit(*request) | bit(*key);
                    }
                    TaskOp::ArrayStore {
                        array,
                        index,
                        value,
                    } => live |= bit(*array) | bit(*index) | bit(*value),
                    TaskOp::ArrayTake {
                        dst,
                        array: left,
                        index: right,
                    }
                    | TaskOp::ArrayRead {
                        dst,
                        array: left,
                        index: right,
                    }
                    | TaskOp::ArrayTryGet {
                        dst,
                        array: left,
                        index: right,
                    }
                    | TaskOp::Binary {
                        dst, left, right, ..
                    }
                    | TaskOp::StringConcat { dst, left, right } => {
                        live = (live & !bit(*dst)) | bit(*left) | bit(*right)
                    }
                    TaskOp::Read { slot }
                    | TaskOp::CheckForLimit { slot }
                    | TaskOp::Drop { slot }
                    | TaskOp::DropIfInit { slot } => live |= bit(*slot),
                    TaskOp::Print { value, .. } => live |= bit(*value),
                    TaskOp::ArrayMake {
                        dst,
                        elements: arguments,
                    }
                    | TaskOp::RecordMake {
                        dst,
                        elements: arguments,
                    }
                    | TaskOp::Start { dst, arguments, .. } => {
                        live &= !bit(*dst);
                        for argument in arguments {
                            live |= bit(*argument);
                        }
                    }
                    TaskOp::StartIndirect {
                        dst,
                        callee,
                        arguments,
                    } => {
                        live = (live & !bit(*dst)) | bit(*callee);
                        for argument in arguments {
                            live |= bit(*argument);
                        }
                    }
                }
            }
            if let Some(target) = finally.state_cleanup.get(id).copied().flatten() {
                let removed =
                    tasks | finally.regions[id].map_or(0, |region| finally.region_slots[region.0]);
                live |= live_in[target.0] & !removed;
            }
            changed |= live_in[id] != live;
            live_in[id] = live;
            live_out[id] = output;
        }
        if !changed {
            return Ok(LiveStates {
                at_entry: live_in,
                before_terminator: live_out,
            });
        }
    }
}

fn validate_ownership_and_plan(
    function: &TaskFunction,
    masks: SlotMasks,
    inputs: &[Option<Initialized>],
    live: &LiveStates,
    scopes: ScopeLayout,
    finally: &TaskFinallyPlan,
    budget: &mut Budget,
) -> KuResult<TaskFunctionFrame> {
    // Exit can return to the adapter even when the function has no Task slots.
    // Preserve every Owned Value for runtime-error and staged-result cleanup;
    // ordinary dead Copy temporaries still need no persistent storage.
    let hosted = masks.tasks != 0
        || masks.exit_bridge
        || masks.has_timer
        || masks.has_blocking
        || masks.has_error_projection;
    let mut frame = masks.parameters | masks.tasks | masks.callables;
    if hosted {
        frame |= masks.owned;
    }
    if !finally.state_cleanup.is_empty() {
        // Cancellation is observable at every dispatch boundary. The fixed
        // 64-slot frame keeps Copy temporaries too; no dynamic unwind stack.
        let declared = if function.slots.len() == 64 {
            u64::MAX
        } else {
            (1u64 << function.slots.len()) - 1
        };
        frame |= declared & !masks.borrowed;
    }
    let mut suspensions = Vec::new();
    let mut cooperative = 0u64;
    for (id, block) in function.states.iter().enumerate() {
        let Some(mut state) = inputs[id] else {
            continue;
        };
        let before_terminator = live.before_terminator[id];
        // A dispatch yield can resume at a state entry after the predecessor
        // wrote an edge result. That result is absent before the terminator
        // (for example, the success payload of TryResult) but live on entry.
        cooperative |= (live.at_entry[id] | before_terminator) & !masks.borrowed;
        if finally.state_cleanup.get(id).copied().flatten().is_some() {
            // A cancellation can return between any two states, including
            // states without a suspension. Preserve Copy values read there.
            frame |= before_terminator & state.may;
        }
        budget.spend()?;
        for operation in &block.operations {
            operation_work(operation, budget)?;
            if let TaskOp::Collection { source, other, .. } = operation {
                for source in source.iter().chain(other) {
                    if state.must & bit(*source) == 0 {
                        return Err(invalid("collection reads an uninitialized operand"));
                    }
                }
            }
            let source = match operation {
                TaskOp::Copy { src, .. }
                | TaskOp::CloneCallable { src, .. }
                | TaskOp::ArrayClone { src, .. }
                | TaskOp::ArrayLen { src, .. }
                | TaskOp::StringLen { src, .. }
                | TaskOp::StringClone { src, .. }
                | TaskOp::PrimitiveString { src, .. }
                | TaskOp::Bytes { src, .. }
                | TaskOp::StartIndirect { callee: src, .. }
                | TaskOp::Move { src, .. }
                | TaskOp::EnumStringMove { src, .. }
                | TaskOp::WrapOk { src, .. }
                | TaskOp::WrapError { src, .. }
                | TaskOp::MakeError { message: src, .. }
                | TaskOp::ErrorField { src, .. }
                | TaskOp::RecordField { src, .. }
                | TaskOp::JsonDecode { text: src, .. }
                | TaskOp::JsonValue { source: src, .. }
                | TaskOp::Unary { src, .. } => Some(*src),
                TaskOp::Read { slot } | TaskOp::CheckForLimit { slot } | TaskOp::Drop { slot } => {
                    Some(*slot)
                }
                TaskOp::Print { value, .. } => Some(*value),
                _ => None,
            };
            if source.is_some_and(|slot| state.must & bit(slot) == 0) {
                return Err(invalid(
                    "read, move or drop of a slot that is not definitely initialized",
                ));
            }
            if let TaskOp::HttpResponse { body, status, .. } = operation {
                if body
                    .iter()
                    .chain(status)
                    .any(|slot| state.must & bit(*slot) == 0)
                {
                    return Err(invalid("HttpResponse reads an uninitialized operand"));
                }
            }
            if let TaskOp::JsonEncodeObject { fields, .. } | TaskOp::JsonObject { fields, .. } =
                operation
            {
                budget.spend_many(fields.len())?;
                if fields.iter().any(|(_, slot)| state.must & bit(*slot) == 0) {
                    return Err(invalid("JSON literal reads an uninitialized field"));
                }
            }
            if let TaskOp::SyncCall { arguments, .. } = operation {
                if arguments
                    .iter()
                    .any(|argument| state.must & bit(*argument) == 0)
                {
                    return Err(invalid("SyncCall reads an uninitialized argument"));
                }
            }
            if let TaskOp::JsonValue {
                operation: TaskJsonOperation::GetOr(fallback),
                ..
            } = operation
            {
                if state.must & bit(*fallback) == 0 {
                    return Err(invalid("GetOr reads an uninitialized default"));
                }
            }
            if let TaskOp::JsonValue { key: Some(key), .. } = operation {
                if state.must & bit(*key) == 0 {
                    return Err(invalid("JsonValue reads an uninitialized key"));
                }
            }
            if let TaskOp::PgResult {
                source, row, col, ..
            } = operation
            {
                let required = bit(*source) | row.map_or(0, bit) | col.map_or(0, bit);
                if state.must & required != required {
                    return Err(invalid("PgResult reads an uninitialized operand"));
                }
            }
            if let TaskOp::HttpHeaderSet {
                response,
                key,
                value,
            } = operation
            {
                let required = bit(*response) | bit(*key) | bit(*value);
                if state.must & required != required {
                    return Err(invalid("HttpHeaderSet reads an uninitialized operand"));
                }
            }
            if let TaskOp::HttpMapGet { request, key, .. } = operation {
                if state.must & (bit(*request) | bit(*key)) != (bit(*request) | bit(*key)) {
                    return Err(invalid("HttpMapGet reads an uninitialized operand"));
                }
            }
            if let TaskOp::Bytes {
                index: Some(index), ..
            } = operation
            {
                if state.must & bit(*index) == 0 {
                    return Err(invalid("Bytes.get reads an uninitialized index"));
                }
            }
            if let TaskOp::ArrayStore {
                array,
                index,
                value,
            } = operation
            {
                let required = bit(*array) | bit(*index) | bit(*value);
                if state.must & required != required {
                    return Err(invalid("array store requires initialized operands"));
                }
            }
            if let TaskOp::TextSpan {
                source,
                left,
                right,
                ..
            } = operation
            {
                let required = bit(*source) | bit(*left) | bit(*right);
                if state.must & required != required {
                    return Err(invalid("text span reads uninitialized slot"));
                }
            }
            if let TaskOp::StringContainsStep {
                haystack,
                needle,
                offset,
                matched,
                ..
            } = operation
            {
                let required = bit(*haystack) | bit(*needle) | bit(*offset) | bit(*matched);
                if state.must & required != required {
                    return Err(invalid("StringContainsStep reads an uninitialized operand"));
                }
            }
            if let TaskOp::Binary { left, right, .. }
            | TaskOp::StringConcat { left, right, .. }
            | TaskOp::ArrayRead {
                array: left,
                index: right,
                ..
            }
            | TaskOp::ArrayTryGet {
                array: left,
                index: right,
                ..
            }
            | TaskOp::ArrayTake {
                array: left,
                index: right,
                ..
            } = operation
            {
                if state.must & bit(*left) == 0 || state.must & bit(*right) == 0 {
                    return Err(invalid(
                        "Binary reads a slot that is not definitely initialized",
                    ));
                }
            }
            if let TaskOp::ArrayMake {
                elements: arguments,
                ..
            }
            | TaskOp::RecordMake {
                elements: arguments,
                ..
            }
            | TaskOp::Start { arguments, .. }
            | TaskOp::StartIndirect { arguments, .. } = operation
            {
                // Initialization checking and the consuming transfer each walk
                // the bounded argument list; account for both visits.
                budget.spend_many(arguments.len())?;
                if arguments.iter().any(|slot| state.must & bit(*slot) == 0) {
                    return Err(invalid(
                        "Start reads an argument that is not definitely initialized",
                    ));
                }
            }
            if let TaskOp::ScopeEnter { scope, .. } = operation {
                if state.may & scopes.mask(*scope) != 0 {
                    return Err(invalid("ScopeEnter has a possibly initialized Task owner"));
                }
            }
            let destination = operation_destination(operation);
            if destination.is_some_and(|slot| state.may & masks.owned & bit(slot) != 0) {
                return Err(invalid(
                    "overwriting a possibly initialized owned slot without drop",
                ));
            }
            state = transfer(state, operation, masks.owned);
        }
        match block.terminator {
            TaskTerminator::Branch { condition, .. } if state.must & bit(condition) == 0 => {
                return Err(invalid("branch reads an uninitialized condition"))
            }
            TaskTerminator::Complete { value } => {
                if state.must & bit(value) == 0 {
                    return Err(invalid("completion reads an uninitialized Result"));
                }
                if state.may & masks.owned & !masks.tasks & !bit(value) != 0 {
                    return Err(invalid("completion leaves owned slots without cleanup"));
                }
            }
            TaskTerminator::Exit { value } => {
                if state.must & bit(value) == 0 {
                    return Err(invalid("Exit reads an uninitialized Result"));
                }
                if state.may & masks.borrowed != 0 {
                    return Err(invalid("borrowed value cannot cross Exit boundary"));
                }
                // There is no successor: the matching Result moves into the
                // staged exit record, while all other Owned bits remain for
                // mandatory generated cleanup after Task-owner handoff. They
                // are already persistent because Exit always requires hosting.
            }
            TaskTerminator::Terminate if state.may & masks.owned != 0 => {
                return Err(invalid("termination leaves owned slots without cleanup"))
            }
            TaskTerminator::TryResult {
                src,
                ok_value,
                err_result,
                ..
            } => {
                if state.must & bit(src) == 0 {
                    return Err(invalid(
                        "TryResult reads a Result that is not definitely initialized",
                    ));
                }
                if state.may & masks.owned & (bit(ok_value) | bit(err_result)) != 0 {
                    return Err(invalid(
                        "TryResult overwrites a possibly initialized owned destination",
                    ));
                }
            }
            TaskTerminator::Suspend { .. }
            | TaskTerminator::Await { .. }
            | TaskTerminator::Timer { .. }
            | TaskTerminator::BlockingWrite { .. }
            | TaskTerminator::BlockingRead { .. }
            | TaskTerminator::BlockingReadDir { .. }
            | TaskTerminator::BlockingExists { .. }
            | TaskTerminator::BlockingNet { .. }
            | TaskTerminator::PgQuery { .. }
            | TaskTerminator::ScopeDrain { .. } => {
                if let TaskTerminator::Await { task, dst, .. } = block.terminator {
                    if state.must & bit(task) == 0 {
                        return Err(invalid(
                            "Await reads a Task that is not definitely initialized",
                        ));
                    }
                    if state.may & bit(dst) != 0 {
                        return Err(invalid(
                            "Await overwrites a possibly initialized Result destination",
                        ));
                    }
                }
                if let TaskTerminator::Timer { millis, dst, .. } = block.terminator {
                    if state.must & bit(millis) == 0 {
                        return Err(invalid(
                            "Timer reads milliseconds that are not definitely initialized",
                        ));
                    }
                    if state.may & bit(dst) != 0 {
                        return Err(invalid(
                            "Timer overwrites a possibly initialized Result destination",
                        ));
                    }
                }
                if matches!(block.terminator, TaskTerminator::ScopeDrain { .. })
                    && state.may & masks.borrowed != 0
                {
                    return Err(invalid("borrowed value cannot cross ScopeDrain boundary"));
                }
                if let TaskTerminator::PgQuery {
                    client,
                    sql,
                    params,
                    typed,
                    dst,
                    ..
                } = block.terminator
                {
                    let required = bit(client)
                        | bit(sql)
                        | bit(params)
                        | typed.map_or(0, |(a, b)| bit(a) | bit(b));
                    if state.must & required != required || state.may & bit(dst) != 0 {
                        return Err(invalid(
                            "PgQuery reads an uninitialized operand or overwrites a live result",
                        ));
                    }
                }
                if let TaskTerminator::BlockingNet { inputs, dst, .. } = block.terminator {
                    let required = inputs
                        .iter()
                        .flatten()
                        .fold(0, |mask, slot| mask | bit(*slot));
                    if state.must & required != required {
                        return Err(invalid("BlockingNet reads an uninitialized input"));
                    }
                    if state.may & bit(dst) != 0 {
                        return Err(invalid("BlockingNet overwrites an initialized result"));
                    }
                }
                if let TaskTerminator::BlockingWrite {
                    path, content, dst, ..
                } = block.terminator
                {
                    if state.must & (bit(path) | bit(content)) != bit(path) | bit(content) {
                        return Err(invalid("BlockingWrite reads an uninitialized source"));
                    }
                    if state.may & bit(dst) != 0 {
                        return Err(invalid("BlockingWrite overwrites an initialized Result"));
                    }
                }
                if let TaskTerminator::BlockingRead { path, dst, .. }
                | TaskTerminator::BlockingReadDir { path, dst, .. } = block.terminator
                {
                    if state.must & bit(path) == 0 {
                        return Err(invalid("BlockingRead reads an uninitialized source"));
                    }
                    if state.may & bit(dst) != 0 {
                        return Err(invalid("BlockingRead overwrites an initialized Result"));
                    }
                }
                if let TaskTerminator::BlockingExists { path, dst, .. } = block.terminator {
                    if state.must & bit(path) == 0 {
                        return Err(invalid("BlockingExists reads an uninitialized source"));
                    }
                    if state.may & bit(dst) != 0 {
                        return Err(invalid("BlockingExists overwrites an initialized bool"));
                    }
                }
                let timer_argument = match block.terminator {
                    TaskTerminator::PgQuery {
                        client,
                        sql,
                        params,
                        typed,
                        ..
                    } => {
                        bit(client)
                            | bit(sql)
                            | bit(params)
                            | typed.map_or(0, |(a, b)| bit(a) | bit(b))
                    }
                    TaskTerminator::BlockingNet { inputs, .. } => inputs
                        .iter()
                        .flatten()
                        .fold(0, |mask, slot| mask | bit(*slot)),
                    TaskTerminator::Timer { millis, .. } => bit(millis),
                    TaskTerminator::BlockingWrite { path, content, .. } => bit(path) | bit(content),
                    TaskTerminator::BlockingRead { path, .. }
                    | TaskTerminator::BlockingReadDir { path, .. }
                    | TaskTerminator::BlockingExists { path, .. } => bit(path),
                    _ => 0,
                };
                let saved =
                    (before_terminator | timer_argument | if hosted { masks.owned } else { 0 })
                        & state.may;
                if saved & masks.borrowed != 0 {
                    return Err(invalid("borrowed value cannot cross suspension"));
                }
                if state.may & masks.owned & !saved != 0 {
                    return Err(invalid(
                        "dead owned slot must be explicitly dropped before suspension",
                    ));
                }
                frame |= saved;
                if matches!(block.terminator, TaskTerminator::ScopeDrain { .. }) {
                    // New boundary: slots(saved) scans 64 bits, then the plan
                    // appends one descriptor. Legacy suspension cost is unchanged.
                    budget.spend_many(65)?;
                }
                suspensions.push(TaskSuspensionLive {
                    state: StateId(id),
                    slots: slots(saved),
                });
            }
            _ => {}
        }
    }
    Ok(TaskFunctionFrame {
        function: function.id,
        hosted,
        exit_bridge: masks.exit_bridge,
        scope_task_mask: masks.tasks,
        scopes: scopes.descriptors,
        scope_exits: TaskScopeExitPlan::default(),
        slots: slots(frame),
        cooperative_slots: slots(frame | cooperative),
        suspensions,
        indirect_calls: Vec::new(),
        callable_parameters: Vec::new(),
        finally: TaskFinallyPlan::default(),
    })
}

struct CallableFlow {
    calls: Vec<TaskIndirectCallPlan>,
    arguments: Vec<(usize, SlotId, u64)>,
}

fn callable_call_plan(
    function: &TaskFunction,
    program: &TaskProgram,
    ids: &HashMap<TaskFunctionId, usize>,
    seeds: &[u64; 64],
    admitted: bool,
    collect_arguments: bool,
    budget: &mut Budget,
) -> KuResult<CallableFlow> {
    let callable_slots: Vec<_> = function
        .slots
        .iter()
        .enumerate()
        .filter_map(|(index, slot)| {
            matches!(slot.ty, TaskSlotType::Callable { .. }).then_some(index)
        })
        .collect();
    if callable_slots.is_empty() {
        return Ok(CallableFlow {
            calls: Vec::new(),
            arguments: Vec::new(),
        });
    }
    budget.spend_many(function.slots.len())?;
    // Each cell is a subset of at most 64 verified program functions. The
    // work-list charges every visited op and merged cell to the shared budget.
    let mut inputs = vec![None::<[u64; 64]>; function.states.len()];
    inputs[function.entry.0] = Some(*seeds);
    let mut queued = vec![false; function.states.len()];
    queued[function.entry.0] = true;
    let mut pending = VecDeque::from([function.entry]);
    let transfer =
        |facts: &mut [u64; 64], operation: &TaskOp, budget: &mut Budget| -> KuResult<()> {
            match operation {
                TaskOp::InitCallable { dst, function } => facts[dst.0] = 1u64 << ids[function],
                TaskOp::CloneCallable { dst, src } => facts[dst.0] = facts[src.0],
                TaskOp::Move { dst, src }
                    if matches!(function.slots[src.0].ty, TaskSlotType::Callable { .. }) =>
                {
                    facts[dst.0] = facts[src.0];
                    facts[src.0] = 0;
                }
                TaskOp::Drop { slot } | TaskOp::DropIfInit { slot } => facts[slot.0] = 0,
                TaskOp::Start { arguments, .. } => {
                    budget.spend_many(arguments.len())?;
                    for slot in arguments {
                        if matches!(function.slots[slot.0].ty, TaskSlotType::Callable { .. }) {
                            facts[slot.0] = 0;
                        }
                    }
                }
                _ => {}
            }
            Ok(())
        };
    while let Some(id) = pending.pop_front() {
        budget.spend()?;
        queued[id.0] = false;
        let mut output = inputs[id.0].expect("queued callable state");
        for operation in &function.states[id.0].operations {
            budget.spend()?;
            transfer(&mut output, operation, budget)?;
        }
        for target in successors(&function.states[id.0].terminator)
            .into_iter()
            .flatten()
        {
            budget.spend_many(callable_slots.len())?;
            let merged = if let Some(mut old) = inputs[target.0] {
                for &slot in &callable_slots {
                    old[slot] |= output[slot];
                }
                old
            } else {
                output
            };
            if inputs[target.0] != Some(merged) {
                inputs[target.0] = Some(merged);
                if !queued[target.0] {
                    queued[target.0] = true;
                    pending.push_back(target);
                }
            }
        }
    }
    let mut calls = Vec::new();
    let mut arguments = Vec::new();
    for (state_id, state) in function.states.iter().enumerate() {
        budget.spend()?;
        let reachable = admitted && inputs[state_id].is_some();
        let mut facts = inputs[state_id].unwrap_or([0; 64]);
        for (operation_id, operation) in state.operations.iter().enumerate() {
            budget.spend()?;
            if collect_arguments && reachable {
                if let TaskOp::Start {
                    function: target,
                    arguments: values,
                    ..
                } = operation
                {
                    let target = ids[target];
                    for (&argument, &parameter) in
                        values.iter().zip(&program.functions[target].parameters)
                    {
                        budget.spend()?;
                        if matches!(function.slots[argument.0].ty, TaskSlotType::Callable { .. }) {
                            arguments.push((target, parameter, facts[argument.0]));
                        }
                    }
                }
            }
            if let TaskOp::StartIndirect { callee, .. } = operation {
                let targets = if reachable { facts[callee.0] } else { 0 };
                if reachable && targets == 0 {
                    return Err(invalid("indirect Start has no reaching callable identity"));
                }
                let mut values = Vec::new();
                for (index, target) in program.functions.iter().enumerate() {
                    budget.spend()?;
                    if targets & (1u64 << index) != 0 {
                        if !callable_matches(&function.slots[callee.0], target, budget)? {
                            return Err(invalid(
                                "indirect Start reaches a mismatched callable signature",
                            ));
                        }
                        values.push(target.id);
                    }
                }
                calls.push(TaskIndirectCallPlan {
                    state: StateId(state_id),
                    operation: operation_id,
                    targets: values,
                });
            }
            transfer(&mut facts, operation, budget)?;
        }
    }
    Ok(CallableFlow { calls, arguments })
}

fn plan_callable_parameters(
    program: &TaskProgram,
    ids: &HashMap<TaskFunctionId, usize>,
    frames: &mut [TaskFunctionFrame],
    budget: &mut Budget,
) -> KuResult<()> {
    let has_parameters = program.functions.iter().any(|function| {
        function
            .parameters
            .iter()
            .any(|slot| matches!(function.slots[slot.0].ty, TaskSlotType::Callable { .. }))
    });
    if !has_parameters {
        for (function, frame) in program.functions.iter().zip(frames) {
            if function
                .slots
                .iter()
                .any(|slot| matches!(slot.ty, TaskSlotType::Callable { .. }))
            {
                frame.indirect_calls =
                    callable_call_plan(function, program, ids, &[0; 64], true, false, budget)?
                        .calls;
            }
        }
        return Ok(());
    }
    let mut parameters = Vec::with_capacity(program.functions.len());
    for function in &program.functions {
        let mut callable = Vec::new();
        for &slot in &function.parameters {
            budget.spend()?;
            if matches!(function.slots[slot.0].ty, TaskSlotType::Callable { .. }) {
                callable.push(slot);
            }
        }
        parameters.push(callable);
    }
    budget.spend_many(
        program
            .functions
            .len()
            .checked_mul(64)
            .ok_or_else(|| invalid("callable summary work overflow"))?,
    )?;
    // Every summary cell only gains bits from an actual admitted Start site.
    // There are at most 64 functions * 64 slots * 64 identities. Each work-list
    // visit, local fixed-point cell and propagation is charged to the existing
    // shared analysis budget; no recursion or signature-universe fallback.
    let mut seeds = vec![[0u64; 64]; program.functions.len()];
    let mut queued = vec![false; program.functions.len()];
    let mut pending = VecDeque::new();
    for (index, slots) in parameters.iter().enumerate() {
        if slots.is_empty() {
            pending.push_back(index);
            queued[index] = true;
        }
    }
    while let Some(index) = pending.pop_front() {
        budget.spend()?;
        queued[index] = false;
        budget.spend_many(parameters[index].len())?;
        if parameters[index]
            .iter()
            .any(|slot| seeds[index][slot.0] == 0)
        {
            continue;
        }
        let flow = callable_call_plan(
            &program.functions[index],
            program,
            ids,
            &seeds[index],
            true,
            true,
            budget,
        )?;
        for (target, slot, identities) in flow.arguments {
            budget.spend()?;
            let combined = seeds[target][slot.0] | identities;
            if combined != seeds[target][slot.0] {
                seeds[target][slot.0] = combined;
                if !queued[target] {
                    queued[target] = true;
                    pending.push_back(target);
                }
            }
        }
    }
    for (index, (function, frame)) in program.functions.iter().zip(frames).enumerate() {
        budget.spend_many(parameters[index].len())?;
        let admitted = parameters[index]
            .iter()
            .all(|slot| seeds[index][slot.0] != 0);
        frame.indirect_calls = callable_call_plan(
            function,
            program,
            ids,
            &seeds[index],
            admitted,
            false,
            budget,
        )?
        .calls;
        for &slot in &parameters[index] {
            let mut targets = Vec::new();
            for (target, function) in program.functions.iter().enumerate() {
                budget.spend()?;
                if seeds[index][slot.0] & (1u64 << target) != 0 {
                    targets.push(function.id);
                }
            }
            frame
                .callable_parameters
                .push(TaskCallableParameterPlan { slot, targets });
        }
    }
    Ok(())
}

fn validate_start_graph(
    program: &TaskProgram,
    functions: &HashMap<TaskFunctionId, usize>,
    plans: &[TaskFunctionFrame],
    budget: &mut Budget,
) -> KuResult<()> {
    // A bounded adjacency graph, not recursive specialization or source calls.
    // Repeated call sites count as repeated edges in both directions.
    let mut edges = vec![Vec::new(); program.functions.len()];
    let mut incoming = vec![0usize; program.functions.len()];
    for (index, function) in program.functions.iter().enumerate() {
        if plans[index]
            .callable_parameters
            .iter()
            .any(|parameter| parameter.targets.is_empty())
        {
            continue;
        }
        for state in &function.states {
            budget.spend()?;
            for operation in &state.operations {
                budget.spend()?;
                if let TaskOp::Start { function, .. } = operation {
                    let &target = functions
                        .get(function)
                        .ok_or_else(|| invalid("Start references an unknown function"))?;
                    edges[index].push(target);
                    incoming[target] += 1;
                }
            }
        }
        for call in &plans[index].indirect_calls {
            for target in &call.targets {
                budget.spend()?;
                let target = functions[target];
                edges[index].push(target);
                incoming[target] += 1;
            }
        }
    }
    let mut ready: VecDeque<_> = incoming
        .iter()
        .enumerate()
        .filter_map(|(index, count)| (*count == 0).then_some(index))
        .collect();
    let mut visited = 0;
    while let Some(index) = ready.pop_front() {
        budget.spend()?;
        visited += 1;
        for &target in &edges[index] {
            budget.spend()?;
            incoming[target] -= 1;
            if incoming[target] == 0 {
                ready.push_back(target);
            }
        }
    }
    if visited != program.functions.len() {
        return Err(invalid("recursive Start graph is not supported"));
    }
    Ok(())
}

/// Validate types, cancellation regions, cooperative progress and fixed-point
/// ownership before deciding which values actually need persistent frame slots.
fn finally_plan(
    function: &TaskFunction,
    normal: &[bool],
    enabled: bool,
    budget: &mut Budget,
) -> KuResult<TaskFinallyPlan> {
    if !enabled {
        return Ok(TaskFinallyPlan::default());
    }
    let count = function.states.len();
    budget.spend_many(
        count
            .checked_mul(5)
            .ok_or_else(|| invalid("finally analysis overflow"))?,
    )?;
    let mut entries = vec![false; count];
    for state in &function.states {
        for op in &state.operations {
            budget.spend()?;
            if let TaskOp::FinallyEnter { cleanup } = op {
                if std::mem::replace(&mut entries[cleanup.0], true) {
                    return Err(invalid("duplicate finally cleanup declaration"));
                }
            }
        }
    }
    let mut inputs: Vec<Option<Vec<StateId>>> = vec![None; count];
    let mut regions: Vec<Option<StateId>> = vec![None; count];
    let mut unwind_inputs = vec![false; count];
    if !entries.iter().any(|entry| *entry) {
        return Err(invalid("finally unwind requires a cleanup declaration"));
    }
    let mut pending = VecDeque::from([(function.entry, Vec::new(), None, false)]);
    while let Some((id, incoming, region, mut unwind)) = pending.pop_front() {
        budget.spend_many(incoming.len() + 1)?;
        if let Some(existing) = &inputs[id.0] {
            if existing != &incoming || regions[id.0] != region || unwind_inputs[id.0] != unwind {
                return Err(invalid("finally join has different active cleanup chains"));
            }
            continue;
        }
        inputs[id.0] = Some(incoming.clone());
        regions[id.0] = region;
        unwind_inputs[id.0] = unwind;
        if normal[id.0] != region.is_none() {
            return Err(invalid("finally cleanup cannot reenter normal execution"));
        }
        let mut stack = incoming;
        let state = &function.states[id.0];
        for operation in &state.operations {
            budget.spend()?;
            match operation {
                TaskOp::FinallyEnter { cleanup } => {
                    if region.is_some()
                        || stack.contains(cleanup)
                        || state.operations.len() != 1
                        || !matches!(state.terminator, TaskTerminator::Jump { .. })
                    {
                        return Err(invalid(
                            "finally Enter requires a dedicated normal Jump state",
                        ));
                    }
                    pending.push_back((*cleanup, stack.clone(), Some(*cleanup), false));
                    stack.push(*cleanup);
                }
                TaskOp::FinallyLeave { cleanup } => {
                    if state.operations.len() != 1
                        || !matches!(state.terminator, TaskTerminator::Jump { .. })
                        || stack.pop() != Some(*cleanup)
                    {
                        return Err(invalid("finally Leave must close the innermost cleanup"));
                    }
                }
                TaskOp::FinallyUnwindBegin | TaskOp::FinallyUnwindEnd if region.is_some() => {
                    return Err(invalid("protected finally cannot enter an ordinary unwind"))
                }
                TaskOp::FinallyUnwindBegin => {
                    if unwind {
                        return Err(invalid("nested finally unwind Begin"));
                    }
                    unwind = true;
                }
                TaskOp::FinallyUnwindEnd => {
                    if !unwind {
                        return Err(invalid("finally unwind End has no Begin"));
                    }
                    unwind = false;
                }
                _ => {}
            }
        }
        let normal_next = match state.terminator {
            TaskTerminator::Suspend { resume, cleanup } => {
                if stack.last().is_some_and(|target| *target != cleanup)
                    || (stack.is_empty() && entries[cleanup.0])
                {
                    return Err(invalid("suspension bypasses its active finally cleanup"));
                }
                pending.push_back((
                    cleanup,
                    stack[..stack.len().saturating_sub(1)].to_vec(),
                    Some(cleanup),
                    false,
                ));
                [Some(resume), None]
            }
            TaskTerminator::Await { ready, cleanup, .. }
            | TaskTerminator::Timer { ready, cleanup, .. }
            | TaskTerminator::BlockingWrite { ready, cleanup, .. }
            | TaskTerminator::BlockingRead { ready, cleanup, .. }
            | TaskTerminator::BlockingReadDir { ready, cleanup, .. }
            | TaskTerminator::BlockingExists { ready, cleanup, .. }
            | TaskTerminator::BlockingNet { ready, cleanup, .. }
            | TaskTerminator::PgQuery { ready, cleanup, .. }
            | TaskTerminator::ScopeDrain { ready, cleanup, .. } => {
                if stack.last().is_some_and(|target| *target != cleanup)
                    || (stack.is_empty() && entries[cleanup.0])
                {
                    return Err(invalid("suspension bypasses its active finally cleanup"));
                }
                pending.push_back((
                    cleanup,
                    stack[..stack.len().saturating_sub(1)].to_vec(),
                    Some(cleanup),
                    false,
                ));
                [Some(ready), None]
            }
            TaskTerminator::Complete { .. }
            | TaskTerminator::Exit { .. }
            | TaskTerminator::Terminate
                if !stack.is_empty() =>
            {
                return Err(invalid("exit bypasses an active finally body"))
            }
            ref term => successors(term),
        };
        for target in normal_next.into_iter().flatten() {
            let next_region = if !normal[target.0] && entries[target.0] {
                Some(target)
            } else {
                region
            };
            pending.push_back((
                target,
                stack.clone(),
                next_region,
                if next_region.is_some() { false } else { unwind },
            ));
        }
    }
    let mut state_cleanup = Vec::with_capacity(count);
    let mut region_slots = vec![0u64; count];
    for (id, input) in inputs.iter().enumerate() {
        budget.spend()?;
        state_cleanup.push(input.as_ref().and_then(|stack| stack.last().copied()));
        if let Some(region) = regions[id] {
            for operation in &function.states[id].operations {
                budget.spend()?;
                if let Some(slot) = operation_destination(operation) {
                    if !matches!(&function.slots[slot.0].ty, TaskSlotType::Value { ty, .. } if copy_type(ty))
                    {
                        region_slots[region.0] |= bit(slot);
                    }
                }
            }
            if let TaskTerminator::TryResult {
                ok_value,
                err_result,
                ..
            } = function.states[id].terminator
            {
                for slot in [ok_value, err_result] {
                    budget.spend()?;
                    if !matches!(&function.slots[slot.0].ty, TaskSlotType::Value { ty, .. } if copy_type(ty))
                    {
                        region_slots[region.0] |= bit(slot);
                    }
                }
            }
        }
    }
    Ok(TaskFinallyPlan {
        state_cleanup,
        regions,
        region_slots,
    })
}

pub fn verify_and_plan(program: &TaskProgram, limits: TaskLimits) -> KuResult<TaskFramePlan> {
    verify_and_plan_with_layouts(
        program,
        limits,
        &super::IrLayoutTable {
            structs: Vec::new(),
            enums: Vec::new(),
        },
    )
}

pub(crate) fn verify_and_plan_with_layouts(
    program: &TaskProgram,
    limits: TaskLimits,
    layouts: &super::IrLayoutTable,
) -> KuResult<TaskFramePlan> {
    if layouts.enums.len() > limits.max_functions
        || layouts.enums.iter().any(|layout| {
            !enum_variant_layout_supported(layout)
                || layout
                    .variants
                    .iter()
                    .enumerate()
                    .any(|(index, variant)| variant.tag != index || i32::try_from(index).is_err())
        })
    {
        return Err(invalid("unsupported or over-budget Task enum layout"));
    }
    if layouts.structs.len() > limits.max_functions
        || layouts
            .structs
            .iter()
            .any(|layout| !record_layout_supported(layouts, &layout.name))
    {
        return Err(invalid("unsupported or over-budget Task record layout"));
    }
    preflight(program, limits, layouts)?;
    let mut budget = Budget {
        remaining: limits.max_analysis_work,
    };
    let mut ids = HashMap::new();
    for (index, function) in program.functions.iter().enumerate() {
        budget.spend()?;
        if ids.insert(function.id, index).is_some() {
            return Err(invalid("duplicate function id"));
        }
    }
    let masks: Vec<_> = program
        .functions
        .iter()
        .map(|function| validate_shape(function, program, &ids, &mut budget, layouts))
        .collect::<KuResult<_>>()?;
    let mut functions = Vec::new();
    for (function, masks) in program.functions.iter().zip(masks) {
        let normal = validate_regions_and_progress(
            function,
            masks.scope_count != 0,
            masks.has_finally,
            &mut budget,
        )?;
        let finally = finally_plan(function, &normal, masks.has_finally, &mut budget)?;
        let scopes = validate_scope_layout(
            function,
            masks.scope_count,
            &normal,
            masks.has_scope_exit,
            &mut budget,
        )?;
        let scope_exits = validate_scope_exits(function, masks, &normal, &scopes, &mut budget)?;
        let inputs = initialized_states(function, masks, &scopes, &finally, &mut budget)?;
        let live = live_states(function, masks.tasks, &scopes, &finally, &mut budget)?;
        let mut frame = validate_ownership_and_plan(
            function,
            masks,
            &inputs,
            &live,
            scopes,
            &finally,
            &mut budget,
        )?;
        frame.finally = finally;
        frame.scope_exits = scope_exits;
        functions.push(frame);
    }
    plan_callable_parameters(program, &ids, &mut functions, &mut budget)?;
    validate_start_graph(program, &ids, &functions, &mut budget)?;
    Ok(TaskFramePlan { functions })
}

/// Source logical temporaries are not the physical64-slot runtime ABI. This
/// compiler-only bound precedes the unchanged raw Task IR verifier.
pub(crate) const MAX_SOURCE_LOGICAL_SLOTS: usize = 512;

fn source_op_slots(operation: &mut TaskOp, visit: &mut impl FnMut(&mut SlotId)) {
    match operation {
        TaskOp::Collection {
            dst, source, other, ..
        } => {
            visit(dst);
            if let Some(source) = source {
                visit(source);
            }
            if let Some(other) = other {
                visit(other);
            }
        }
        TaskOp::Init { dst, .. } | TaskOp::InitCallable { dst, .. } => visit(dst),
        TaskOp::ArrayStore {
            array,
            index,
            value,
        } => {
            visit(array);
            visit(index);
            visit(value);
        }
        TaskOp::TextSpan {
            dst,
            source,
            left,
            right,
            ..
        } => {
            for slot in [dst, source, left, right] {
                visit(slot);
            }
        }
        TaskOp::StringContainsStep {
            dst,
            haystack,
            needle,
            offset,
            matched,
        } => {
            for slot in [dst, haystack, needle, offset, matched] {
                visit(slot);
            }
        }
        TaskOp::CloneCallable { dst, src }
        | TaskOp::ArrayClone { dst, src }
        | TaskOp::ArrayLen { dst, src }
        | TaskOp::StringLen { dst, src, .. }
        | TaskOp::StringClone { dst, src }
        | TaskOp::PrimitiveString { dst, src }
        | TaskOp::Copy { dst, src }
        | TaskOp::Move { dst, src }
        | TaskOp::EnumStringMove { dst, src, .. }
        | TaskOp::Unary { dst, src, .. }
        | TaskOp::WrapOk { dst, src }
        | TaskOp::WrapError { dst, src }
        | TaskOp::ErrorField { dst, src, .. }
        | TaskOp::RecordField { dst, src, .. }
        | TaskOp::MakeError { dst, message: src } => {
            visit(dst);
            visit(src);
        }
        TaskOp::ArrayMake { dst, elements }
        | TaskOp::RecordMake { dst, elements }
        | TaskOp::Start {
            dst,
            arguments: elements,
            ..
        } => {
            visit(dst);
            for slot in elements {
                visit(slot);
            }
        }
        TaskOp::StartIndirect {
            dst,
            callee,
            arguments,
        } => {
            visit(dst);
            visit(callee);
            for slot in arguments {
                visit(slot);
            }
        }
        TaskOp::Bytes {
            dst, src, index, ..
        } => {
            visit(dst);
            visit(src);
            if let Some(slot) = index {
                visit(slot);
            }
        }
        TaskOp::Binary {
            dst, left, right, ..
        }
        | TaskOp::StringConcat { dst, left, right }
        | TaskOp::ArrayRead {
            dst,
            array: left,
            index: right,
        }
        | TaskOp::ArrayTryGet {
            dst,
            array: left,
            index: right,
        }
        | TaskOp::ArrayTake {
            dst,
            array: left,
            index: right,
        }
        | TaskOp::HttpMapGet {
            dst,
            request: left,
            key: right,
            ..
        } => {
            visit(dst);
            visit(left);
            visit(right);
        }
        TaskOp::JsonEncodeObject { dst, fields } | TaskOp::JsonObject { dst, fields } => {
            visit(dst);
            for (_, slot) in fields {
                visit(slot);
            }
        }
        TaskOp::SyncCall { dst, arguments, .. } => {
            visit(dst);
            for argument in arguments {
                visit(argument);
            }
        }
        TaskOp::JsonDecode { dst, text } => {
            visit(dst);
            visit(text);
        }
        TaskOp::JsonValue {
            dst,
            source,
            key,
            operation,
        } => {
            if let TaskJsonOperation::GetOr(fallback) = operation {
                visit(fallback);
            }
            visit(dst);
            visit(source);
            if let Some(key) = key {
                visit(key);
            }
        }
        TaskOp::PgResult {
            dst,
            source,
            row,
            col,
            ..
        } => {
            visit(dst);
            visit(source);
            if let Some(slot) = row {
                visit(slot);
            }
            if let Some(slot) = col {
                visit(slot);
            }
        }
        TaskOp::HttpHeaderSet {
            response,
            key,
            value,
        } => {
            visit(response);
            visit(key);
            visit(value);
        }
        TaskOp::HttpResponse {
            dst, body, status, ..
        } => {
            visit(dst);
            if let Some(slot) = body {
                visit(slot);
            }
            if let Some(slot) = status {
                visit(slot);
            }
        }
        TaskOp::Read { slot }
        | TaskOp::CheckForLimit { slot }
        | TaskOp::Drop { slot }
        | TaskOp::DropIfInit { slot }
        | TaskOp::Print { value: slot, .. } => visit(slot),
        TaskOp::ScopeEnter { tasks, .. } => {
            for slot in tasks {
                visit(slot);
            }
        }
        TaskOp::FinallyEnter { .. }
        | TaskOp::FinallyLeave { .. }
        | TaskOp::FinallyUnwindBegin
        | TaskOp::FinallyUnwindEnd
        | TaskOp::ScopeExitBegin { .. }
        | TaskOp::ScopeExitEnd { .. } => {}
    }
}

fn source_term_slots(term: &mut TaskTerminator, visit: &mut impl FnMut(&mut SlotId)) {
    match term {
        TaskTerminator::Branch { condition, .. } => visit(condition),
        TaskTerminator::Await { task, dst, .. } => {
            visit(task);
            visit(dst);
        }
        TaskTerminator::Timer { millis, dst, .. } => {
            visit(millis);
            visit(dst);
        }
        TaskTerminator::BlockingWrite {
            path, content, dst, ..
        } => {
            visit(path);
            visit(content);
            visit(dst);
        }
        TaskTerminator::BlockingRead { path, dst, .. }
        | TaskTerminator::BlockingReadDir { path, dst, .. }
        | TaskTerminator::BlockingExists { path, dst, .. } => {
            visit(path);
            visit(dst);
        }
        TaskTerminator::PgQuery {
            client,
            sql,
            params,
            typed,
            dst,
            ..
        } => {
            visit(client);
            visit(sql);
            visit(params);
            if let Some((a, b)) = typed {
                visit(a);
                visit(b);
            }
            visit(dst);
        }
        TaskTerminator::BlockingNet { inputs, dst, .. } => {
            for slot in inputs.iter_mut().flatten() {
                visit(slot);
            }
            visit(dst);
        }
        TaskTerminator::TryResult {
            src,
            ok_value,
            err_result,
            ..
        } => {
            visit(src);
            visit(ok_value);
            visit(err_result);
        }
        TaskTerminator::Complete { value } | TaskTerminator::Exit { value } => visit(value),
        TaskTerminator::ScopeDrain { .. }
        | TaskTerminator::Jump { .. }
        | TaskTerminator::Suspend { .. }
        | TaskTerminator::Terminate => {}
    }
}

/// Reuse only Copy temporaries from checked source lowering. Owners, parameters,
/// named bindings, borrowed values and every terminator-defined slot remain
/// distinct. No value operation, drop, Task or suspension is removed. The
/// ordinary64-bit verifier runs over the final graph, not an enlarged ABI.
pub(crate) fn compact_source_scalar_slots(
    function: &mut TaskFunction,
    stable: &[bool],
    spend: &mut impl FnMut(usize) -> KuResult<()>,
) -> KuResult<()> {
    let count = function.slots.len();
    if count <= TaskLimits::default().max_slots {
        return Ok(());
    }
    if count > MAX_SOURCE_LOGICAL_SLOTS || stable.len() != count {
        return Err(invalid("source logical slot/provenance limit exceeded"));
    }
    spend(count)?;
    let mut candidate: Vec<bool> = function
        .slots
        .iter()
        .zip(stable)
        .map(|(slot, stable)| {
            !stable && matches!(&slot.ty,TaskSlotType::Value {ty,borrowed:false} if copy_type(ty))
        })
        .collect();
    for slot in &function.parameters {
        candidate[slot.0] = false;
    }
    // Finally has implicit edges at every dispatch boundary. Until those edges
    // have an independently verified logical-slot plan, keep its old limit.
    if function
        .states
        .iter()
        .flat_map(|state| &state.operations)
        .any(|op| {
            matches!(
                op,
                TaskOp::FinallyEnter { .. }
                    | TaskOp::FinallyLeave { .. }
                    | TaskOp::FinallyUnwindBegin
                    | TaskOp::FinallyUnwindEnd
            )
        })
    {
        return Err(invalid(
            "more than64 physical Task slots; Copy temporary reuse across finally is not enabled",
        ));
    }
    for state in &function.states {
        for op in &state.operations {
            if let TaskOp::Drop { slot } | TaskOp::DropIfInit { slot } = op {
                candidate[slot.0] = false;
            }
        }
        match state.terminator {
            TaskTerminator::Await { dst, .. }
            | TaskTerminator::Timer { dst, .. }
            | TaskTerminator::BlockingRead { dst, .. }
            | TaskTerminator::BlockingReadDir { dst, .. }
            | TaskTerminator::BlockingExists { dst, .. }
            | TaskTerminator::BlockingWrite { dst, .. }
            | TaskTerminator::BlockingNet { dst, .. }
            | TaskTerminator::PgQuery { dst, .. } => candidate[dst.0] = false,
            TaskTerminator::TryResult {
                ok_value,
                err_result,
                ..
            } => {
                candidate[ok_value.0] = false;
                candidate[err_result.0] = false;
            }
            _ => {}
        }
    }
    let words = count.div_ceil(64);
    spend(count * words + function.states.len() * words)?;
    let mut operations = Vec::with_capacity(function.states.len());
    let mut terms = Vec::with_capacity(function.states.len());
    for state in &function.states {
        let mut uses = Vec::with_capacity(state.operations.len());
        for op in &state.operations {
            let mut all = Vec::new();
            let mut copy = op.clone();
            source_op_slots(&mut copy, &mut |slot| all.push(slot.0));
            spend(all.len() + words)?;
            if all.iter().any(|&slot| slot >= count) {
                return Err(invalid("unknown source logical slot"));
            }
            uses.push((operation_destination(op).map(|slot| slot.0), all));
        }
        let mut all = Vec::new();
        let mut copy = state.terminator.clone();
        source_term_slots(&mut copy, &mut |slot| all.push(slot.0));
        spend(all.len() + words)?;
        if all.iter().any(|&slot| slot >= count) {
            return Err(invalid("unknown source logical terminator slot"));
        }
        operations.push(uses);
        terms.push(all);
    }
    let set = |bits: &mut [u64], slot: usize| bits[slot / 64] |= 1u64 << (slot % 64);
    let mut live_in = vec![vec![0u64; words]; function.states.len()];
    let mut live_out = live_in.clone();
    loop {
        let mut changed = false;
        for (index, state) in function.states.iter().enumerate().rev() {
            spend(words)?;
            let mut live = vec![0u64; words];
            for next in successors(&state.terminator).into_iter().flatten() {
                if next.0 >= function.states.len() {
                    return Err(invalid("unknown source logical successor"));
                }
                spend(words)?;
                for (word, input) in live.iter_mut().zip(&live_in[next.0]) {
                    *word |= input;
                }
            }
            live_out[index] = live.clone();
            for &slot in &terms[index] {
                if candidate[slot] {
                    set(&mut live, slot);
                }
            }
            for (destination, all) in operations[index].iter().rev() {
                spend(words + all.len())?;
                if let Some(dst) = destination.filter(|&dst| candidate[dst]) {
                    live[dst / 64] &= !(1u64 << (dst % 64));
                }
                for &slot in all {
                    if Some(slot) != *destination && candidate[slot] {
                        set(&mut live, slot);
                    }
                }
            }
            changed |= live != live_in[index];
            live_in[index] = live;
        }
        if !changed {
            break;
        }
    }
    let mut edges = vec![vec![0u64; words]; count];
    let mut connect = |a: usize, b: usize| {
        if a != b && candidate[a] && candidate[b] {
            set(&mut edges[a], b);
            set(&mut edges[b], a);
        }
    };
    for (index, _) in function.states.iter().enumerate() {
        let mut live = live_out[index].clone();
        for &slot in &terms[index] {
            if candidate[slot] {
                set(&mut live, slot);
            }
        }
        for (destination, all) in operations[index].iter().rev() {
            spend(words + all.len() * all.len())?;
            // The raw IR requires distinct destinations and sources even when
            // a source dies at this instruction. Preserve that stronger rule.
            for &a in all {
                for &b in all {
                    connect(a, b);
                }
            }
            if let Some(dst) = destination.filter(|&dst| candidate[dst]) {
                for (word, bits) in live.iter().enumerate() {
                    let mut pending = *bits;
                    while pending != 0 {
                        let b = word * 64 + pending.trailing_zeros() as usize;
                        connect(dst, b);
                        pending &= pending - 1;
                    }
                }
                live[dst / 64] &= !(1u64 << (dst % 64));
            }
            for &slot in all {
                if Some(slot) != *destination && candidate[slot] {
                    set(&mut live, slot);
                }
            }
        }
    }
    let mut mapping = vec![usize::MAX; count];
    let mut physical = Vec::new();
    for (index, slot) in function.slots.iter().enumerate() {
        if !candidate[index] {
            mapping[index] = physical.len();
            physical.push(slot.clone());
        }
    }
    let first_temporary = physical.len();
    let mut order: Vec<usize> = (0..count).filter(|&slot| candidate[slot]).collect();
    order.sort_by_key(|&slot| {
        (
            std::cmp::Reverse(edges[slot].iter().map(|w| w.count_ones()).sum::<u32>()),
            slot,
        )
    });
    for slot in order {
        spend(count)?;
        let mut selected = None;
        for (target, physical_slot) in physical.iter().enumerate().skip(first_temporary) {
            spend(count)?;
            if physical_slot.ty != function.slots[slot].ty {
                continue;
            }
            if !(0..count).any(|other| {
                mapping[other] == target && edges[slot][other / 64] & (1u64 << (other % 64)) != 0
            }) {
                selected = Some(target);
                break;
            }
        }
        mapping[slot] = selected.unwrap_or_else(|| {
            physical.push(function.slots[slot].clone());
            physical.len() - 1
        });
    }
    if physical.len() > TaskLimits::default().max_slots {
        return Err(invalid(&format!(
            "more than64 physical Task slots after Copy temporary compaction (function={}, logical={}, physical={})",
            function.name, count, physical.len()
        )));
    }
    for slot in &mut function.parameters {
        slot.0 = mapping[slot.0];
    }
    for state in &mut function.states {
        for op in &mut state.operations {
            source_op_slots(op, &mut |slot| slot.0 = mapping[slot.0]);
        }
        source_term_slots(&mut state.terminator, &mut |slot| slot.0 = mapping[slot.0]);
    }
    function.slots = physical;
    Ok(())
}
