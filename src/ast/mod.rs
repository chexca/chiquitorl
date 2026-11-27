use crate::span::Span;

/// Declaración de importación (`importarl "ruta.cqt";`).
#[derive(Debug, Clone)]
pub struct ImportDecl {
    pub path: String,
    pub span: Span,
}

/// Programa completo de ChiquitoRL.
#[derive(Debug, Clone)]
pub struct Program {
    pub imports: Vec<ImportDecl>,
    pub externs: Vec<ExternDecl>,
    pub classes: Vec<ClassDecl>,
    pub functions: Vec<FuncDecl>,
}

/// Declaración FFI externa con ABI C (`externorl pecador nombre(params) -> Tipo;`).
#[derive(Debug, Clone)]
pub struct ExternDecl {
    pub name: String,
    pub name_span: Span,
    pub params: Vec<Param>,
    pub return_type: TypeExpr,
    pub span: Span,
}

/// Declaración de clase (`condemor Nombre [paparl Padre] { ... }`).
#[derive(Debug, Clone)]
pub struct ClassDecl {
    pub name: String,
    pub name_span: Span,
    pub parent: Option<(String, Span)>,
    pub fields: Vec<FieldDecl>,
    pub constructor: Option<ConstructorDecl>,
    pub methods: Vec<MethodDecl>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct FieldDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct ConstructorDecl {
    pub params: Vec<Param>,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct MethodDecl {
    pub name: String,
    pub name_span: Span,
    pub params: Vec<Param>,
    pub return_type: TypeExpr,
    pub body: Block,
    pub span: Span,
}

/// Declaración de función (`[exportarl] pecador nombre(params) -> Tipo { ... }`).
#[derive(Debug, Clone)]
pub struct FuncDecl {
    pub is_exported: bool,
    pub name: String,
    pub name_span: Span,
    pub params: Vec<Param>,
    pub return_type: TypeExpr,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

/// Tipos sintácticos y semánticos del lenguaje.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Enterorl,
    Decimarl,
    Textorl,
    Booleanorl,
    Nadarl,
    Lista(Box<Type>),
    Map(Box<Type>, Box<Type>),
    Class(String),
    /// Tipo interno para literales vacíos (`[]`, `maparl()`) antes de unificar.
    Unknown,
}

impl Type {
    pub fn display_name(&self) -> String {
        match self {
            Type::Enterorl => "enterorl".to_string(),
            Type::Decimarl => "decimarl".to_string(),
            Type::Textorl => "textorl".to_string(),
            Type::Booleanorl => "booleanorl".to_string(),
            Type::Nadarl => "nadarl".to_string(),
            Type::Lista(inner) => format!("[{}]", inner.display_name()),
            Type::Map(k, v) => format!("maparl[{}, {}]", k.display_name(), v.display_name()),
            Type::Class(name) => name.clone(),
            Type::Unknown => "<desconocido>".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TypeExpr {
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum StmtKind {
    /// `fistro x [: T] = expr;` o `porlagloria x [: T] = expr;`
    VarDecl {
        name: String,
        is_const: bool,
        ty: Option<TypeExpr>,
        init: Expr,
    },
    /// `x = expr;` o `lista[i] = expr;`
    Assign {
        target: AssignTarget,
        value: Expr,
    },
    /// `expr;`
    Expr(Expr),
    /// `tedacuen (cond) { ... } [sinorl { ... }]`
    If {
        cond: Expr,
        then_block: Block,
        else_branch: Option<Box<ElseBranch>>,
    },
    /// `kandemor (cond) { ... }`
    While {
        cond: Expr,
        body: Block,
    },
    /// `grijander (var en iterable) { ... }`
    ForIn {
        var_name: String,
        var_span: Span,
        iterable: Expr,
        body: Block,
    },
    /// `quietorl;`
    Break,
    /// `siguejarl;`
    Continue,
    /// `taluegolucas [expr];`
    Return(Option<Expr>),
    /// `nopuedor(expr);`
    Throw(Expr),
    /// `alataquerl { ... } cuidadorl (err_name) { ... }`
    TryCatch {
        try_block: Block,
        err_name: String,
        catch_block: Block,
    },
}

#[derive(Debug, Clone)]
pub enum ElseBranch {
    Block(Block),
    ElseIf(Stmt),
}

#[derive(Debug, Clone)]
pub enum AssignTarget {
    Var {
        name: String,
        span: Span,
    },
    Index {
        object: Expr,
        index: Expr,
        span: Span,
    },
    Field {
        object: Expr,
        field: String,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    IntLit(i64),
    FloatLit(f64),
    StringLit(String),
    BoolLit(bool),
    Ident(String),
    ListLit(Vec<Expr>),
    MapLit(Vec<(Expr, Expr)>),
    Index {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        operand: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Call {
        callee: String,
        callee_span: Span,
        args: Vec<Expr>,
    },
    SelfRef,
    SuperRef,
    FieldAccess {
        object: Box<Expr>,
        field: String,
        field_span: Span,
    },
    MethodCall {
        object: Box<Expr>,
        method: String,
        method_span: Span,
        args: Vec<Expr>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg, // -x
    Not, // !x
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Neq,
    Lt,
    Lte,
    Gt,
    Gte,
    And,
    Or,
}
