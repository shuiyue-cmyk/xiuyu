//! 锈语 (Xiuyu) 抽象语法树 (AST) 锁定契约。

use xiuyu_span::Span;

#[derive(Debug, Clone, PartialEq)]
pub struct Ident {
    pub name: String,
    pub span: Span,
}

impl Ident {
    pub fn new(name: impl Into<String>, span: Span) -> Self {
        Self {
            name: name.into(),
            span,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub items: Vec<Item>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Visibility {
    Private,
    Public,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GenericParam {
    pub name: Ident,
    pub bounds: Vec<Path>,
    pub is_lifetime: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    pub segments: Vec<PathSegment>,
    pub span: Span,
}

impl Path {
    pub fn simple(ident: Ident) -> Self {
        let span = ident.span;
        Self {
            segments: vec![PathSegment {
                ident,
                generics: Vec::new(),
            }],
            span,
        }
    }

    pub fn last_name(&self) -> Option<&str> {
        self.segments.last().map(|s| s.ident.name.as_str())
    }

    pub fn full_name(&self) -> String {
        self.segments
            .iter()
            .map(|s| s.ident.name.as_str())
            .collect::<Vec<_>>()
            .join("::")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PathSegment {
    pub ident: Ident,
    pub generics: Vec<TypeExpr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub vis: Visibility,
    pub kind: ItemKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemKind {
    Fn(FnItem),
    Struct(StructItem),
    Enum(EnumItem),
    Trait(TraitItem),
    Impl(ImplItem),
    TypeAlias(TypeAliasItem),
    Const(ConstItem),
    Mod(ModItem),
    Use(UseItem),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FnItem {
    pub name: Ident,
    pub is_async: bool,
    pub is_unsafe: bool,
    pub generics: Vec<GenericParam>,
    pub params: Vec<FnParam>,
    pub ret_ty: Option<TypeExpr>,
    pub body: Option<Block>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FnParam {
    SelfParam {
        is_ref: bool,
        is_mut: bool,
        span: Span,
    },
    Typed {
        name: Ident,
        is_mut: bool,
        ty: TypeExpr,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructItem {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub fields: Vec<StructField>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructField {
    pub vis: Visibility,
    pub name: Ident,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumItem {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub variants: Vec<EnumVariant>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumVariant {
    pub name: Ident,
    pub kind: VariantKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum VariantKind {
    Unit,
    Tuple(Vec<TypeExpr>),
    Struct(Vec<StructField>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TraitItem {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub methods: Vec<FnItem>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImplItem {
    pub generics: Vec<GenericParam>,
    pub trait_path: Option<Path>,
    pub target_ty: TypeExpr,
    pub methods: Vec<FnItem>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeAliasItem {
    pub name: Ident,
    pub generics: Vec<GenericParam>,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstItem {
    pub name: Ident,
    pub is_static: bool,
    pub is_mut: bool,
    pub ty: TypeExpr,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModItem {
    pub name: Ident,
    pub items: Option<Vec<Item>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UseItem {
    pub path: Path,
    pub alias: Option<Ident>,
    pub glob: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TypeExpr {
    pub kind: TypeKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TypeKind {
    Path(Path),
    Ref {
        lifetime: Option<String>,
        is_mut: bool,
        inner: Box<TypeExpr>,
    },
    Tuple(Vec<TypeExpr>),
    Array {
        elem: Box<TypeExpr>,
        len: usize,
    },
    Slice(Box<TypeExpr>),
    FnPtr {
        params: Vec<TypeExpr>,
        ret: Option<Box<TypeExpr>>,
    },
    Unit,
    SelfType,
    Infer,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StmtKind {
    Let {
        pattern: Pattern,
        is_mut: bool,
        ty: Option<TypeExpr>,
        init: Option<Expr>,
    },
    Expr {
        expr: Expr,
        has_semi: bool,
    },
    Item(Box<Item>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    IntLit(i128),
    FloatLit(f64),
    BoolLit(bool),
    CharLit(char),
    StringLit(String),
    Unit,
    Path(Path),
    SelfVal,

    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Assign {
        op: Option<BinOp>,
        target: Box<Expr>,
        value: Box<Expr>,
    },
    Cast {
        expr: Box<Expr>,
        ty: TypeExpr,
    },
    Ref {
        is_mut: bool,
        expr: Box<Expr>,
    },
    Deref(Box<Expr>),

    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    MethodCall {
        receiver: Box<Expr>,
        method: Ident,
        args: Vec<Expr>,
    },
    Field {
        receiver: Box<Expr>,
        field: Ident,
    },
    TupleIndex {
        receiver: Box<Expr>,
        index: usize,
    },
    Index {
        receiver: Box<Expr>,
        index: Box<Expr>,
    },

    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    ArrayRepeat {
        value: Box<Expr>,
        count: Box<Expr>,
    },
    StructLit {
        path: Path,
        fields: Vec<StructLitField>,
    },
    Range {
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
        inclusive: bool,
    },

    Block(Block),
    If {
        cond: Box<Expr>,
        then_block: Block,
        else_branch: Option<Box<Expr>>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Loop {
        body: Block,
    },
    While {
        cond: Box<Expr>,
        body: Block,
    },
    For {
        pattern: Pattern,
        iter: Box<Expr>,
        body: Block,
    },
    Return(Option<Box<Expr>>),
    Break(Option<Box<Expr>>),
    Continue,

    Closure {
        is_move: bool,
        params: Vec<(Ident, Option<TypeExpr>)>,
        ret_ty: Option<TypeExpr>,
        body: Box<Expr>,
    },
    MacroCall {
        name: Ident,
        args: Vec<Expr>,
    },
    Try(Box<Expr>),
    Await(Box<Expr>),
    Unsafe(Block),
}

#[derive(Debug, Clone, PartialEq)]
pub struct StructLitField {
    pub name: Ident,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub guard: Option<Expr>,
    pub body: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PatternKind {
    Wildcard,
    Ident {
        is_mut: bool,
        is_ref: bool,
        name: Ident,
    },
    IntLit(i128),
    BoolLit(bool),
    CharLit(char),
    StringLit(String),
    Tuple(Vec<Pattern>),
    Variant {
        path: Path,
        fields: Vec<Pattern>,
    },
    Struct {
        path: Path,
        fields: Vec<(Ident, Pattern)>,
        rest: bool,
    },
    Or(Vec<Pattern>),
    Range {
        start: Box<Pattern>,
        end: Box<Pattern>,
        inclusive: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}
