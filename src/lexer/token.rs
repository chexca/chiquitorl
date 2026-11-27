use crate::span::Span;

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub lexeme: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    // Palabras reservadas (centralizadas en keywords.rs)
    Fistro,       // variable mutable
    PorLaGloria,  // constante
    Pecador,      // función
    TaLuegoLucas, // return
    NoPuedor,     // throw / excepción
    AlAtaquerl,   // try
    Cuidadorl,    // catch
    TeDaCuen,     // if
    Sinorl,       // else
    Kandemor,     // while
    Quietorl,     // break
    SigueJarl,    // continue
    Sirl,         // true
    Norl,         // false
    TyEnterorl,   // int64
    TyDecimarl,   // float64
    TyTextorl,    // string
    TyBooleanorl, // bool
    TyNadarl,     // void
    Condemor,     // class
    Paparl,       // extends / super
    Parirl,       // constructor
    Yorl,         // self / this
    Importarl,    // import
    ParaCada,     // for
    En,           // in
    Maparl,       // map / dict
    Externorl,    // extern (C FFI import)
    Exportarl,    // export (C/Rust ABI export)

    // Literales e identificadores
    Ident(String),
    IntLit(i64),
    FloatLit(f64),
    StringLit(String),

    // Operadores
    Plus,      // +
    Minus,     // -
    Star,      // *
    Slash,     // /
    Percent,   // %
    Eq,        // =
    EqEq,      // ==
    Bang,      // !
    BangEq,    // !=
    Lt,        // <
    LtEq,      // <=
    Gt,        // >
    GtEq,      // >=
    AndAnd,    // &&
    OrOr,      // ||
    Arrow,     // ->

    // Delimitadores y puntuación
    LParen,    // (
    RParen,    // )
    LBrace,    // {
    RBrace,    // }
    LBracket,  // [
    RBracket,  // ]
    Comma,     // ,
    Colon,     // :
    Semicolon, // ;
    Dot,       // .

    Eof,
}
