use crate::ast::*;
use crate::diagnostic::Diagnostic;
use crate::lexer::token::{Token, TokenKind};
use crate::span::Span;

/// Convierte una secuencia de tokens en un `Program` AST o en errores sintácticos.
pub fn parse(tokens: &[Token]) -> Result<Program, Vec<Diagnostic>> {
    let mut parser = Parser::new(tokens);
    let program = parser.parse_program();
    if parser.diagnostics.is_empty() {
        Ok(program)
    } else {
        Err(parser.diagnostics)
    }
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    diagnostics: Vec<Diagnostic>,
    eof_fallback: Token,
}

impl<'a> Parser<'a> {
    fn new(tokens: &'a [Token]) -> Self {
        let eof_span = tokens.last().map(|t| t.span).unwrap_or_default();
        Self {
            tokens,
            pos: 0,
            diagnostics: Vec::new(),
            eof_fallback: Token {
                kind: TokenKind::Eof,
                lexeme: String::new(),
                span: eof_span,
            },
        }
    }

    fn current(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&self.eof_fallback)
    }

    fn previous_span(&self) -> Span {
        if self.pos > 0 {
            self.tokens
                .get(self.pos - 1)
                .map(|t| t.span)
                .unwrap_or_default()
        } else {
            self.current().span
        }
    }

    fn is_eof(&self) -> bool {
        matches!(self.current().kind, TokenKind::Eof)
    }

    fn check(&self, kind: &TokenKind) -> bool {
        std::mem::discriminant(&self.current().kind) == std::mem::discriminant(kind)
    }

    fn advance(&mut self) -> &Token {
        if !self.is_eof() && self.pos < self.tokens.len() {
            self.pos += 1;
        }
        self.tokens
            .get(self.pos.saturating_sub(1))
            .unwrap_or(&self.eof_fallback)
    }

    fn match_kind(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: &TokenKind, code: &str, msg: &str) -> Result<Span, Diagnostic> {
        if self.check(kind) {
            let span = self.current().span;
            self.advance();
            Ok(span)
        } else {
            let cur = self.current();
            Err(Diagnostic::error(code, msg, cur.span)
                .with_label(format!("encontrado '{}' aquí", token_desc(&cur.kind))))
        }
    }

    fn expect_ident(&mut self, code: &str, msg: &str) -> Result<(String, Span), Diagnostic> {
        if let TokenKind::Ident(name) = &self.current().kind {
            let name = name.clone();
            let span = self.current().span;
            self.advance();
            Ok((name, span))
        } else {
            let cur = self.current();
            Err(Diagnostic::error(code, msg, cur.span)
                .with_label(format!("se esperaba un identificador, pero llegó '{}'", token_desc(&cur.kind))))
        }
    }

    fn parse_program(&mut self) -> Program {
        let mut imports = Vec::new();
        let mut externs = Vec::new();
        let mut classes = Vec::new();
        let mut functions = Vec::new();
        while !self.is_eof() {
            if self.check(&TokenKind::Importarl) {
                match self.parse_import_decl() {
                    Ok(import) => imports.push(import),
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        self.synchronize_top_level();
                    }
                }
            } else if self.check(&TokenKind::Externorl) {
                match self.parse_extern_decl() {
                    Ok(ext) => externs.push(ext),
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        self.synchronize_top_level();
                    }
                }
            } else if self.check(&TokenKind::Exportarl) {
                match self.parse_exported_func_decl() {
                    Ok(func) => functions.push(func),
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        self.synchronize_top_level();
                    }
                }
            } else if self.check(&TokenKind::Condemor) {
                match self.parse_class_decl() {
                    Ok(class) => classes.push(class),
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        self.synchronize_top_level();
                    }
                }
            } else if self.check(&TokenKind::Pecador) {
                match self.parse_func_decl(false) {
                    Ok(func) => functions.push(func),
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        self.synchronize_top_level();
                    }
                }
            } else {
                let cur = self.current().clone();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0100",
                        "¡Pecador de la pradera! En el nivel superior solo se permiten 'importarl', 'externorl', 'exportarl', 'condemor' o 'pecador'",
                        cur.span,
                    )
                    .with_label(format!("token inesperado '{}'", token_desc(&cur.kind))),
                );
                self.advance();
                self.synchronize_top_level();
            }
        }
        Program {
            imports,
            externs,
            classes,
            functions,
        }
    }

    fn parse_import_decl(&mut self) -> Result<ImportDecl, Diagnostic> {
        let start_span = self.expect(
            &TokenKind::Importarl,
            "E0139",
            "¡Fistro! Se esperaba 'importarl' para declarar una importación",
        )?;
        let cur = self.current().clone();
        let path = if let TokenKind::StringLit(p) = cur.kind {
            self.advance();
            p
        } else {
            return Err(Diagnostic::error(
                "E0140",
                "¡Cobarde! Se esperaba una ruta entre comillas después de 'importarl'",
                cur.span,
            )
            .with_label(format!(
                "se esperaba un literal de texto, pero llegó '{}'",
                token_desc(&cur.kind)
            )));
        };
        let end = self.expect_semicolon()?;
        Ok(ImportDecl {
            path,
            span: start_span.merge(end),
        })
    }

    fn synchronize_top_level(&mut self) {
        while !self.is_eof() {
            if self.check(&TokenKind::Importarl)
                || self.check(&TokenKind::Externorl)
                || self.check(&TokenKind::Exportarl)
                || self.check(&TokenKind::Pecador)
                || self.check(&TokenKind::Condemor)
            {
                break;
            }
            self.advance();
        }
    }

    fn synchronize_class_member(&mut self, start_pos: usize) {
        if self.pos == start_pos && !self.is_eof() && !self.check(&TokenKind::RBrace) {
            self.advance();
        }
        while !self.is_eof() {
            if self.match_kind(&TokenKind::Semicolon) {
                return;
            }
            if matches!(
                self.current().kind,
                TokenKind::RBrace
                    | TokenKind::Pecador
                    | TokenKind::Parirl
                    | TokenKind::Condemor
                    | TokenKind::Ident(_)
            ) {
                return;
            }
            self.advance();
        }
    }

    fn synchronize_stmt(&mut self, start_pos: usize) {
        if self.pos == start_pos && !self.is_eof() && !self.check(&TokenKind::RBrace) {
            self.advance();
        }
        while !self.is_eof() {
            if self.match_kind(&TokenKind::Semicolon) {
                return;
            }
            if matches!(
                self.current().kind,
                TokenKind::RBrace
                    | TokenKind::Condemor
                    | TokenKind::Pecador
                    | TokenKind::Fistro
                    | TokenKind::PorLaGloria
                    | TokenKind::TeDaCuen
                    | TokenKind::Kandemor
                    | TokenKind::ParaCada
                    | TokenKind::TaLuegoLucas
                    | TokenKind::NoPuedor
                    | TokenKind::AlAtaquerl
                    | TokenKind::Quietorl
                    | TokenKind::SigueJarl
            ) {
                return;
            }
            self.advance();
        }
    }

    fn parse_class_decl(&mut self) -> Result<ClassDecl, Diagnostic> {
        let start_span = self.expect(
            &TokenKind::Condemor,
            "E0129",
            "¡Fistro! Se esperaba 'condemor' para declarar una clase",
        )?;

        let (name, name_span) = self.expect_ident(
            "E0130",
            "¡Cobarde! Falta el nombre de la clase después de 'condemor'",
        )?;

        let parent = if self.match_kind(&TokenKind::Paparl) {
            Some(self.expect_ident(
                "E0131",
                "¡Jarl! Se esperaba el nombre de la clase padre después de 'paparl'",
            )?)
        } else {
            None
        };

        self.expect(
            &TokenKind::LBrace,
            "E0109",
            "¡Al ataquerl! Se esperaba '{' para abrir el cuerpo de la clase",
        )?;

        let mut fields = Vec::new();
        let mut constructor = None;
        let mut methods = Vec::new();

        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            let member_start_pos = self.pos;
            match &self.current().kind {
                TokenKind::Ident(_) => match self.parse_field_decl() {
                    Ok(field) => fields.push(field),
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        self.synchronize_class_member(member_start_pos);
                    }
                },
                TokenKind::Parirl => match self.parse_constructor_decl() {
                    Ok(ctor) => {
                        if constructor.is_some() {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0134",
                                    format!(
                                        "¡No puedor! La clase '{}' solo puede tener un constructor 'parirl'",
                                        name
                                    ),
                                    ctor.span,
                                )
                                .with_label("constructor duplicado aquí"),
                            );
                        } else {
                            constructor = Some(ctor);
                        }
                    }
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        self.synchronize_class_member(member_start_pos);
                    }
                },
                TokenKind::Pecador => match self.parse_method_decl() {
                    Ok(method) => methods.push(method),
                    Err(diag) => {
                        self.diagnostics.push(diag);
                        self.synchronize_class_member(member_start_pos);
                    }
                },
                _ => {
                    let cur = self.current().clone();
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0137",
                            "¡Pecador! En el cuerpo de una clase solo se permiten campos, 'parirl' o métodos 'pecador'",
                            cur.span,
                        )
                        .with_label(format!("token inesperado '{}'", token_desc(&cur.kind))),
                    );
                    self.synchronize_class_member(member_start_pos);
                }
            }
        }

        let end = self.expect(
            &TokenKind::RBrace,
            "E0110",
            "¡Cobarde! Falta '}' para cerrar la clase",
        )?;

        Ok(ClassDecl {
            name,
            name_span,
            parent,
            fields,
            constructor,
            methods,
            span: start_span.merge(end),
        })
    }

    fn parse_field_decl(&mut self) -> Result<FieldDecl, Diagnostic> {
        let (name, start_span) = self.expect_ident(
            "E0132",
            "¡Fistro! Se esperaba el nombre del campo en la clase",
        )?;
        self.expect(
            &TokenKind::Colon,
            "E0133",
            "¡Por la gloria de mi madre! Falta ':' antes del tipo del campo",
        )?;
        let ty = self.parse_type()?;
        let end = self.expect_semicolon()?;
        Ok(FieldDecl {
            name,
            ty,
            span: start_span.merge(end),
        })
    }

    fn parse_constructor_decl(&mut self) -> Result<ConstructorDecl, Diagnostic> {
        let start_span = self.expect(
            &TokenKind::Parirl,
            "E0138",
            "¡Fistro! Se esperaba 'parirl' para declarar el constructor",
        )?;
        self.expect(
            &TokenKind::LParen,
            "E0103",
            "¡Jarl! Se esperaba '(' tras 'parirl'",
        )?;
        let (params, _) = self.parse_params(true)?;
        let body = self.parse_block()?;
        let span = start_span.merge(body.span);
        Ok(ConstructorDecl { params, body, span })
    }

    fn parse_extern_decl(&mut self) -> Result<ExternDecl, Diagnostic> {
        let start_span = self.expect(
            &TokenKind::Externorl,
            "E0151",
            "¡Fistro! Se esperaba 'externorl' para declarar una función externa",
        )?;
        let (_, name, name_span, params, return_type) = self.parse_func_signature(false)?;
        let end_span = self.expect_semicolon()?;
        Ok(ExternDecl {
            name,
            name_span,
            params,
            return_type,
            span: start_span.merge(end_span),
        })
    }

    fn parse_exported_func_decl(&mut self) -> Result<FuncDecl, Diagnostic> {
        let start_span = self.expect(
            &TokenKind::Exportarl,
            "E0152",
            "¡Fistro! Se esperaba 'exportarl' para exportar una función",
        )?;
        let mut func = self.parse_func_decl(true)?;
        func.span = start_span.merge(func.span);
        Ok(func)
    }

    fn parse_method_decl(&mut self) -> Result<MethodDecl, Diagnostic> {
        let (start_span, name, name_span, params, return_type, body) =
            self.parse_func_or_method_parts(true)?;
        let span = start_span.merge(body.span);
        Ok(MethodDecl {
            name,
            name_span,
            params,
            return_type,
            body,
            span,
        })
    }

    fn parse_func_decl(&mut self, is_exported: bool) -> Result<FuncDecl, Diagnostic> {
        let (start_span, name, name_span, params, return_type, body) =
            self.parse_func_or_method_parts(false)?;
        let span = start_span.merge(body.span);
        Ok(FuncDecl {
            is_exported,
            name,
            name_span,
            params,
            return_type,
            body,
            span,
        })
    }

    fn parse_func_signature(
        &mut self,
        allow_self: bool,
    ) -> Result<(Span, String, Span, Vec<Param>, TypeExpr), Diagnostic> {
        let start_span = self.expect(
            &TokenKind::Pecador,
            "E0101",
            "¡Fistro! Se esperaba 'pecador' para declarar una función",
        )?;

        let (name, name_span) = self.expect_ident(
            "E0102",
            "¡Cobarde! Falta el nombre de la función después de 'pecador'",
        )?;

        self.expect(
            &TokenKind::LParen,
            "E0103",
            "¡Jarl! Se esperaba '(' tras el nombre de la función",
        )?;

        let (params, rparen_span) = self.parse_params(allow_self)?;

        let return_type = if self.match_kind(&TokenKind::Arrow) {
            self.parse_type()?
        } else {
            TypeExpr {
                ty: Type::Nadarl,
                span: rparen_span,
            }
        };

        Ok((start_span, name, name_span, params, return_type))
    }

    fn parse_func_or_method_parts(
        &mut self,
        allow_self: bool,
    ) -> Result<(Span, String, Span, Vec<Param>, TypeExpr, Block), Diagnostic> {
        let (start_span, name, name_span, params, return_type) =
            self.parse_func_signature(allow_self)?;
        let body = self.parse_block()?;

        Ok((start_span, name, name_span, params, return_type, body))
    }

    fn parse_params(&mut self, allow_self: bool) -> Result<(Vec<Param>, Span), Diagnostic> {
        let mut params = Vec::new();
        if !self.check(&TokenKind::RParen) {
            if allow_self && self.match_kind(&TokenKind::Yorl) {
                if !self.match_kind(&TokenKind::Comma) && !self.check(&TokenKind::RParen) {
                    let cur = self.current();
                    return Err(Diagnostic::error(
                        "E0135",
                        "¡Fistro! Se esperaba ',' o ')' después de 'yorl' en la lista de parámetros",
                        cur.span,
                    )
                    .with_label(format!("encontrado '{}' aquí", token_desc(&cur.kind))));
                }
            }

            if !self.check(&TokenKind::RParen) {
                loop {
                    let (p_name, p_span) = self.expect_ident(
                        "E0104",
                        "¡Te da cuen! Se esperaba el nombre de un parámetro",
                    )?;
                    self.expect(
                        &TokenKind::Colon,
                        "E0105",
                        "¡Por la gloria de mi madre! Falta ':' antes del tipo del parámetro",
                    )?;
                    let p_ty = self.parse_type()?;
                    let full_span = p_span.merge(p_ty.span);
                    params.push(Param {
                        name: p_name,
                        ty: p_ty,
                        span: full_span,
                    });

                    if !self.match_kind(&TokenKind::Comma) {
                        break;
                    }
                    if self.check(&TokenKind::RParen) {
                        break;
                    }
                }
            }
        }

        let rparen_span = self.expect(
            &TokenKind::RParen,
            "E0106",
            "¡No puedor! Se esperaba ')' para cerrar la lista de parámetros",
        )?;

        Ok((params, rparen_span))
    }

    fn parse_type(&mut self) -> Result<TypeExpr, Diagnostic> {
        let cur = self.current().clone();
        match &cur.kind {
            TokenKind::TyEnterorl => {
                self.advance();
                Ok(TypeExpr {
                    ty: Type::Enterorl,
                    span: cur.span,
                })
            }
            TokenKind::TyDecimarl => {
                self.advance();
                Ok(TypeExpr {
                    ty: Type::Decimarl,
                    span: cur.span,
                })
            }
            TokenKind::TyTextorl => {
                self.advance();
                Ok(TypeExpr {
                    ty: Type::Textorl,
                    span: cur.span,
                })
            }
            TokenKind::TyBooleanorl => {
                self.advance();
                Ok(TypeExpr {
                    ty: Type::Booleanorl,
                    span: cur.span,
                })
            }
            TokenKind::TyNadarl => {
                self.advance();
                Ok(TypeExpr {
                    ty: Type::Nadarl,
                    span: cur.span,
                })
            }
            TokenKind::LBracket => {
                let start = cur.span;
                self.advance();
                let inner = self.parse_type()?;
                let end = self.expect(
                    &TokenKind::RBracket,
                    "E0107",
                    "¡Fistro! Se esperaba ']' para cerrar el tipo lista",
                )?;
                Ok(TypeExpr {
                    ty: Type::Lista(Box::new(inner.ty)),
                    span: start.merge(end),
                })
            }
            TokenKind::Maparl => {
                let start = cur.span;
                self.advance();
                self.expect(
                    &TokenKind::LBracket,
                    "E0141",
                    "¡Fistro! Se esperaba '[' después de 'maparl'",
                )?;
                let key_ty = self.parse_type()?;
                self.expect(
                    &TokenKind::Comma,
                    "E0142",
                    "¡Te da cuen! Se esperaba ',' entre el tipo clave y el tipo valor de 'maparl'",
                )?;
                let val_ty = self.parse_type()?;
                let end = self.expect(
                    &TokenKind::RBracket,
                    "E0143",
                    "¡Cobarde! Se esperaba ']' para cerrar el tipo 'maparl'",
                )?;
                Ok(TypeExpr {
                    ty: Type::Map(Box::new(key_ty.ty), Box::new(val_ty.ty)),
                    span: start.merge(end),
                })
            }
            TokenKind::Ident(name) => {
                let name = name.clone();
                self.advance();
                Ok(TypeExpr {
                    ty: Type::Class(name),
                    span: cur.span,
                })
            }
            _ => Err(Diagnostic::error(
                "E0108",
                "¡Te da cuen! Se esperaba un tipo válido ('enterorl', 'decimarl', 'textorl', 'booleanorl', 'nadarl', '[Tipo]', 'maparl[K, V]' o nombre de clase)",
                cur.span,
            )
            .with_label(format!("encontrado '{}' en lugar de un tipo", token_desc(&cur.kind)))),
        }
    }

    fn parse_block(&mut self) -> Result<Block, Diagnostic> {
        let start = self.expect(
            &TokenKind::LBrace,
            "E0109",
            "¡Al ataquerl! Se esperaba '{' para abrir el bloque",
        )?;

        let mut stmts = Vec::new();
        while !self.check(&TokenKind::RBrace) && !self.is_eof() {
            let start_pos = self.pos;
            match self.parse_stmt() {
                Ok(stmt) => stmts.push(stmt),
                Err(diag) => {
                    self.diagnostics.push(diag);
                    self.synchronize_stmt(start_pos);
                }
            }
        }

        let end = self.expect(
            &TokenKind::RBrace,
            "E0110",
            "¡Cobarde! Falta '}' para cerrar el bloque",
        )?;

        Ok(Block {
            stmts,
            span: start.merge(end),
        })
    }

    fn parse_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        match &self.current().kind {
            TokenKind::Fistro => self.parse_var_decl(false),
            TokenKind::PorLaGloria => self.parse_var_decl(true),
            TokenKind::TeDaCuen => self.parse_if_stmt(),
            TokenKind::Kandemor => self.parse_while_stmt(),
            TokenKind::ParaCada => self.parse_for_in_stmt(),
            TokenKind::Quietorl => {
                let start = self.current().span;
                self.advance();
                let end = self.expect_semicolon()?;
                Ok(Stmt {
                    kind: StmtKind::Break,
                    span: start.merge(end),
                })
            }
            TokenKind::SigueJarl => {
                let start = self.current().span;
                self.advance();
                let end = self.expect_semicolon()?;
                Ok(Stmt {
                    kind: StmtKind::Continue,
                    span: start.merge(end),
                })
            }
            TokenKind::TaLuegoLucas => self.parse_return_stmt(),
            TokenKind::NoPuedor => self.parse_throw_stmt(),
            TokenKind::AlAtaquerl => self.parse_try_catch_stmt(),
            _ => self.parse_assign_or_expr_stmt(),
        }
    }

    fn expect_semicolon(&mut self) -> Result<Span, Diagnostic> {
        self.expect(
            &TokenKind::Semicolon,
            "E0111",
            "¡Fistro! Se esperaba ';' al final de la sentencia",
        )
    }

    fn parse_var_decl(&mut self, is_const: bool) -> Result<Stmt, Diagnostic> {
        let start = self.current().span;
        self.advance();

        let (name, _) = self.expect_ident(
            "E0112",
            "¡Pecador! Se esperaba el nombre de la variable o constante",
        )?;

        let ty = if self.match_kind(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };

        self.expect(
            &TokenKind::Eq,
            "E0113",
            "¡Por la gloria de mi madre! Toda variable o constante debe inicializarse con '='",
        )?;

        let init = self.parse_expr()?;
        let end = self.expect_semicolon()?;

        Ok(Stmt {
            kind: StmtKind::VarDecl {
                name,
                is_const,
                ty,
                init,
            },
            span: start.merge(end),
        })
    }

    fn parse_if_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(
            &TokenKind::TeDaCuen,
            "E0114",
            "¡Te da cuen! Se esperaba 'tedacuen'",
        )?;

        let cond = self.parse_expr()?;
        let then_block = self.parse_block()?;
        let mut end = then_block.span;

        let else_branch = if self.match_kind(&TokenKind::Sinorl) {
            if self.check(&TokenKind::TeDaCuen) {
                let else_if = self.parse_if_stmt()?;
                end = else_if.span;
                Some(Box::new(ElseBranch::ElseIf(else_if)))
            } else {
                let else_block = self.parse_block()?;
                end = else_block.span;
                Some(Box::new(ElseBranch::Block(else_block)))
            }
        } else {
            None
        };

        Ok(Stmt {
            kind: StmtKind::If {
                cond,
                then_block,
                else_branch,
            },
            span: start.merge(end),
        })
    }

    fn parse_while_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(
            &TokenKind::Kandemor,
            "E0115",
            "¡Kandemor! Se esperaba 'kandemor'",
        )?;

        let cond = self.parse_expr()?;
        let body = self.parse_block()?;
        let span = start.merge(body.span);

        Ok(Stmt {
            kind: StmtKind::While { cond, body },
            span,
        })
    }

    fn parse_for_in_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.expect(
            &TokenKind::ParaCada,
            "E0144",
            "¡Jarl! Se esperaba 'grijander'",
        )?;

        let has_parens = self.match_kind(&TokenKind::LParen);
        let (var_name, var_span) = self.expect_ident(
            "E0145",
            "¡Pecador! Se esperaba el nombre de la variable de iteración después de 'grijander'",
        )?;
        self.expect(
            &TokenKind::En,
            "E0146",
            "¡Te da cuen! Se esperaba 'en' después de la variable en 'grijander'",
        )?;
        let iterable = self.parse_expr()?;
        if has_parens {
            self.expect(
                &TokenKind::RParen,
                "E0147",
                "¡Cobarde! Se esperaba ')' para cerrar la cabecera de 'grijander'",
            )?;
        }
        let body = self.parse_block()?;
        let span = start.merge(body.span);

        Ok(Stmt {
            kind: StmtKind::ForIn {
                var_name,
                var_span,
                iterable,
                body,
            },
            span,
        })
    }

    fn parse_return_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.current().span;
        self.advance(); // taluegolucas

        if self.check(&TokenKind::Semicolon) {
            let end = self.expect_semicolon()?;
            return Ok(Stmt {
                kind: StmtKind::Return(None),
                span: start.merge(end),
            });
        }

        let expr = self.parse_expr()?;
        let end = self.expect_semicolon()?;
        Ok(Stmt {
            kind: StmtKind::Return(Some(expr)),
            span: start.merge(end),
        })
    }

    fn parse_throw_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.current().span;
        self.advance(); // nopuedor

        self.expect(
            &TokenKind::LParen,
            "E0116",
            "¡No puedor! Se esperaba '(' después de 'nopuedor'",
        )?;
        let expr = self.parse_expr()?;
        self.expect(
            &TokenKind::RParen,
            "E0117",
            "¡No puedor! Se esperaba ')' tras la expresión de error",
        )?;
        let end = self.expect_semicolon()?;

        Ok(Stmt {
            kind: StmtKind::Throw(expr),
            span: start.merge(end),
        })
    }

    fn parse_try_catch_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let start = self.current().span;
        self.advance(); // alataquerl

        let try_block = self.parse_block()?;
        self.expect(
            &TokenKind::Cuidadorl,
            "E0118",
            "¡Al ataquerl! Se esperaba 'cuidadorl' después del bloque 'alataquerl'",
        )?;
        self.expect(
            &TokenKind::LParen,
            "E0119",
            "¡Cuidadorl! Se esperaba '(' antes del identificador de error",
        )?;
        let (err_name, _) = self.expect_ident(
            "E0120",
            "¡Cuidadorl! Se esperaba el nombre de la variable de error",
        )?;
        self.expect(
            &TokenKind::RParen,
            "E0121",
            "¡Cuidadorl! Se esperaba ')' tras el nombre del error",
        )?;
        let catch_block = self.parse_block()?;
        let span = start.merge(catch_block.span);

        Ok(Stmt {
            kind: StmtKind::TryCatch {
                try_block,
                err_name,
                catch_block,
            },
            span,
        })
    }

    fn parse_assign_or_expr_stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let lhs = self.parse_expr()?;
        let start = lhs.span;

        if self.match_kind(&TokenKind::Eq) {
            let target = match lhs.kind {
                ExprKind::Ident(name) => AssignTarget::Var {
                    name,
                    span: lhs.span,
                },
                ExprKind::Index { object, index } => AssignTarget::Index {
                    object: *object,
                    index: *index,
                    span: lhs.span,
                },
                ExprKind::FieldAccess { object, field, .. } => AssignTarget::Field {
                    object: *object,
                    field,
                    span: lhs.span,
                },
                _ => {
                    return Err(Diagnostic::error(
                        "E0122",
                        "¡No puedor! Solo puedes asignar a una variable, un campo `obj.campo` o a un elemento de lista `lista[i]`",
                        lhs.span,
                    )
                    .with_label("destino de asignación inválido"));
                }
            };

            let value = self.parse_expr()?;
            let end = self.expect_semicolon()?;
            Ok(Stmt {
                kind: StmtKind::Assign { target, value },
                span: start.merge(end),
            })
        } else {
            let end = self.expect_semicolon()?;
            Ok(Stmt {
                kind: StmtKind::Expr(lhs),
                span: start.merge(end),
            })
        }
    }

    // =========================================================================
    // Pratt Parser para Expresiones
    // =========================================================================

    fn parse_expr(&mut self) -> Result<Expr, Diagnostic> {
        self.parse_expr_bp(0)
    }

    fn parse_expr_bp(&mut self, min_bp: u8) -> Result<Expr, Diagnostic> {
        let mut lhs = self.parse_prefix_or_primary()?;

        loop {
            // Postfijos con binding power 15 (mayor que unarios prefijos 13)
            if matches!(
                self.current().kind,
                TokenKind::LBracket | TokenKind::LParen | TokenKind::Dot
            ) {
                let l_bp = 15;
                if l_bp < min_bp {
                    break;
                }

                if self.match_kind(&TokenKind::LBracket) {
                    let index = self.parse_expr()?;
                    let end = self.expect(
                        &TokenKind::RBracket,
                        "E0123",
                        "¡Fistro! Se esperaba ']' tras el índice",
                    )?;
                    let span = lhs.span.merge(end);
                    lhs = Expr {
                        kind: ExprKind::Index {
                            object: Box::new(lhs),
                            index: Box::new(index),
                        },
                        span,
                    };
                    continue;
                }

                if self.match_kind(&TokenKind::LParen) {
                    let (args, end) = self.parse_call_args()?;
                    let span = lhs.span.merge(end);
                    match lhs.kind {
                        ExprKind::Ident(callee) => {
                            lhs = Expr {
                                kind: ExprKind::Call {
                                    callee,
                                    callee_span: lhs.span,
                                    args,
                                },
                                span,
                            };
                        }
                        _ => {
                            return Err(Diagnostic::error(
                                "E0125",
                                "¡Pecador! Solo se pueden invocar funciones directamente por su nombre",
                                lhs.span,
                            )
                            .with_label("esta expresión no es un nombre de función"));
                        }
                    }
                    continue;
                }

                if self.match_kind(&TokenKind::Dot) {
                    let (member, member_span) = self.expect_member_name()?;
                    if self.match_kind(&TokenKind::LParen) {
                        let (args, end) = self.parse_call_args()?;
                        let span = lhs.span.merge(end);
                        lhs = Expr {
                            kind: ExprKind::MethodCall {
                                object: Box::new(lhs),
                                method: member,
                                method_span: member_span,
                                args,
                            },
                            span,
                        };
                    } else {
                        let span = lhs.span.merge(member_span);
                        lhs = Expr {
                            kind: ExprKind::FieldAccess {
                                object: Box::new(lhs),
                                field: member,
                                field_span: member_span,
                            },
                            span,
                        };
                    }
                    continue;
                }
            }

            // Operadores binarios infijos
            let Some((op, l_bp, r_bp)) = infix_binding_power(&self.current().kind) else {
                break;
            };

            if l_bp < min_bp {
                break;
            }

            self.advance();
            let rhs = self.parse_expr_bp(r_bp)?;
            let span = lhs.span.merge(rhs.span);
            lhs = Expr {
                kind: ExprKind::Binary {
                    op,
                    left: Box::new(lhs),
                    right: Box::new(rhs),
                },
                span,
            };
        }

        Ok(lhs)
    }

    fn parse_prefix_or_primary(&mut self) -> Result<Expr, Diagnostic> {
        let cur = self.current().clone();
        match cur.kind {
            TokenKind::IntLit(v) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::IntLit(v),
                    span: cur.span,
                })
            }
            TokenKind::FloatLit(v) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::FloatLit(v),
                    span: cur.span,
                })
            }
            TokenKind::StringLit(s) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::StringLit(s),
                    span: cur.span,
                })
            }
            TokenKind::Sirl => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::BoolLit(true),
                    span: cur.span,
                })
            }
            TokenKind::Norl => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::BoolLit(false),
                    span: cur.span,
                })
            }
            TokenKind::Ident(name) => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::Ident(name),
                    span: cur.span,
                })
            }
            TokenKind::Yorl => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::SelfRef,
                    span: cur.span,
                })
            }
            TokenKind::Paparl => {
                self.advance();
                Ok(Expr {
                    kind: ExprKind::SuperRef,
                    span: cur.span,
                })
            }
            TokenKind::LBracket => {
                let start = cur.span;
                self.advance();
                let mut elements = Vec::new();
                if !self.check(&TokenKind::RBracket) {
                    loop {
                        elements.push(self.parse_expr()?);
                        if !self.match_kind(&TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RBracket) {
                            break;
                        }
                    }
                }
                let end = self.expect(
                    &TokenKind::RBracket,
                    "E0126",
                    "¡Fistro! Se esperaba ']' para cerrar el literal de lista",
                )?;
                Ok(Expr {
                    kind: ExprKind::ListLit(elements),
                    span: start.merge(end),
                })
            }
            TokenKind::Maparl => {
                let start = cur.span;
                self.advance();
                self.expect(
                    &TokenKind::LParen,
                    "E0148",
                    "¡Fistro! Se esperaba '(' después de 'maparl'",
                )?;
                let mut entries = Vec::new();
                if !self.check(&TokenKind::RParen) {
                    loop {
                        let key = self.parse_expr()?;
                        self.expect(
                            &TokenKind::Colon,
                            "E0149",
                            "¡Por la gloria de mi madre! Se esperaba ':' entre la clave y el valor en 'maparl(...)'",
                        )?;
                        let value = self.parse_expr()?;
                        entries.push((key, value));
                        if !self.match_kind(&TokenKind::Comma) {
                            break;
                        }
                        if self.check(&TokenKind::RParen) {
                            break;
                        }
                    }
                }
                let end = self.expect(
                    &TokenKind::RParen,
                    "E0150",
                    "¡Cobarde! Se esperaba ')' para cerrar 'maparl(...)'",
                )?;
                Ok(Expr {
                    kind: ExprKind::MapLit(entries),
                    span: start.merge(end),
                })
            }
            TokenKind::LParen => {
                let start = cur.span;
                self.advance();
                let mut inner = self.parse_expr()?;
                let end = self.expect(
                    &TokenKind::RParen,
                    "E0127",
                    "¡Te da cuen! Se esperaba ')' para cerrar la expresión entre paréntesis",
                )?;
                inner.span = start.merge(end);
                Ok(inner)
            }
            TokenKind::Minus => {
                self.advance();
                let operand = self.parse_expr_bp(13)?;
                let span = cur.span.merge(operand.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Neg,
                        operand: Box::new(operand),
                    },
                    span,
                })
            }
            TokenKind::Bang => {
                self.advance();
                let operand = self.parse_expr_bp(13)?;
                let span = cur.span.merge(operand.span);
                Ok(Expr {
                    kind: ExprKind::Unary {
                        op: UnaryOp::Not,
                        operand: Box::new(operand),
                    },
                    span,
                })
            }
            _ => {
                let _ = self.previous_span();
                Err(Diagnostic::error(
                    "E0128",
                    "¡Cobarde! Se esperaba una expresión, ¿andestá el valor?",
                    cur.span,
                )
                .with_label(format!("no puedo empezar una expresión con '{}'", token_desc(&cur.kind))))
            }
        }
    }

    fn parse_call_args(&mut self) -> Result<(Vec<Expr>, Span), Diagnostic> {
        let mut args = Vec::new();
        if !self.check(&TokenKind::RParen) {
            loop {
                args.push(self.parse_expr()?);
                if !self.match_kind(&TokenKind::Comma) {
                    break;
                }
                if self.check(&TokenKind::RParen) {
                    break;
                }
            }
        }
        let end = self.expect(
            &TokenKind::RParen,
            "E0124",
            "¡Cobarde! Se esperaba ')' para cerrar los argumentos de la llamada",
        )?;
        Ok((args, end))
    }

    fn expect_member_name(&mut self) -> Result<(String, Span), Diagnostic> {
        let cur = self.current().clone();
        match cur.kind {
            TokenKind::Ident(name) => {
                self.advance();
                Ok((name, cur.span))
            }
            TokenKind::Parirl => {
                self.advance();
                Ok(("parirl".to_string(), cur.span))
            }
            _ => Err(Diagnostic::error(
                "E0136",
                "¡Te da cuen! Se esperaba el nombre de un campo o método después de '.'",
                cur.span,
            )
            .with_label(format!(
                "encontrado '{}' en lugar de un miembro",
                token_desc(&cur.kind)
            ))),
        }
    }
}

