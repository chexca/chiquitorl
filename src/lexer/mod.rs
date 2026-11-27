pub mod keywords;
pub mod token;

use crate::diagnostic::Diagnostic;
use crate::lexer::token::{Token, TokenKind};
use crate::span::Span;

/// Convierte el código fuente `.cqt` en una secuencia de tokens o en una lista de errores léxicos.
pub fn tokenize(source: &str) -> Result<Vec<Token>, Vec<Diagnostic>> {
    let mut lexer = Lexer::new(source);
    lexer.tokenize_all();
    if lexer.diagnostics.is_empty() {
        Ok(lexer.tokens)
    } else {
        Err(lexer.diagnostics)
    }
}

struct Lexer<'a> {
    source: &'a str,
    pos: usize,
    line: usize,
    col: usize,
    tokens: Vec<Token>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Lexer<'a> {
    fn new(source: &'a str) -> Self {
        let pos = if source.starts_with('\u{FEFF}') {
            '\u{FEFF}'.len_utf8()
        } else {
            0
        };
        Self {
            source,
            pos,
            line: 1,
            col: 1,
            tokens: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.source.len()
    }

    fn peek_char(&self) -> Option<char> {
        self.source[self.pos..].chars().next()
    }

    fn peek_second_char(&self) -> Option<char> {
        let mut chars = self.source[self.pos..].chars();
        chars.next();
        chars.next()
    }

    fn advance(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.pos += ch.len_utf8();
        if ch == '\n' {
            self.line += 1;
            self.col = 1;
        } else if ch != '\r' {
            self.col += 1;
        }
        Some(ch)
    }

    fn tokenize_all(&mut self) {
        loop {
            self.skip_whitespace_and_comments();
            if self.is_eof() {
                break;
            }
            self.scan_token();
        }

        let eof_span = Span::new(self.pos, self.pos, self.line, self.col);
        self.tokens.push(Token {
            kind: TokenKind::Eof,
            lexeme: String::new(),
            span: eof_span,
        });
    }

    fn skip_whitespace_and_comments(&mut self) {
        while let Some(ch) = self.peek_char() {
            if ch.is_whitespace() {
                self.advance();
                continue;
            }

            if ch == '/' && self.peek_second_char() == Some('/') {
                self.advance();
                self.advance();
                while let Some(c) = self.peek_char() {
                    if c == '\n' {
                        break;
                    }
                    self.advance();
                }
                continue;
            }

            if ch == '/' && self.peek_second_char() == Some('*') {
                let start_pos = self.pos;
                let start_line = self.line;
                let start_col = self.col;
                self.advance();
                self.advance();

                let mut closed = false;
                while let Some(c) = self.peek_char() {
                    if c == '*' && self.peek_second_char() == Some('/') {
                        self.advance();
                        self.advance();
                        closed = true;
                        break;
                    }
                    self.advance();
                }

                if !closed {
                    let span = Span::new(start_pos, start_pos + 2, start_line, start_col);
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0002",
                            "¡Fistro! Comentario de bloque sin cerrar, ¿te has quedao en la gloria?",
                            span,
                        )
                        .with_label("comentario abierto aquí y sin '*/' de cierre")
                        .with_note("Añade '*/' al final del comentario, ¡por la gloria de mi madre!"),
                    );
                }
                continue;
            }

            break;
        }
    }

    fn scan_token(&mut self) {
        let start_pos = self.pos;
        let start_line = self.line;
        let start_col = self.col;

        let Some(ch) = self.peek_char() else {
            return;
        };

        if ch == '"' {
            self.lex_string(start_pos, start_line, start_col);
            return;
        }

        if ch.is_ascii_digit() {
            self.lex_number(start_pos, start_line, start_col);
            return;
        }

        if is_ident_start(ch) {
            self.lex_ident_or_keyword(start_pos, start_line, start_col);
            return;
        }

        self.advance();
        let kind = match ch {
            '+' => TokenKind::Plus,
            '*' => TokenKind::Star,
            '/' => TokenKind::Slash,
            '%' => TokenKind::Percent,
            '(' => TokenKind::LParen,
            ')' => TokenKind::RParen,
            '{' => TokenKind::LBrace,
            '}' => TokenKind::RBrace,
            '[' => TokenKind::LBracket,
            ']' => TokenKind::RBracket,
            ',' => TokenKind::Comma,
            ':' => TokenKind::Colon,
            ';' => TokenKind::Semicolon,
            '.' => TokenKind::Dot,
            '-' => {
                if self.peek_char() == Some('>') {
                    self.advance();
                    TokenKind::Arrow
                } else {
                    TokenKind::Minus
                }
            }
            '=' => {
                if self.peek_char() == Some('=') {
                    self.advance();
                    TokenKind::EqEq
                } else {
                    TokenKind::Eq
                }
            }
            '!' => {
                if self.peek_char() == Some('=') {
                    self.advance();
                    TokenKind::BangEq
                } else {
                    TokenKind::Bang
                }
            }
            '<' => {
                if self.peek_char() == Some('=') {
                    self.advance();
                    TokenKind::LtEq
                } else {
                    TokenKind::Lt
                }
            }
            '>' => {
                if self.peek_char() == Some('=') {
                    self.advance();
                    TokenKind::GtEq
                } else {
                    TokenKind::Gt
                }
            }
            '&' => {
                if self.peek_char() == Some('&') {
                    self.advance();
                    TokenKind::AndAnd
                } else {
                    let span = Span::new(start_pos, self.pos, start_line, start_col);
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0007",
                            "¡Cuidado! Un '&' suelto no sirve pa ná, ¿querías poner '&&'?",
                            span,
                        )
                        .with_label("operador lógico incompleto"),
                    );
                    return;
                }
            }
            '|' => {
                if self.peek_char() == Some('|') {
                    self.advance();
                    TokenKind::OrOr
                } else {
                    let span = Span::new(start_pos, self.pos, start_line, start_col);
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0008",
                            "¡Al ataquerl! Un '|' suelto no vale, ¿querías decir '||'?",
                            span,
                        )
                        .with_label("operador lógico incompleto"),
                    );
                    return;
                }
            }
            other => {
                let span = Span::new(start_pos, self.pos, start_line, start_col);
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0001",
                        format!(
                            "¡Jarl! Carácter inesperado '{}' — ¡eso no es código ni ná, cobarde!",
                            other
                        ),
                        span,
                    )
                    .with_label("carácter desconocido en ChiquitoRL"),
                );
                return;
            }
        };

        let span = Span::new(start_pos, self.pos, start_line, start_col);
        self.tokens.push(Token {
            kind,
            lexeme: self.source[start_pos..self.pos].to_string(),
            span,
        });
    }

    fn lex_string(&mut self, start_pos: usize, start_line: usize, start_col: usize) {
        self.advance(); // consume '"'
        let mut value = String::new();
        let mut closed = false;

        while let Some(ch) = self.peek_char() {
            if ch == '"' {
                self.advance();
                closed = true;
                break;
            }

            if ch == '\\' {
                let esc_pos = self.pos;
                let esc_line = self.line;
                let esc_col = self.col;
                self.advance(); // consume '\'

                match self.advance() {
                    Some('n') => value.push('\n'),
                    Some('r') => value.push('\r'),
                    Some('t') => value.push('\t'),
                    Some('\\') => value.push('\\'),
                    Some('"') => value.push('"'),
                    Some('0') => value.push('\0'),
                    Some(other) => {
                        let esc_span = Span::new(esc_pos, self.pos, esc_line, esc_col);
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0006",
                                format!(
                                    "¡No puedor! Secuencia de escape '\\{}' inválida en la cadena de texto",
                                    other
                                ),
                                esc_span,
                            )
                            .with_label("escape desconocido")
                            .with_note("Escapes permitidos: \\n, \\r, \\t, \\\\, \\\" y \\0"),
                        );
                    }
                    None => break,
                }
                continue;
            }

            self.advance();
            value.push(ch);
        }

        if !closed {
            let span = Span::new(start_pos, start_pos + 1, start_line, start_col);
            self.diagnostics.push(
                Diagnostic::error(
                    "E0005",
                    "¡Cobarde! Cadena de texto sin cerrar antes del fin del programa, ¡jarl!",
                    span,
                )
                .with_label("comillas abiertas aquí pero nunca cerradas"),
            );
            return;
        }

        let span = Span::new(start_pos, self.pos, start_line, start_col);
        self.tokens.push(Token {
            kind: TokenKind::StringLit(value),
            lexeme: self.source[start_pos..self.pos].to_string(),
            span,
        });
    }

    fn lex_number(&mut self, start_pos: usize, start_line: usize, start_col: usize) {
        while self.peek_char().is_some_and(|c| c.is_ascii_digit()) {
            self.advance();
        }

        let is_float = self.peek_char() == Some('.')
            && self.peek_second_char().is_some_and(|c| c.is_ascii_digit());

        if is_float {
            self.advance(); // consume '.'
            while self.peek_char().is_some_and(|c| c.is_ascii_digit()) {
                self.advance();
            }
            let lexeme = &self.source[start_pos..self.pos];
            let span = Span::new(start_pos, self.pos, start_line, start_col);
            match lexeme.parse::<f64>() {
                Ok(val) if val.is_finite() => {
                    self.tokens.push(Token {
                        kind: TokenKind::FloatLit(val),
                        lexeme: lexeme.to_string(),
                        span,
                    });
                }
                _ => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0004",
                            format!(
                                "¡Pecador! El número decimal '{}' es inválido o se pasa de rosca",
                                lexeme
                            ),
                            span,
                        )
                        .with_label("literal decimal fuera de rango"),
                    );
                }
            }
        } else {
            let lexeme = &self.source[start_pos..self.pos];
            let span = Span::new(start_pos, self.pos, start_line, start_col);
            match lexeme.parse::<i64>() {
                Ok(val) => {
                    self.tokens.push(Token {
                        kind: TokenKind::IntLit(val),
                        lexeme: lexeme.to_string(),
                        span,
                    });
                }
                Err(_) => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0003",
                            format!(
                                "¡Fistro pecador! El entero '{}' no cabe en 64 bits, ¡no puedor!",
                                lexeme
                            ),
                            span,
                        )
                        .with_label("desbordamiento de entero (i64)"),
                    );
                }
            }
        }
    }

    fn lex_ident_or_keyword(&mut self, start_pos: usize, start_line: usize, start_col: usize) {
        while self.peek_char().is_some_and(is_ident_continue) {
            self.advance();
        }
        let lexeme = &self.source[start_pos..self.pos];
        let span = Span::new(start_pos, self.pos, start_line, start_col);
        let kind = keywords::lookup_keyword(lexeme)
            .unwrap_or_else(|| TokenKind::Ident(lexeme.to_string()));
        self.tokens.push(Token {
            kind,
            lexeme: lexeme.to_string(),
            span,
        });
    }
}

