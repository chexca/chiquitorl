use crate::lexer::token::TokenKind;

/// Tabla única y centralizada de palabras reservadas de ChiquitoRL.
/// Para renombrar cualquier palabra clave del lenguaje, basta con editar esta tabla.
pub const KEYWORDS: &[(&str, TokenKind)] = &[
    ("fistro", TokenKind::Fistro),
    ("porlagloria", TokenKind::PorLaGloria),
    ("pecador", TokenKind::Pecador),
    ("taluegolucas", TokenKind::TaLuegoLucas),
    ("nopuedor", TokenKind::NoPuedor),
    ("alataquerl", TokenKind::AlAtaquerl),
    ("cuidadorl", TokenKind::Cuidadorl),
    ("tedacuen", TokenKind::TeDaCuen),
    ("sinorl", TokenKind::Sinorl),
    ("kandemor", TokenKind::Kandemor),
    ("quietorl", TokenKind::Quietorl),
    ("siguejarl", TokenKind::SigueJarl),
    ("sirl", TokenKind::Sirl),
    ("norl", TokenKind::Norl),
    ("enterorl", TokenKind::TyEnterorl),
    ("decimarl", TokenKind::TyDecimarl),
    ("textorl", TokenKind::TyTextorl),
    ("booleanorl", TokenKind::TyBooleanorl),
    ("nadarl", TokenKind::TyNadarl),
    ("condemor", TokenKind::Condemor),
    ("paparl", TokenKind::Paparl),
    ("parirl", TokenKind::Parirl),
    ("yorl", TokenKind::Yorl),
    ("importarl", TokenKind::Importarl),
    ("grijander", TokenKind::ParaCada),
    ("en", TokenKind::En),
    ("maparl", TokenKind::Maparl),
    ("externorl", TokenKind::Externorl),
    ("exportarl", TokenKind::Exportarl),
];

/// Busca un identificador en la tabla de palabras reservadas.
pub fn lookup_keyword(ident: &str) -> Option<TokenKind> {
    KEYWORDS
        .iter()
        .find(|(kw, _)| *kw == ident)
        .map(|(_, kind)| kind.clone())
}