fn infix_binding_power(kind: &TokenKind) -> Option<(BinOp, u8, u8)> {
    match kind {
        TokenKind::OrOr => Some((BinOp::Or, 1, 2)),
        TokenKind::AndAnd => Some((BinOp::And, 3, 4)),
        TokenKind::EqEq => Some((BinOp::Eq, 5, 6)),
        TokenKind::BangEq => Some((BinOp::Neq, 5, 6)),
        TokenKind::Lt => Some((BinOp::Lt, 7, 8)),
        TokenKind::LtEq => Some((BinOp::Lte, 7, 8)),
        TokenKind::Gt => Some((BinOp::Gt, 7, 8)),
        TokenKind::GtEq => Some((BinOp::Gte, 7, 8)),
        TokenKind::Plus => Some((BinOp::Add, 9, 10)),
        TokenKind::Minus => Some((BinOp::Sub, 9, 10)),
        TokenKind::Star => Some((BinOp::Mul, 11, 12)),
        TokenKind::Slash => Some((BinOp::Div, 11, 12)),
        TokenKind::Percent => Some((BinOp::Mod, 11, 12)),
        _ => None,
    }
}

fn token_desc(kind: &TokenKind) -> String {
    match kind {
        TokenKind::Fistro => "fistro".to_string(),
        TokenKind::PorLaGloria => "porlagloria".to_string(),
        TokenKind::Pecador => "pecador".to_string(),
        TokenKind::TaLuegoLucas => "taluegolucas".to_string(),
        TokenKind::NoPuedor => "nopuedor".to_string(),
        TokenKind::AlAtaquerl => "alataquerl".to_string(),
        TokenKind::Cuidadorl => "cuidadorl".to_string(),
        TokenKind::TeDaCuen => "tedacuen".to_string(),
        TokenKind::Sinorl => "sinorl".to_string(),
        TokenKind::Kandemor => "kandemor".to_string(),
        TokenKind::Quietorl => "quietorl".to_string(),
        TokenKind::SigueJarl => "siguejarl".to_string(),
        TokenKind::Sirl => "sirl".to_string(),
        TokenKind::Norl => "norl".to_string(),
        TokenKind::TyEnterorl => "enterorl".to_string(),
        TokenKind::TyDecimarl => "decimarl".to_string(),
        TokenKind::TyTextorl => "textorl".to_string(),
        TokenKind::TyBooleanorl => "booleanorl".to_string(),
        TokenKind::TyNadarl => "nadarl".to_string(),
        TokenKind::Condemor => "condemor".to_string(),
        TokenKind::Paparl => "paparl".to_string(),
        TokenKind::Parirl => "parirl".to_string(),
        TokenKind::Yorl => "yorl".to_string(),
        TokenKind::Importarl => "importarl".to_string(),
        TokenKind::ParaCada => "grijander".to_string(),
        TokenKind::En => "en".to_string(),
        TokenKind::Maparl => "maparl".to_string(),
        TokenKind::Externorl => "externorl".to_string(),
        TokenKind::Exportarl => "exportarl".to_string(),
        TokenKind::Ident(s) => s.clone(),
        TokenKind::IntLit(n) => n.to_string(),
        TokenKind::FloatLit(f) => f.to_string(),
        TokenKind::StringLit(s) => format!("\"{}\"", s),
        TokenKind::Plus => "+".to_string(),
        TokenKind::Minus => "-".to_string(),
        TokenKind::Star => "*".to_string(),
        TokenKind::Slash => "/".to_string(),
        TokenKind::Percent => "%".to_string(),
        TokenKind::Eq => "=".to_string(),
        TokenKind::EqEq => "==".to_string(),
        TokenKind::Bang => "!".to_string(),
        TokenKind::BangEq => "!=".to_string(),
        TokenKind::Lt => "<".to_string(),
        TokenKind::LtEq => "<=".to_string(),
        TokenKind::Gt => ">".to_string(),
        TokenKind::GtEq => ">=".to_string(),
        TokenKind::AndAnd => "&&".to_string(),
        TokenKind::OrOr => "||".to_string(),
        TokenKind::Arrow => "->".to_string(),
        TokenKind::LParen => "(".to_string(),
        TokenKind::RParen => ")".to_string(),
        TokenKind::LBrace => "{".to_string(),
        TokenKind::RBrace => "}".to_string(),
        TokenKind::LBracket => "[".to_string(),
        TokenKind::RBracket => "]".to_string(),
        TokenKind::Comma => ",".to_string(),
        TokenKind::Colon => ":".to_string(),
        TokenKind::Semicolon => ";".to_string(),
        TokenKind::Dot => ".".to_string(),
        TokenKind::Eof => "fin de archivo".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::tokenize;

    fn parse_src(src: &str) -> Program {
        let tokens = tokenize(src).expect("error léxico inesperado");
        parse(&tokens).expect("error de parseo inesperado")
    }

    #[test]
    fn test_fizzbuzz() {
        let src = r#"
            pecador fizzbuzz(n: enterorl) {
                fistro i: enterorl = 1;
                kandemor (i <= n) {
                    tedacuen (i % 15 == 0) {
                        jarl("FizzBuzz");
                    } sinorl tedacuen (i % 3 == 0) {
                        jarl("Fizz");
                    } sinorl tedacuen (i % 5 == 0) {
                        jarl("Buzz");
                    } sinorl {
                        jarl(i);
                    }
                    i = i + 1;
                }
            }
        "#;
        let prog = parse_src(src);
        assert_eq!(prog.functions.len(), 1);
        let func = &prog.functions[0];
        assert_eq!(func.name, "fizzbuzz");
        assert_eq!(func.params.len(), 1);
        assert_eq!(func.return_type.ty, Type::Nadarl);
        assert_eq!(func.body.stmts.len(), 2);
        assert!(matches!(func.body.stmts[1].kind, StmtKind::While { .. }));
    }

    #[test]
    fn test_fibonacci() {
        let src = r#"
            pecador fib(n: enterorl) -> enterorl {
                tedacuen (n <= 1) {
                    taluegolucas n;
                }
                taluegolucas fib(n - 1) + fib(n - 2);
            }
        "#;
        let prog = parse_src(src);
        let func = &prog.functions[0];
        assert_eq!(func.name, "fib");
        assert_eq!(func.return_type.ty, Type::Enterorl);
        assert_eq!(func.body.stmts.len(), 2);
        assert!(matches!(
            func.body.stmts[1].kind,
            StmtKind::Return(Some(Expr {
                kind: ExprKind::Binary {
                    op: BinOp::Add,
                    ..
                },
                ..
            }))
        ));
    }

    #[test]
    fn test_lists_nested_and_indexing() {
        let src = r#"
            pecador matriz() -> [[enterorl]] {
                porlagloria vacia: [enterorl] = [];
                fistro m: [[enterorl]] = [[1, 2], [3, 4]];
                m[0][1] = 99;
                fistro elem = m[1][0];
                taluegolucas m;
            }
        "#;
        let prog = parse_src(src);
        let func = &prog.functions[0];
        assert_eq!(
            func.return_type.ty,
            Type::Lista(Box::new(Type::Lista(Box::new(Type::Enterorl))))
        );
        assert_eq!(func.body.stmts.len(), 5);
        assert!(matches!(
            func.body.stmts[0].kind,
            StmtKind::VarDecl { is_const: true, .. }
        ));
        assert!(matches!(
            func.body.stmts[2].kind,
            StmtKind::Assign {
                target: AssignTarget::Index { .. },
                ..
            }
        ));
    }

    #[test]
    fn test_try_catch_and_throw() {
        let src = r#"
            pecador peligro() {
                alataquerl {
                    nopuedor("¡Fistro de error!");
                } cuidadorl (err) {
                    jarl(err);
                    quietorl;
                    siguejarl;
                    taluegolucas;
                }
            }
        "#;
        let prog = parse_src(src);
        let stmt = &prog.functions[0].body.stmts[0];
        match &stmt.kind {
            StmtKind::TryCatch {
                try_block,
                err_name,
                catch_block,
            } => {
                assert_eq!(err_name, "err");
                assert!(matches!(try_block.stmts[0].kind, StmtKind::Throw(_)));
                assert_eq!(catch_block.stmts.len(), 4);
                assert!(matches!(catch_block.stmts[1].kind, StmtKind::Break));
                assert!(matches!(catch_block.stmts[2].kind, StmtKind::Continue));
                assert!(matches!(catch_block.stmts[3].kind, StmtKind::Return(None)));
            }
            other => panic!("esperaba TryCatch, obtuve {:?}", other),
        }
    }

    #[test]
    fn test_pratt_precedence() {
        let src = r#"
            pecador calc() -> booleanorl {
                taluegolucas !sirl || -1 + 2 * 3 == 5 && 10 - 3 - 2 > 4;
            }
        "#;
        let prog = parse_src(src);
        let StmtKind::Return(Some(expr)) = &prog.functions[0].body.stmts[0].kind else {
            panic!("esperaba Return");
        };

        // Nivel superior: Or (`!sirl || (...)`)
        let ExprKind::Binary {
            op: BinOp::Or,
            left: or_left,
            right: or_right,
        } = &expr.kind
        else {
            panic!("esperaba BinOp::Or en la raíz, obtuve {:?}", expr.kind);
        };

        assert!(matches!(
            or_left.kind,
            ExprKind::Unary {
                op: UnaryOp::Not,
                ..
            }
        ));

        // Derecha del || debe ser &&
        let ExprKind::Binary {
            op: BinOp::And,
            left: and_left,
            right: and_right,
        } = &or_right.kind
        else {
            panic!("esperaba BinOp::And");
        };

        // Izquierda del &&: (-1 + (2 * 3)) == 5
        let ExprKind::Binary {
            op: BinOp::Eq,
            left: eq_left,
            ..
        } = &and_left.kind
        else {
            panic!("esperaba BinOp::Eq");
        };
        let ExprKind::Binary {
            op: BinOp::Add,
            left: add_left,
            right: add_right,
        } = &eq_left.kind
        else {
            panic!("esperaba BinOp::Add");
        };
        assert!(matches!(
            add_left.kind,
            ExprKind::Unary {
                op: UnaryOp::Neg,
                ..
            }
        ));
        assert!(matches!(
            add_right.kind,
            ExprKind::Binary { op: BinOp::Mul, .. }
        ));

        // Derecha del &&: ((10 - 3) - 2) > 4 (asociatividad izquierda de '-')
        let ExprKind::Binary {
            op: BinOp::Gt,
            left: gt_left,
            ..
        } = &and_right.kind
        else {
            panic!("esperaba BinOp::Gt");
        };
        let ExprKind::Binary {
            op: BinOp::Sub,
            left: sub_left,
            ..
        } = &gt_left.kind
        else {
            panic!("esperaba BinOp::Sub exterior");
        };
        assert!(matches!(
            sub_left.kind,
            ExprKind::Binary { op: BinOp::Sub, .. }
        ));
    }

    #[test]
    fn test_postfix_unary_and_error_recovery() {
        let src = r#"
            pecador prueba(a: [enterorl]) -> enterorl {
                taluegolucas -a[0];
            }
        "#;
        let prog = parse_src(src);
        let StmtKind::Return(Some(expr)) = &prog.functions[0].body.stmts[0].kind else {
            panic!("esperaba Return");
        };
        assert!(matches!(
            expr.kind,
            ExprKind::Unary {
                op: UnaryOp::Neg,
                ref operand,
            } if matches!(operand.kind, ExprKind::Index { .. })
        ));

        // Recuperación de múltiples errores en un mismo bloque
        let bad_src = r#"
            pecador rota() {
                fistro = 1;
                fistro ok: enterorl = 2;
                1 + 2 = 3;
            }
        "#;
        let tokens = tokenize(bad_src).expect("lex ok");
        let errs = parse(&tokens).unwrap_err();
        assert_eq!(errs.len(), 2);
        assert_eq!(errs[0].code, "E0112");
        assert_eq!(errs[1].code, "E0122");
    }

    #[test]
    fn test_classes_inheritance_constructors_and_dot_chaining() {
        let src = r#"
            condemor Animal {
                nombre: textorl;

                parirl(yorl, nombre: textorl) {
                    yorl.nombre = nombre;
                }

                pecador hablar(yorl) -> textorl {
                    taluegolucas yorl.nombre;
                }
            }

            condemor Perro paparl Animal {
                pecador ladrar(yorl) {
                    jarl(paparl.hablar());
                }

                raza: textorl;

                parirl(yorl, nombre: textorl, raza: textorl) {
                    paparl.parirl(nombre);
                    yorl.raza = raza;
                }
            }

            pecador principal() {
                fistro p: Perro = Perro("Toby", "Podenco");
                fistro manada: [Perro] = [p];
                jarl(manada[0].hablar());
                p.ladrar();
            }
        "#;

        let prog = parse_src(src);
        assert_eq!(prog.classes.len(), 2);
        assert_eq!(prog.functions.len(), 1);

        let animal = &prog.classes[0];
        assert_eq!(animal.name, "Animal");
        assert!(animal.parent.is_none());
        assert_eq!(animal.fields.len(), 1);
        assert_eq!(animal.fields[0].name, "nombre");
        assert_eq!(animal.fields[0].ty.ty, Type::Textorl);
        let animal_ctor = animal.constructor.as_ref().expect("debería tener parirl");
        assert_eq!(animal_ctor.params.len(), 1);
        assert_eq!(animal_ctor.params[0].name, "nombre");
        assert!(matches!(
            animal_ctor.body.stmts[0].kind,
            StmtKind::Assign {
                target: AssignTarget::Field {
                    object: Expr { kind: ExprKind::SelfRef, .. },
                    ref field,
                    ..
                },
                ..
            } if field == "nombre"
        ));
        assert_eq!(animal.methods.len(), 1);
        assert_eq!(animal.methods[0].name, "hablar");
        assert!(animal.methods[0].params.is_empty());
        assert_eq!(animal.methods[0].return_type.ty, Type::Textorl);

        let perro = &prog.classes[1];
        assert_eq!(perro.name, "Perro");
        assert_eq!(perro.parent.as_ref().map(|(p, _)| p.as_str()), Some("Animal"));
        assert_eq!(perro.fields.len(), 1);
        assert_eq!(perro.fields[0].name, "raza");
        assert_eq!(perro.methods.len(), 1);
        assert_eq!(perro.methods[0].name, "ladrar");
        assert_eq!(perro.methods[0].return_type.ty, Type::Nadarl);
        let StmtKind::Expr(Expr {
            kind: ExprKind::Call { args, .. },
            ..
        }) = &perro.methods[0].body.stmts[0].kind
        else {
            panic!("esperaba llamada a jarl(paparl.hablar())");
        };
        assert!(matches!(
            args[0].kind,
            ExprKind::MethodCall {
                ref object,
                ref method,
                ..
            } if matches!(object.kind, ExprKind::SuperRef) && method == "hablar"
        ));

        let perro_ctor = perro.constructor.as_ref().expect("debería tener parirl");
        assert_eq!(perro_ctor.params.len(), 2);
        assert!(matches!(
            perro_ctor.body.stmts[0].kind,
            StmtKind::Expr(Expr {
                kind: ExprKind::MethodCall {
                    ref object,
                    ref method,
                    ref args,
                    ..
                },
                ..
            }) if matches!(object.kind, ExprKind::SuperRef)
                && method == "parirl"
                && args.len() == 1
        ));

        let principal = &prog.functions[0];
        assert_eq!(principal.name, "principal");
        assert!(matches!(
            principal.body.stmts[0].kind,
            StmtKind::VarDecl {
                ty: Some(TypeExpr { ty: Type::Class(ref cls), .. }),
                init: Expr {
                    kind: ExprKind::Call { ref callee, ref args, .. },
                    ..
                },
                ..
            } if cls == "Perro" && callee == "Perro" && args.len() == 2
        ));
        assert!(matches!(
            principal.body.stmts[1].kind,
            StmtKind::VarDecl {
                ty: Some(TypeExpr { ty: Type::Lista(ref inner), .. }),
                ..
            } if matches!(**inner, Type::Class(ref cls) if cls == "Perro")
        ));
        assert!(matches!(
            principal.body.stmts[2].kind,
            StmtKind::Expr(Expr {
                kind: ExprKind::Call { ref args, .. },
                ..
            }) if matches!(
                args[0].kind,
                ExprKind::MethodCall {
                    ref object,
                    ref method,
                    ..
                } if matches!(object.kind, ExprKind::Index { .. }) && method == "hablar"
            )
        ));
    }

    #[test]
    fn test_class_optional_yorl_and_duplicate_constructor_error() {
        let ok_src = r#"
            condemor Caja {
                valor: enterorl;
                parirl() {
                    yorl.valor = 0;
                }
                pecador get() -> enterorl {
                    taluegolucas yorl.valor;
                }
            }
        "#;
        let prog = parse_src(ok_src);
        assert_eq!(prog.classes.len(), 1);
        assert!(prog.classes[0].constructor.is_some());
        assert_eq!(prog.classes[0].methods.len(), 1);

        let dup_src = r#"
            condemor Doble {
                parirl() {}
                parirl(x: enterorl) {}
            }
        "#;
        let tokens = tokenize(dup_src).expect("lex ok");
        let errs = parse(&tokens).unwrap_err();
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, "E0134");
    }

    #[test]
    fn test_importarl_grijander_and_maparl() {
        let src = r#"
            importarl "utils.cqt";
            importarl "./mates/extra.cqt";

            pecador probar_nuevos(items: [enterorl], tabla: maparl[textorl, enterorl]) {
                fistro vacio: maparl[textorl, booleanorl] = maparl();
                fistro edades: maparl[textorl, enterorl] = maparl("chiquito": 70, "lucas": 42);

                grijander (x en items) {
                    jarl(x);
                }

                grijander clave en edades {
                    jarl(clave);
                }
            }
        "#;
        let prog = parse_src(src);
        assert_eq!(prog.imports.len(), 2);
        assert_eq!(prog.imports[0].path, "utils.cqt");
        assert_eq!(prog.imports[1].path, "./mates/extra.cqt");

        assert_eq!(prog.functions.len(), 1);
        let func = &prog.functions[0];
        assert_eq!(func.params.len(), 2);
        assert_eq!(
            func.params[1].ty.ty,
            Type::Map(Box::new(Type::Textorl), Box::new(Type::Enterorl))
        );

        assert_eq!(func.body.stmts.len(), 4);

        // maparl() vacío
        assert!(matches!(
            &func.body.stmts[0].kind,
            StmtKind::VarDecl {
                ty: Some(TypeExpr {
                    ty: Type::Map(k, v),
                    ..
                }),
                init: Expr {
                    kind: ExprKind::MapLit(entries),
                    ..
                },
                ..
            } if **k == Type::Textorl && **v == Type::Booleanorl && entries.is_empty()
        ));

        // maparl("chiquito": 70, "lucas": 42)
        assert!(matches!(
            &func.body.stmts[1].kind,
            StmtKind::VarDecl {
                init: Expr {
                    kind: ExprKind::MapLit(entries),
                    ..
                },
                ..
            } if entries.len() == 2
        ));

        // grijander (x en items)
        assert!(matches!(
            &func.body.stmts[2].kind,
            StmtKind::ForIn {
                var_name,
                iterable: Expr { kind: ExprKind::Ident(iter_name), .. },
                ..
            } if var_name == "x" && iter_name == "items"
        ));

        // grijander clave en edades (sin paréntesis)
        assert!(matches!(
            &func.body.stmts[3].kind,
            StmtKind::ForIn {
                var_name,
                iterable: Expr { kind: ExprKind::Ident(iter_name), .. },
                ..
            } if var_name == "clave" && iter_name == "edades"
        ));
    }

    #[test]
    fn test_importarl_and_maparl_error_cases() {
        let bad_src = r#"
            importarl 123;
            pecador f(m: maparl[textorl enterorl]) {}
            pecador g() {
                fistro x = maparl("a" 1);
            }
        "#;
        let tokens = tokenize(bad_src).expect("lex ok");
        let errs = parse(&tokens).unwrap_err();
        assert_eq!(errs.len(), 3);
        assert_eq!(errs[0].code, "E0140");
        assert_eq!(errs[1].code, "E0142");
        assert_eq!(errs[2].code, "E0149");
    }

    #[test]
    fn test_externorl_and_exportarl() {
        let src = r#"
            externorl pecador sqrt(x: decimarl) -> decimarl;
            externorl pecador log_nada();

            exportarl pecador suma(a: enterorl, b: enterorl) -> enterorl {
                taluegolucas a + b;
            }

            pecador interna() {
                jarl("hola");
            }
        "#;
        let prog = parse_src(src);

        assert_eq!(prog.externs.len(), 2);
        assert_eq!(prog.externs[0].name, "sqrt");
        assert_eq!(prog.externs[0].params.len(), 1);
        assert_eq!(prog.externs[0].params[0].name, "x");
        assert_eq!(prog.externs[0].params[0].ty.ty, Type::Decimarl);
        assert_eq!(prog.externs[0].return_type.ty, Type::Decimarl);

        assert_eq!(prog.externs[1].name, "log_nada");
        assert!(prog.externs[1].params.is_empty());
        assert_eq!(prog.externs[1].return_type.ty, Type::Nadarl);

        assert_eq!(prog.functions.len(), 2);
        assert_eq!(prog.functions[0].name, "suma");
        assert!(prog.functions[0].is_exported);
        assert_eq!(prog.functions[0].params.len(), 2);
        assert_eq!(prog.functions[0].return_type.ty, Type::Enterorl);

        assert_eq!(prog.functions[1].name, "interna");
        assert!(!prog.functions[1].is_exported);

        let bad_src = r#"
            exportarl fistro x = 1;
            pecador ok() {}
        "#;
        let tokens = tokenize(bad_src).expect("lex ok");
        let errs = parse(&tokens).unwrap_err();
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].code, "E0101");
    }
}