fn is_ident_start(ch: char) -> bool {
    ch == '_' || ch.is_alphabetic()
}

fn is_ident_continue(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_keywords_and_identifiers_utf8() {
        let src = "pecador fistro porlagloria taluegolucas nopuedor alataquerl cuidadorl \
                   tedacuen sinorl kandemor quietorl siguejarl sirl norl \
                   enterorl decimarl textorl booleanorl nadarl \
                   año_cañí _corazón1";
        let tokens = tokenize(src).expect("debería tokenizar sin errores");
        let kinds: Vec<_> = tokens.iter().map(|t| &t.kind).collect();
        assert_eq!(
            kinds,
            vec![
                &TokenKind::Pecador,
                &TokenKind::Fistro,
                &TokenKind::PorLaGloria,
                &TokenKind::TaLuegoLucas,
                &TokenKind::NoPuedor,
                &TokenKind::AlAtaquerl,
                &TokenKind::Cuidadorl,
                &TokenKind::TeDaCuen,
                &TokenKind::Sinorl,
                &TokenKind::Kandemor,
                &TokenKind::Quietorl,
                &TokenKind::SigueJarl,
                &TokenKind::Sirl,
                &TokenKind::Norl,
                &TokenKind::TyEnterorl,
                &TokenKind::TyDecimarl,
                &TokenKind::TyTextorl,
                &TokenKind::TyBooleanorl,
                &TokenKind::TyNadarl,
                &TokenKind::Ident("año_cañí".to_string()),
                &TokenKind::Ident("_corazón1".to_string()),
                &TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn test_numbers_and_operators() {
        let src = "42 0 1000 3.14 0.5 == != <= >= && || -> + - * / % = ! < > ( ) { } [ ] , : ;";
        let tokens = tokenize(src).expect("debería tokenizar operadores y números");
        let kinds: Vec<_> = tokens.into_iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds,
            vec![
                TokenKind::IntLit(42),
                TokenKind::IntLit(0),
                TokenKind::IntLit(1000),
                TokenKind::FloatLit(3.14),
                TokenKind::FloatLit(0.5),
                TokenKind::EqEq,
                TokenKind::BangEq,
                TokenKind::LtEq,
                TokenKind::GtEq,
                TokenKind::AndAnd,
                TokenKind::OrOr,
                TokenKind::Arrow,
                TokenKind::Plus,
                TokenKind::Minus,
                TokenKind::Star,
                TokenKind::Slash,
                TokenKind::Percent,
                TokenKind::Eq,
                TokenKind::Bang,
                TokenKind::Lt,
                TokenKind::Gt,
                TokenKind::LParen,
                TokenKind::RParen,
                TokenKind::LBrace,
                TokenKind::RBrace,
                TokenKind::LBracket,
                TokenKind::RBracket,
                TokenKind::Comma,
                TokenKind::Colon,
                TokenKind::Semicolon,
                TokenKind::Eof,
            ]
        );
    }

    #[test]
    fn test_strings_utf8_and_escapes() {
        let src = r#""¡Hola, ñandú! ¿Qué tal?\n\r\t\\\"\0""#;
        let tokens = tokenize(src).expect("debería tokenizar cadena con escapes");
        assert_eq!(tokens.len(), 2);
        assert_eq!(
            tokens[0].kind,
            TokenKind::StringLit("¡Hola, ñandú! ¿Qué tal?\n\r\t\\\"\0".to_string())
        );
    }

    #[test]
    fn test_comments_line_and_block() {
        let src = "
            // comentario de línea con ñ y ¡!
            fistro x = 10; /* comentario
            multilínea */ fistro y = 20;
        ";
        let tokens = tokenize(src).expect("debería ignorar comentarios");
        let kinds: Vec<_> = tokens.iter().map(|t| &t.kind).collect();
        assert_eq!(
            kinds,
            vec![
                &TokenKind::Fistro,
                &TokenKind::Ident("x".to_string()),
                &TokenKind::Eq,
                &TokenKind::IntLit(10),
                &TokenKind::Semicolon,
                &TokenKind::Fistro,
                &TokenKind::Ident("y".to_string()),
                &TokenKind::Eq,
                &TokenKind::IntLit(20),
                &TokenKind::Semicolon,
                &TokenKind::Eof,
            ]
        );
        // Verificar línea y columna tras comentario multilínea
        assert_eq!(tokens[5].span.line, 4);
    }

    #[test]
    fn test_lexical_errors() {
        let err_unclosed_comment = tokenize("/* sin cerrar").unwrap_err();
        assert_eq!(err_unclosed_comment[0].code, "E0002");

        let err_unclosed_string = tokenize("fistro s = \"sin cerrar").unwrap_err();
        assert_eq!(err_unclosed_string[0].code, "E0005");

        let err_bad_escape = tokenize("\"hola\\q\"").unwrap_err();
        assert_eq!(err_bad_escape[0].code, "E0006");

        let err_unknown_char = tokenize("fistro x = @;").unwrap_err();
        assert_eq!(err_unknown_char[0].code, "E0001");
        assert_eq!(err_unknown_char[0].span.line, 1);
        assert_eq!(err_unknown_char[0].span.col, 12);
    }

    #[test]
    fn test_oop_keywords_and_dot() {
        let src = "condemor paparl parirl yorl yorl.edad 3.14 paparl.parirl()";
        let tokens = tokenize(src).expect("debería tokenizar palabras clave POO y '.'");
        let kinds: Vec<_> = tokens.into_iter().map(|t| t.kind).collect();
        assert_eq!(
            kinds,
            vec![
                TokenKind::Condemor,
                TokenKind::Paparl,
                TokenKind::Parirl,
                TokenKind::Yorl,
                TokenKind::Yorl,
                TokenKind::Dot,
                TokenKind::Ident("edad".to_string()),
                TokenKind::FloatLit(3.14),
                TokenKind::Paparl,
                TokenKind::Dot,
                TokenKind::Parirl,
                TokenKind::LParen,
                TokenKind::RParen,
                TokenKind::Eof,
            ]
        );
    }
}
