use std::collections::{HashMap, HashSet};

use crate::ast::{
    AssignTarget, BinOp, Block, ClassDecl, ConstructorDecl, ElseBranch, Expr, ExprKind, FuncDecl,
    MethodDecl, Param, Program, Stmt, StmtKind, Type, TypeExpr, UnaryOp,
};
use crate::diagnostic::Diagnostic;
use crate::span::Span;

#[derive(Debug, Clone)]
pub struct FuncSig {
    pub params: Vec<Type>,
    pub return_type: Type,
}

#[derive(Debug, Clone)]
pub struct ClassInfo {
    pub name: String,
    pub parent: Option<String>,
    /// Todos los campos efectivos en orden (primero los heredados del padre, luego los propios)
    pub all_fields: Vec<(String, Type)>,
    pub constructor_params: Vec<Type>,
    /// Métodos efectivos (propios + heredados): nombre -> (params, return_type, defining_class)
    pub methods: HashMap<String, (Vec<Type>, Type, String)>,
}

#[derive(Debug, Clone, Default)]
pub struct TypeInfo {
    /// Tipo resuelto para cada expresión, indexado por `(expr.span.start, expr.span.end)`
    pub expr_types: HashMap<(usize, usize), Type>,
    /// Tipo resuelto para cada StmtKind::VarDecl, indexado por `(stmt.span.start, stmt.span.end)`
    pub var_types: HashMap<(usize, usize), Type>,
    /// Firmas de funciones definidas por el usuario o externas
    pub functions: HashMap<String, FuncSig>,
    /// Firmas de funciones externas declaradas con `externorl` (ABI C)
    pub externs: HashMap<String, FuncSig>,
    /// Información semántica de clases definidas por el usuario
    pub classes: HashMap<String, ClassInfo>,
}

#[derive(Debug, Clone)]
struct VarEntry {
    ty: Type,
    is_const: bool,
}

const BUILTIN_NAMES: &[&str] = &[
    "jarl",
    "escucharl",
    "a_textorl",
    "a_enterorl",
    "a_decimarl",
    "largorl",
    "empujarl",
    "sacarl",
    "tiene",
    "quitarl",
    "claves",
    "leer_ficherorl",
    "escribir_ficherorl",
    "anadir_ficherorl",
    "existe_ficherorl",
    "borrar_ficherorl",
    "traepacarl",
    "entornorl",
    "tiempo_ms",
    "acostarl",
    "partirl",
    "tienerl",
    "reemplazarl",
    "recortarl",
    "granderl",
    "chicorl",
    "ejecutarl",
    "leer_mmio",
    "escribir_mmio",
];

fn is_builtin(name: &str) -> bool {
    BUILTIN_NAMES.contains(&name)
}

fn contains_unknown(ty: &Type) -> bool {
    match ty {
        Type::Unknown => true,
        Type::Lista(inner) => contains_unknown(inner),
        Type::Map(k, v) => contains_unknown(k) || contains_unknown(v),
        _ => false,
    }
}

fn contains_nadarl(ty: &Type) -> bool {
    match ty {
        Type::Nadarl => true,
        Type::Lista(inner) => contains_nadarl(inner),
        Type::Map(k, v) => contains_nadarl(k) || contains_nadarl(v),
        _ => false,
    }
}

fn find_invalid_map_key(ty: &Type) -> Option<&Type> {
    match ty {
        Type::Lista(inner) => find_invalid_map_key(inner),
        Type::Map(k, v) => {
            if !matches!(k.as_ref(), Type::Textorl | Type::Enterorl) {
                Some(k.as_ref())
            } else {
                find_invalid_map_key(v)
            }
        }
        _ => None,
    }
}

fn is_primitive_eq_type(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Enterorl | Type::Decimarl | Type::Textorl | Type::Booleanorl
    )
}

fn is_numeric_type(ty: &Type) -> bool {
    matches!(ty, Type::Enterorl | Type::Decimarl)
}

fn is_ffi_param_type(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Enterorl | Type::Decimarl | Type::Booleanorl | Type::Textorl
    )
}

fn is_ffi_return_type(ty: &Type) -> bool {
    is_ffi_param_type(ty) || matches!(ty, Type::Nadarl)
}

fn is_jarl_printable(ty: &Type) -> bool {
    match ty {
        Type::Enterorl | Type::Decimarl | Type::Textorl | Type::Booleanorl => true,
        Type::Lista(inner) => matches!(
            inner.as_ref(),
            Type::Enterorl | Type::Decimarl | Type::Textorl | Type::Booleanorl
        ),
        _ => false,
    }
}

fn binop_symbol(op: BinOp) -> &'static str {
    match op {
        BinOp::Add => "+",
        BinOp::Sub => "-",
        BinOp::Mul => "*",
        BinOp::Div => "/",
        BinOp::Mod => "%",
        BinOp::Eq => "==",
        BinOp::Neq => "!=",
        BinOp::Lt => "<",
        BinOp::Lte => "<=",
        BinOp::Gt => ">",
        BinOp::Gte => ">=",
        BinOp::And => "&&",
        BinOp::Or => "||",
    }
}

/// Analiza semánticamente y comprueba los tipos de un programa ChiquitoRL (exige `principal`).
pub fn check(program: &Program) -> Result<TypeInfo, Vec<Diagnostic>> {
    check_program(program, true)
}

/// Analiza semánticamente y comprueba los tipos de una librería ChiquitoRL (no exige `principal`).
pub fn check_library(program: &Program) -> Result<TypeInfo, Vec<Diagnostic>> {
    check_program(program, false)
}

fn check_program(program: &Program, require_principal: bool) -> Result<TypeInfo, Vec<Diagnostic>> {
    let mut checker = Checker::new();
    let valid_classes = checker.collect_classes(program);
    checker.collect_externs(program);
    checker.collect_functions(program, require_principal);

    for cls in valid_classes {
        checker.check_class(cls);
    }
    for func in &program.functions {
        checker.check_function(func);
    }

    if checker.diagnostics.is_empty() {
        Ok(checker.type_info)
    } else {
        Err(checker.diagnostics)
    }
}

struct Checker {
    type_info: TypeInfo,
    scopes: Vec<HashMap<String, VarEntry>>,
    diagnostics: Vec<Diagnostic>,
    current_return_type: Type,
    loop_depth: usize,
    current_class: Option<String>,
    in_constructor: bool,
}

impl Checker {
    fn new() -> Self {
        Self {
            type_info: TypeInfo::default(),
            scopes: Vec::new(),
            diagnostics: Vec::new(),
            current_return_type: Type::Nadarl,
            loop_depth: 0,
            current_class: None,
            in_constructor: false,
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn lookup_var(&self, name: &str) -> Option<&VarEntry> {
        self.scopes.iter().rev().find_map(|scope| scope.get(name))
    }

    fn declare_var(&mut self, name: &str, ty: Type, is_const: bool, span: Span) {
        if let Some(scope) = self.scopes.last_mut() {
            if scope.contains_key(name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0203",
                        format!(
                            "¡Quietorl pecador! La variable `{}` ya está declarada en este ámbito.",
                            name
                        ),
                        span,
                    )
                    .with_label(format!("`{}` ya existe aquí, fistro", name))
                    .with_note("Cambia el nombre o usa un bloque `{ ... }` distinto si quieres ocultarla."),
                );
                return;
            }
            scope.insert(name.to_string(), VarEntry { ty, is_const });
        }
    }

    fn find_unknown_class<'a>(&self, ty: &'a Type) -> Option<&'a str> {
        match ty {
            Type::Class(name) => {
                if self.type_info.classes.contains_key(name.as_str()) {
                    None
                } else {
                    Some(name.as_str())
                }
            }
            Type::Lista(inner) => self.find_unknown_class(inner),
            Type::Map(k, v) => self
                .find_unknown_class(k)
                .or_else(|| self.find_unknown_class(v)),
            _ => None,
        }
    }

    fn validate_type_ref(&mut self, ty: &Type, span: Span, allow_nadarl: bool, context: &str) -> bool {
        if contains_unknown(ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0215",
                    format!(
                        "¡No puedor! {} no puede tener tipo `{}`.",
                        context,
                        ty.display_name()
                    ),
                    span,
                )
                .with_label("tipo desconocido")
                .with_note("Usa un tipo concreto como `enterorl`, `decimarl`, `textorl`, `booleanorl`, `[T]`, `maparl[K, V]` o una clase `condemor`."),
            );
            return false;
        }

        if let Some(bad_key) = find_invalid_map_key(ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0215",
                    format!(
                        "¡Quietorl! {} usa `maparl` con clave `{}`, pero solo se permiten claves `textorl` o `enterorl`.",
                        context,
                        bad_key.display_name()
                    ),
                    span,
                )
                .with_label(format!("clave `{}` no permitida en `maparl`", bad_key.display_name()))
                .with_note("Usa `maparl[textorl, V]` o `maparl[enterorl, V]`."),
            );
            return false;
        }

        if allow_nadarl {
            if *ty != Type::Nadarl && contains_nadarl(ty) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0215",
                        format!(
                            "¡Fistro! El tipo de retorno `{}` no es válido.",
                            ty.display_name()
                        ),
                        span,
                    )
                    .with_label("tipo de retorno inválido")
                    .with_note("Las listas y diccionarios no pueden contener `nadarl`."),
                );
                return false;
            }
        } else if contains_nadarl(ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0215",
                    format!(
                        "¡No puedor! {} no puede tener tipo `{}`.",
                        context,
                        ty.display_name()
                    ),
                    span,
                )
                .with_label("tipo inválido aquí")
                .with_note("Usa un tipo concreto como `enterorl`, `decimarl`, `textorl`, `booleanorl`, `[T]`, `maparl[K, V]` o una clase `condemor`."),
            );
            return false;
        }

        if let Some(missing_cls) = self.find_unknown_class(ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0215",
                    format!(
                        "¡Cobarde! El tipo `{}` no existe; no conozco ningún `condemor` llamado `{}`.",
                        ty.display_name(),
                        missing_cls
                    ),
                    span,
                )
                .with_label(format!("clase `{}` no definida", missing_cls))
                .with_note("Declara la clase con `condemor` antes de usarla como tipo."),
            );
            return false;
        }

        true
    }

    fn is_subclass_of(&self, child: &str, ancestor: &str) -> bool {
        if child == ancestor {
            return true;
        }
        let mut current = child;
        let max_steps = self.type_info.classes.len() + 1;
        for _ in 0..max_steps {
            let Some(info) = self.type_info.classes.get(current) else {
                return false;
            };
            let Some(parent) = &info.parent else {
                return false;
            };
            if parent == ancestor {
                return true;
            }
            current = parent.as_str();
        }
        false
    }

    fn is_assignable(&self, expected: &Type, actual: &Type) -> bool {
        if expected == actual {
            return true;
        }
        match (expected, actual) {
            (Type::Class(exp_cls), Type::Class(act_cls)) => {
                self.is_subclass_of(act_cls, exp_cls)
            }
            _ => false,
        }
    }

    fn common_type(&self, a: &Type, b: &Type) -> Option<Type> {
        if a == b {
            return Some(a.clone());
        }
        match (a, b) {
            (Type::Class(ca), Type::Class(cb)) => {
                let mut ancestors_a = HashSet::new();
                let mut curr = Some(ca.as_str());
                let max_steps = self.type_info.classes.len() + 1;
                for _ in 0..max_steps {
                    let Some(name) = curr else {
                        break;
                    };
                    if !ancestors_a.insert(name) {
                        break;
                    }
                    curr = self
                        .type_info
                        .classes
                        .get(name)
                        .and_then(|info| info.parent.as_deref());
                }

                let mut curr_b = Some(cb.as_str());
                let mut seen_b = HashSet::new();
                for _ in 0..max_steps {
                    let Some(name) = curr_b else {
                        break;
                    };
                    if ancestors_a.contains(name) {
                        return Some(Type::Class(name.to_string()));
                    }
                    if !seen_b.insert(name) {
                        break;
                    }
                    curr_b = self
                        .type_info
                        .classes
                        .get(name)
                        .and_then(|info| info.parent.as_deref());
                }
                None
            }
            _ => None,
        }
    }

    fn collect_classes<'a>(&mut self, program: &'a Program) -> Vec<&'a ClassDecl> {
        let mut raw_classes: HashMap<&str, &'a ClassDecl> = HashMap::new();
        let mut unique_classes: Vec<&'a ClassDecl> = Vec::new();

        for cls in &program.classes {
            if is_builtin(&cls.name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0201",
                        format!(
                            "¡Por la gloria de mi madre! No puedes llamar `{}` a un `condemor` porque ya es una función integrada.",
                            cls.name
                        ),
                        cls.name_span,
                    )
                    .with_label("nombre reservado para una función del sistema")
                    .with_note("Elige otro nombre más chiquitistán para tu clase `condemor`."),
                );
                continue;
            }

            if raw_classes.contains_key(cls.name.as_str()) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0201",
                        format!(
                            "¡Acaparaor! Ya existe otro `condemor` llamado `{}`.",
                            cls.name
                        ),
                        cls.name_span,
                    )
                    .with_label(format!("clase `{}` duplicada", cls.name))
                    .with_note("En ChiquitoRL cada `condemor` debe tener un nombre único."),
                );
                continue;
            }

            raw_classes.insert(cls.name.as_str(), cls);
            unique_classes.push(cls);
            // Pre-registrar el nombre para que `find_unknown_class` reconozca todas las clases declaradas.
            self.type_info.classes.insert(
                cls.name.clone(),
                ClassInfo {
                    name: cls.name.clone(),
                    parent: None,
                    all_fields: Vec::new(),
                    constructor_params: Vec::new(),
                    methods: HashMap::new(),
                },
            );
        }

        // Validar padres y detectar herencia circular.
        let mut cyclic_classes: HashSet<&str> = HashSet::new();
        for cls in &unique_classes {
            let Some((parent_name, parent_span)) = &cls.parent else {
                continue;
            };
            if !raw_classes.contains_key(parent_name.as_str()) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0216",
                        format!(
                            "¡No puedor! La clase `{}` hereda con `paparl` de `{}`, pero esa clase no existe.",
                            cls.name, parent_name
                        ),
                        *parent_span,
                    )
                    .with_label(format!("clase padre `{}` no definida", parent_name))
                    .with_note("Declara la clase padre con `condemor` o revisa el nombre tras `paparl`."),
                );
                continue;
            }

            let mut curr = parent_name.as_str();
            let mut visited = HashSet::new();
            while let Some(p_decl) = raw_classes.get(curr) {
                if curr == cls.name {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0216",
                            format!(
                                "¡Quietorl! Herencia circular detectada: `{}` hereda de sí misma con `paparl`.",
                                cls.name
                            ),
                            *parent_span,
                        )
                        .with_label("ciclo en la jerarquía de herencia")
                        .with_note("La relación `paparl` debe formar una jerarquía acíclica."),
                    );
                    cyclic_classes.insert(cls.name.as_str());
                    break;
                }
                if !visited.insert(curr) {
                    break;
                }
                match &p_decl.parent {
                    Some((next_p, _)) if raw_classes.contains_key(next_p.as_str()) => {
                        curr = next_p.as_str();
                    }
                    _ => break,
                }
            }
        }

        // Resolver clases en orden topológico (padre antes que hijo).
        let mut resolved_state: HashMap<&str, bool> = HashMap::new();
        for cls in &unique_classes {
            self.resolve_class_info(cls.name.as_str(), &raw_classes, &cyclic_classes, &mut resolved_state);
        }

        unique_classes
    }

    fn resolve_class_info<'a>(
        &mut self,
        name: &'a str,
        raw_classes: &HashMap<&'a str, &'a ClassDecl>,
        cyclic_classes: &HashSet<&'a str>,
        resolved_state: &mut HashMap<&'a str, bool>,
    ) {
        if resolved_state.contains_key(name) {
            return;
        }
        resolved_state.insert(name, false);

        let cls = raw_classes[name];
        let valid_parent: Option<&'a str> = cls.parent.as_ref().and_then(|(p_name, _)| {
            if raw_classes.contains_key(p_name.as_str())
                && !cyclic_classes.contains(name)
                && !cyclic_classes.contains(p_name.as_str())
            {
                Some(p_name.as_str())
            } else {
                None
            }
        });

        if let Some(p_name) = valid_parent {
            self.resolve_class_info(p_name, raw_classes, cyclic_classes, resolved_state);
        }

        let parent_info = valid_parent.and_then(|p| self.type_info.classes.get(p).cloned());

        let mut all_fields: Vec<(String, Type)> = parent_info
            .as_ref()
            .map(|p| p.all_fields.clone())
            .unwrap_or_default();
        let mut seen_fields: HashSet<String> =
            all_fields.iter().map(|(fname, _)| fname.clone()).collect();

        for field in &cls.fields {
            let valid_ty = self.validate_type_ref(
                &field.ty.ty,
                field.ty.span,
                false,
                &format!("El campo `{}` de `{}`", field.name, cls.name),
            );
            let field_ty = if valid_ty {
                field.ty.ty.clone()
            } else {
                Type::Unknown
            };

            if seen_fields.contains(&field.name) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0217",
                        format!(
                            "¡Acaparaor! La clase `{}` redeclara el campo `{}`, que ya existe en la clase o en su padre.",
                            cls.name, field.name
                        ),
                        field.span,
                    )
                    .with_label(format!("campo `{}` duplicado o heredado", field.name))
                    .with_note("Los campos heredados no pueden redeclararse en la subclase."),
                );
            } else {
                seen_fields.insert(field.name.clone());
                all_fields.push((field.name.clone(), field_ty));
            }
        }

        let mut constructor_params = Vec::new();
        if let Some(ctor) = &cls.constructor {
            for param in &ctor.params {
                let valid_ty = self.validate_type_ref(
                    &param.ty.ty,
                    param.ty.span,
                    false,
                    &format!("El parámetro `{}` de `parirl` en `{}`", param.name, cls.name),
                );
                constructor_params.push(if valid_ty {
                    param.ty.ty.clone()
                } else {
                    Type::Unknown
                });
            }
        }

        let mut methods: HashMap<String, (Vec<Type>, Type, String)> = parent_info
            .as_ref()
            .map(|p| p.methods.clone())
            .unwrap_or_default();
        let mut own_methods: HashSet<String> = HashSet::new();

        for method in &cls.methods {
            if !own_methods.insert(method.name.clone()) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0201",
                        format!(
                            "¡Acaparaor! La clase `{}` declara el método `{}` más de una vez.",
                            cls.name, method.name
                        ),
                        method.name_span,
                    )
                    .with_label(format!("método `{}` duplicado", method.name))
                    .with_note("Cada método dentro de un `condemor` debe tener un nombre único."),
                );
                continue;
            }

            let mut param_tys = Vec::with_capacity(method.params.len());
            for param in &method.params {
                let valid_ty = self.validate_type_ref(
                    &param.ty.ty,
                    param.ty.span,
                    false,
                    &format!("El parámetro `{}` del método `{}`", param.name, method.name),
                );
                param_tys.push(if valid_ty {
                    param.ty.ty.clone()
                } else {
                    Type::Unknown
                });
            }

            let valid_ret = self.validate_type_ref(
                &method.return_type.ty,
                method.return_type.span,
                true,
                &format!("El retorno del método `{}`", method.name),
            );
            let ret_ty = if valid_ret {
                method.return_type.ty.clone()
            } else {
                Type::Unknown
            };

            if let Some((parent_params, parent_ret, parent_definer)) = methods.get(&method.name) {
                if *parent_params != param_tys || *parent_ret != ret_ty {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0216",
                            format!(
                                "¡Quietorl! El método `{}` en `{}` sobrescribe al de `{}` con firma incompatible.",
                                method.name, cls.name, parent_definer
                            ),
                            method.name_span,
                        )
                        .with_label("firma incompatible al sobrescribir método")
                        .with_note("Los parámetros y el tipo de retorno deben coincidir exactamente con el método del padre."),
                    );
                    continue;
                }
            }

            methods.insert(method.name.clone(), (param_tys, ret_ty, cls.name.clone()));
        }

        self.type_info.classes.insert(
            cls.name.clone(),
            ClassInfo {
                name: cls.name.clone(),
                parent: valid_parent.map(str::to_string),
                all_fields,
                constructor_params,
                methods,
            },
        );
        resolved_state.insert(name, true);
    }

    fn check_callable_name_available(&mut self, name: &str, span: Span, decl_kind: &str) -> bool {
        if is_builtin(name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0201",
                    format!(
                        "¡Por la gloria de mi madre! No puedes llamar `{}` a un `{}` porque ya es una función integrada.",
                        name, decl_kind
                    ),
                    span,
                )
                .with_label("nombre reservado para una función del sistema")
                .with_note(format!("Elige otro nombre más chiquitistán para tu `{}`.", decl_kind)),
            );
            return false;
        }

        if self.type_info.classes.contains_key(name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0201",
                    format!(
                        "¡Por la gloria de mi madre! Ya existe un `condemor` llamado `{}`; no puedes declarar un `{}` con el mismo nombre.",
                        name, decl_kind
                    ),
                    span,
                )
                .with_label(format!("colisión con la clase `{}`", name))
                .with_note("En ChiquitoRL las clases y funciones no pueden compartir nombre."),
            );
            return false;
        }

        if self.type_info.externs.contains_key(name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0201",
                    format!(
                        "¡Acaparaor! Ya existe un `externorl pecador` llamado `{}`.",
                        name
                    ),
                    span,
                )
                .with_label(format!("función externa `{}` duplicada", name))
                .with_note("En ChiquitoRL cada función `pecador` o `externorl pecador` debe tener un nombre único."),
            );
            return false;
        }

        if self.type_info.functions.contains_key(name) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0201",
                    format!(
                        "¡Acaparaor! Ya existe otro `pecador` llamado `{}`.",
                        name
                    ),
                    span,
                )
                .with_label(format!("función `{}` duplicada", name))
                .with_note("En ChiquitoRL cada `pecador` debe tener un nombre único."),
            );
            return false;
        }

        true
    }

    fn check_func_signature(
        &mut self,
        params: &[Param],
        return_type: &TypeExpr,
        ffi_origin: Option<&str>,
    ) -> FuncSig {
        for param in params {
            let valid = self.validate_type_ref(
                &param.ty.ty,
                param.ty.span,
                false,
                &format!("El parámetro `{}`", param.name),
            );
            if valid {
                if let Some(origin) = ffi_origin {
                    if !is_ffi_param_type(&param.ty.ty) {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0215",
                                format!(
                                    "¡No puedor! El parámetro `{}` de {} tiene tipo `{}`, que no es compatible con FFI C.",
                                    param.name,
                                    origin,
                                    param.ty.ty.display_name()
                                ),
                                param.ty.span,
                            )
                            .with_label("tipo no compatible con FFI C")
                            .with_note("En FFI C (`externorl` / `exportarl`), los parámetros solo pueden ser `enterorl`, `decimarl`, `booleanorl` o `textorl` (no listas, mapas ni clases)."),
                        );
                    }
                }
            }
        }

        let valid_ret = self.validate_type_ref(
            &return_type.ty,
            return_type.span,
            true,
            "El tipo de retorno",
        );
        if valid_ret {
            if let Some(origin) = ffi_origin {
                if !is_ffi_return_type(&return_type.ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0215",
                            format!(
                                "¡No puedor! El tipo de retorno `{}` de {} no es compatible con FFI C.",
                                return_type.ty.display_name(),
                                origin
                            ),
                            return_type.span,
                        )
                        .with_label("tipo de retorno no compatible con FFI C")
                        .with_note("En FFI C (`externorl` / `exportarl`), el retorno solo puede ser `enterorl`, `decimarl`, `booleanorl`, `textorl` o `nadarl` (no listas, mapas ni clases)."),
                    );
                }
            }
        }

        FuncSig {
            params: params.iter().map(|p| p.ty.ty.clone()).collect(),
            return_type: return_type.ty.clone(),
        }
    }

    fn collect_externs(&mut self, program: &Program) {
        for ext in &program.externs {
            if !self.check_callable_name_available(&ext.name, ext.name_span, "externorl pecador") {
                continue;
            }

            let origin = format!("la función externa `externorl pecador {}`", ext.name);
            let sig = self.check_func_signature(&ext.params, &ext.return_type, Some(&origin));
            self.type_info.externs.insert(ext.name.clone(), sig.clone());
            self.type_info.functions.insert(ext.name.clone(), sig);
        }
    }

    fn collect_functions(&mut self, program: &Program, require_principal: bool) {
        let mut principal_decl: Option<&FuncDecl> = None;

        for func in &program.functions {
            if !self.check_callable_name_available(&func.name, func.name_span, "pecador") {
                continue;
            }

            let ffi_origin = if func.is_exported {
                Some(format!("la función exportada `exportarl pecador {}`", func.name))
            } else {
                None
            };
            let sig = self.check_func_signature(
                &func.params,
                &func.return_type,
                ffi_origin.as_deref(),
            );
            self.type_info.functions.insert(func.name.clone(), sig);

            if func.name == "principal" {
                principal_decl = Some(func);
            }
        }

        if !require_principal {
            return;
        }

        match principal_decl {
            None => {
                let fallback_span = program
                    .functions
                    .first()
                    .map(|f| f.span)
                    .unwrap_or_default();
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0202",
                        "¡Cobarde! Falta la función `pecador principal()` en tu programa.",
                        fallback_span,
                    )
                    .with_label("no se encontró el punto de entrada `principal`")
                    .with_note("Define `pecador principal() -> enterorl { ... }` o `-> nadarl { ... }`."),
                );
            }
            Some(func) => {
                let valid_ret = matches!(func.return_type.ty, Type::Enterorl | Type::Nadarl);
                if !func.params.is_empty() || !valid_ret {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0202",
                            "¡Te da cuen! La función `principal` debe no tener parámetros y devolver `enterorl` o `nadarl`.",
                            func.name_span,
                        )
                        .with_label("firma incorrecta para `principal`")
                        .with_note("Usa `pecador principal() -> enterorl` o `pecador principal() -> nadarl`."),
                    );
                }
            }
        }
    }

    fn sanitize_param_type(&self, ty: &Type) -> Type {
        if contains_nadarl(ty)
            || contains_unknown(ty)
            || find_invalid_map_key(ty).is_some()
            || self.find_unknown_class(ty).is_some()
        {
            Type::Unknown
        } else {
            ty.clone()
        }
    }

    fn check_class(&mut self, cls: &ClassDecl) {
        self.current_class = Some(cls.name.clone());

        if let Some(ctor) = &cls.constructor {
            self.check_constructor(ctor);
        }
        for method in &cls.methods {
            self.check_method(method);
        }

        self.current_class = None;
    }

    fn check_constructor(&mut self, ctor: &ConstructorDecl) {
        self.current_return_type = Type::Nadarl;
        self.in_constructor = true;
        self.loop_depth = 0;
        self.push_scope();

        for param in &ctor.params {
            let param_ty = self.sanitize_param_type(&param.ty.ty);
            self.declare_var(&param.name, param_ty, false, param.span);
        }

        for stmt in &ctor.body.stmts {
            self.check_stmt(stmt);
        }

        self.pop_scope();
        self.in_constructor = false;
    }

    fn check_method(&mut self, method: &MethodDecl) {
        self.current_return_type = method.return_type.ty.clone();
        self.in_constructor = false;
        self.loop_depth = 0;
        self.push_scope();

        for param in &method.params {
            let param_ty = self.sanitize_param_type(&param.ty.ty);
            self.declare_var(&param.name, param_ty, false, param.span);
        }

        for stmt in &method.body.stmts {
            self.check_stmt(stmt);
        }

        self.pop_scope();
    }

    fn check_function(&mut self, func: &FuncDecl) {
        self.current_class = None;
        self.in_constructor = false;
        self.current_return_type = func.return_type.ty.clone();
        self.loop_depth = 0;
        self.push_scope();

        for param in &func.params {
            let param_ty = self.sanitize_param_type(&param.ty.ty);
            self.declare_var(&param.name, param_ty, false, param.span);
        }

        for stmt in &func.body.stmts {
            self.check_stmt(stmt);
        }

        self.pop_scope();
    }

    fn check_block(&mut self, block: &Block) {
        self.push_scope();
        for stmt in &block.stmts {
            self.check_stmt(stmt);
        }
        self.pop_scope();
    }

    fn check_stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::VarDecl {
                name,
                is_const,
                ty,
                init,
            } => {
                let init_ty = self.check_expr(init);
                let resolved_ty = if let Some(type_expr) = ty {
                    let ann_ty = &type_expr.ty;
                    if !self.validate_type_ref(
                        ann_ty,
                        type_expr.span,
                        false,
                        &format!("La variable `{}`", name),
                    ) {
                        Type::Unknown
                    } else if init_ty == Type::Unknown {
                        Type::Unknown
                    } else if contains_unknown(&init_ty) {
                        if self.unify_literal(init, ann_ty) {
                            ann_ty.clone()
                        } else {
                            let (msg, note) = if matches!(init.kind, ExprKind::MapLit(_)) {
                                (
                                    format!(
                                        "¡Jarrrl! El diccionario `maparl(...)` no encaja con el tipo `{}` declarado para `{}`.",
                                        ann_ty.display_name(),
                                        name
                                    ),
                                    "Solo puedes asignar `maparl()` a una variable con tipo `maparl[K, V]`.",
                                )
                            } else {
                                (
                                    format!(
                                        "¡Jarrrl! La lista vacía no encaja con el tipo `{}` declarado para `{}`.",
                                        ann_ty.display_name(),
                                        name
                                    ),
                                    "Solo puedes asignar `[]` a una variable con tipo lista `[T]`.",
                                )
                            };
                            self.diagnostics.push(
                                Diagnostic::error("E0207", msg, init.span)
                                    .with_label(format!("se esperaba `{}`", ann_ty.display_name()))
                                    .with_note(note),
                            );
                            Type::Unknown
                        }
                    } else if self.is_assignable(ann_ty, &init_ty) {
                        ann_ty.clone()
                    } else if matches!(init.kind, ExprKind::ListLit(_))
                        && matches!((ann_ty, &init_ty), (Type::Lista(exp_in), Type::Lista(act_in)) if self.is_assignable(exp_in, act_in))
                    {
                        self.type_info
                            .expr_types
                            .insert((init.span.start, init.span.end), ann_ty.clone());
                        ann_ty.clone()
                    } else if matches!(init.kind, ExprKind::MapLit(_))
                        && matches!((ann_ty, &init_ty), (Type::Map(exp_k, exp_v), Type::Map(act_k, act_v)) if exp_k == act_k && self.is_assignable(exp_v, act_v))
                    {
                        self.type_info
                            .expr_types
                            .insert((init.span.start, init.span.end), ann_ty.clone());
                        ann_ty.clone()
                    } else {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0207",
                                format!(
                                    "¡Fistro! No puedes meter un `{}` en `{}` que es de tipo `{}`.",
                                    init_ty.display_name(),
                                    name,
                                    ann_ty.display_name()
                                ),
                                init.span,
                            )
                            .with_label(format!(
                                "encontrado `{}`, se esperaba `{}`",
                                init_ty.display_name(),
                                ann_ty.display_name()
                            ))
                            .with_note("Asegúrate de que la expresión inicial coincida con la anotación de tipo."),
                        );
                        ann_ty.clone()
                    }
                } else if init_ty == Type::Nadarl {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0215",
                            format!(
                                "¡No puedor! No puedes inicializar `{}` con algo que devuelve `nadarl`.",
                                name
                            ),
                            init.span,
                        )
                        .with_label("esta expresión no produce ningún valor (`nadarl`)")
                        .with_note("Solo las expresiones con valor pueden guardarse en una variable."),
                    );
                    Type::Unknown
                } else if init_ty == Type::Unknown {
                    Type::Unknown
                } else if contains_unknown(&init_ty) {
                    let (msg, label, note) = if matches!(init_ty, Type::Map(_, _))
                        || matches!(init.kind, ExprKind::MapLit(_))
                    {
                        (
                            format!(
                                "¡Te da cuen! No puedo adivinar el tipo del diccionario `maparl()` para `{}`.",
                                name
                            ),
                            "falta la anotación de tipo para el diccionario",
                            format!(
                                "Indica el tipo explícitamente, por ejemplo: `fistro {}: maparl[textorl, enterorl] = maparl();`",
                                name
                            ),
                        )
                    } else {
                        (
                            format!(
                                "¡Te da cuen! No puedo adivinar el tipo de la lista vacía `[]` para `{}`.",
                                name
                            ),
                            "falta la anotación de tipo para la lista vacía",
                            format!(
                                "Indica el tipo explícitamente, por ejemplo: `fistro {}: [enterorl] = [];`",
                                name
                            ),
                        )
                    };
                    self.diagnostics.push(
                        Diagnostic::error("E0215", msg, init.span)
                            .with_label(label)
                            .with_note(note),
                    );
                    Type::Unknown
                } else {
                    init_ty
                };

                self.type_info
                    .var_types
                    .insert((stmt.span.start, stmt.span.end), resolved_ty.clone());
                self.declare_var(name, resolved_ty, *is_const, stmt.span);
            }
            StmtKind::Assign { target, value } => {
                let val_ty = self.check_expr(value);
                match target {
                    AssignTarget::Var { name, span } => {
                        let Some(entry) = self.lookup_var(name).cloned() else {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0204",
                                    format!(
                                        "¡Cobarde! Intentas asignar a `{}`, pero ese fistro no existe.",
                                        name
                                    ),
                                    *span,
                                )
                                .with_label(format!("variable `{}` no definida", name))
                                .with_note("Declárala antes con `fistro` o revisa si te comiste una letra."),
                            );
                            return;
                        };

                        if entry.is_const {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0205",
                                    format!(
                                        "¡Por la gloria de mi madre! `{}` es una constante `porlagloria` y no se puede reasignar.",
                                        name
                                    ),
                                    *span,
                                )
                                .with_label("reasignación prohibida de constante")
                                .with_note("Si necesitas cambiar su valor, declárala con `fistro` en lugar de `porlagloria`."),
                            );
                            return;
                        }

                        self.check_assign_type(&entry.ty, &val_ty, value, value.span);
                    }
                    AssignTarget::Index {
                        object,
                        index,
                        span,
                    } => {
                        let obj_ty = self.check_expr(object);
                        let idx_ty = self.check_expr(index);

                        match obj_ty {
                            Type::Lista(elem_ty) => {
                                if idx_ty != Type::Enterorl && idx_ty != Type::Unknown {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E0212",
                                            format!(
                                                "¡Al ataquerl! El índice de la lista debe ser `enterorl`, no `{}`.",
                                                idx_ty.display_name()
                                            ),
                                            index.span,
                                        )
                                        .with_label("índice no entero")
                                        .with_note("Usa un número `enterorl` entre los corchetes."),
                                    );
                                }
                                self.check_assign_type(&elem_ty, &val_ty, value, value.span);
                            }
                            Type::Map(key_ty, map_val_ty) => {
                                if *key_ty == Type::Unknown {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E0212",
                                            "¡Quietorl! No puedes asignar por clave en un diccionario vacío `maparl()` sin tipo conocido.",
                                            object.span,
                                        )
                                        .with_label("diccionario sin tipo conocido")
                                        .with_note("Guarda el diccionario en una variable tipada `fistro m: maparl[K, V] = maparl();` antes de modificarlo."),
                                    );
                                    return;
                                }
                                if idx_ty != Type::Unknown && idx_ty != *key_ty {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E0212",
                                            format!(
                                                "¡Al ataquerl! La clave del diccionario debe ser `{}`, no `{}`.",
                                                key_ty.display_name(),
                                                idx_ty.display_name()
                                            ),
                                            index.span,
                                        )
                                        .with_label(format!(
                                            "se esperaba `{}`, encontrado `{}`",
                                            key_ty.display_name(),
                                            idx_ty.display_name()
                                        ))
                                        .with_note("Usa una clave del mismo tipo que las claves del diccionario `maparl`."),
                                    );
                                }
                                self.check_assign_type(&map_val_ty, &val_ty, value, value.span);
                            }
                            Type::Unknown => {}
                            other => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0212",
                                        format!(
                                            "¡No puedor! No puedes indexar un valor de tipo `{}`.",
                                            other.display_name()
                                        ),
                                        *span,
                                    )
                                    .with_label("se esperaba una lista `[T]` o un diccionario `maparl[K, V]`")
                                    .with_note("La asignación por índice `[i]` solo funciona sobre listas o diccionarios."),
                                );
                            }
                        }
                    }
                    AssignTarget::Field {
                        object,
                        field,
                        span,
                    } => {
                        let obj_ty = self.check_expr(object);
                        match obj_ty {
                            Type::Unknown => {}
                            Type::Class(cls_name) => {
                                if let Some(field_ty) = self.lookup_class_field(&cls_name, field) {
                                    self.check_assign_type(&field_ty, &val_ty, value, value.span);
                                } else {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E0217",
                                            format!(
                                                "¡Cobarde! La clase `{}` no tiene ningún campo llamado `{}`.",
                                                cls_name, field
                                            ),
                                            *span,
                                        )
                                        .with_label(format!("campo `{}` inexistente en `{}`", field, cls_name))
                                        .with_note("Revisa los campos declarados en el `condemor` o en sus padres."),
                                    );
                                }
                            }
                            other => {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0217",
                                        format!(
                                            "¡No puedor! No puedes asignar el campo `{}` sobre un valor de tipo `{}`.",
                                            field,
                                            other.display_name()
                                        ),
                                        *span,
                                    )
                                    .with_label("se esperaba una instancia de clase `condemor`")
                                    .with_note("El acceso con `.` solo funciona sobre instancias de clases."),
                                );
                            }
                        }
                    }
                }
            }
            StmtKind::Expr(expr) => {
                self.check_expr(expr);
            }
            StmtKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                let cond_ty = self.check_expr(cond);
                if cond_ty != Type::Booleanorl && cond_ty != Type::Unknown {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0208",
                            format!(
                                "¡Te da cuen! La condición de `tedacuen` debe ser `booleanorl`, no `{}`.",
                                cond_ty.display_name()
                            ),
                            cond.span,
                        )
                        .with_label(format!("se esperaba `booleanorl`, encontrado `{}`", cond_ty.display_name()))
                        .with_note("Usa una comparación (`==`, `<`, `>`) o un valor booleano (`sirl` / `norl`)."),
                    );
                }

                self.check_block(then_block);
                if let Some(branch) = else_branch {
                    match branch.as_ref() {
                        ElseBranch::Block(block) => self.check_block(block),
                        ElseBranch::ElseIf(else_if_stmt) => self.check_stmt(else_if_stmt),
                    }
                }
            }
            StmtKind::While { cond, body } => {
                let cond_ty = self.check_expr(cond);
                if cond_ty != Type::Booleanorl && cond_ty != Type::Unknown {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0208",
                            format!(
                                "¡Kandemor! La condición de `kandemor` debe ser `booleanorl`, no `{}`.",
                                cond_ty.display_name()
                            ),
                            cond.span,
                        )
                        .with_label(format!("se esperaba `booleanorl`, encontrado `{}`", cond_ty.display_name()))
                        .with_note("La condición del bucle debe evaluarse a `sirl` o `norl`."),
                    );
                }

                self.loop_depth += 1;
                self.check_block(body);
                self.loop_depth -= 1;
            }
            StmtKind::ForIn {
                var_name,
                var_span,
                iterable,
                body,
            } => {
                let iter_ty = self.check_expr(iterable);
                let elem_ty = match iter_ty {
                    Type::Lista(inner) if *inner == Type::Unknown => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0208",
                                "¡Quietorl! No puedo deducir el tipo de los elementos de la lista vacía `[]` en `grijander`.",
                                iterable.span,
                            )
                            .with_label("lista vacía sin tipo de elemento")
                            .with_note("Usa una variable con tipo `[T]` o una lista con elementos en `grijander`."),
                        );
                        Type::Unknown
                    }
                    Type::Lista(inner) => *inner,
                    Type::Unknown => Type::Unknown,
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0208",
                                format!(
                                    "¡Al ataquerl! `grijander` solo puede recorrer una lista `[T]`, no `{}`.",
                                    other.display_name()
                                ),
                                iterable.span,
                            )
                            .with_label(format!(
                                "se esperaba una lista `[T]`, encontrado `{}`",
                                other.display_name()
                            ))
                            .with_note("Si quieres recorrer un diccionario, usa `grijander (clave en claves(mapa)) { ... }`."),
                        );
                        Type::Unknown
                    }
                };

                self.push_scope();
                self.declare_var(var_name, elem_ty, false, *var_span);
                self.loop_depth += 1;
                for s in &body.stmts {
                    self.check_stmt(s);
                }
                self.loop_depth -= 1;
                self.pop_scope();
            }
            StmtKind::Break => {
                if self.loop_depth == 0 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0209",
                            "¡Quietorl! No puedes usar `quietorl` fuera de un bucle `kandemor` o `grijander`.",
                            stmt.span,
                        )
                        .with_label("`quietorl` fuera de bucle")
                        .with_note("Solo puedes salir con `quietorl` dentro de un `kandemor` o `grijander`."),
                    );
                }
            }
            StmtKind::Continue => {
                if self.loop_depth == 0 {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0209",
                            "¡Fistro! No puedes usar `siguejarl` fuera de un bucle `kandemor` o `grijander`.",
                            stmt.span,
                        )
                        .with_label("`siguejarl` fuera de bucle")
                        .with_note("Solo puedes saltar de iteración con `siguejarl` dentro de un `kandemor` o `grijander`."),
                    );
                }
            }
            StmtKind::Return(opt_expr) => {
                let expected = self.current_return_type.clone();
                match opt_expr {
                    None => {
                        if expected != Type::Nadarl {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0210",
                                    format!(
                                        "¡Hasta luego Lucas! Falta devolver un valor de tipo `{}` en `taluegolucas`.",
                                        expected.display_name()
                                    ),
                                    stmt.span,
                                )
                                .with_label(format!("se esperaba devolver `{}`", expected.display_name()))
                                .with_note("Añade una expresión después de `taluegolucas` o cambia el tipo de retorno a `nadarl`."),
                            );
                        }
                    }
                    Some(expr) => {
                        let actual = self.check_expr(expr);
                        if expected == Type::Nadarl {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0210",
                                    "¡Quietorl! Esta función devuelve `nadarl`, no puedes devolver un valor en `taluegolucas`.",
                                    expr.span,
                                )
                                .with_label("valor de retorno inesperado en función `nadarl`")
                                .with_note("Usa `taluegolucas;` sin expresión o cambia la firma de la función."),
                            );
                        } else if actual == Type::Unknown {
                            // Error ya emitido al evaluar `expr`.
                        } else if contains_unknown(&actual) {
                            if !self.unify_literal(expr, &expected) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0210",
                                        format!(
                                            "¡No puedor! No puedo deducir el tipo de retorno respecto a `{}`.",
                                            expected.display_name()
                                        ),
                                        expr.span,
                                    )
                                    .with_label(format!("se esperaba `{}`", expected.display_name()))
                                    .with_note("Asegúrate de devolver un valor del tipo declarado en el `pecador`."),
                                );
                            }
                        } else if !self.is_assignable(&expected, &actual) {
                            self.diagnostics.push(
                                Diagnostic::error(
                                    "E0210",
                                    format!(
                                        "¡Hasta luego Lucas! El tipo devuelto `{}` no coincide con `{}`.",
                                        actual.display_name(),
                                        expected.display_name()
                                    ),
                                    expr.span,
                                )
                                .with_label(format!(
                                    "se esperaba `{}`, encontrado `{}`",
                                    expected.display_name(),
                                    actual.display_name()
                                ))
                                .with_note("Haz que la expresión de `taluegolucas` coincida con el tipo de retorno de la función."),
                            );
                        }
                    }
                }
            }
            StmtKind::Throw(expr) => {
                let ty = self.check_expr(expr);
                if ty != Type::Textorl && ty != Type::Unknown {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0214",
                            format!(
                                "¡No puedor, no puedor! `nopuedor(...)` requiere un mensaje `textorl`, no `{}`.",
                                ty.display_name()
                            ),
                            expr.span,
                        )
                        .with_label(format!("se esperaba `textorl`, encontrado `{}`", ty.display_name()))
                        .with_note("Convierte el valor con `a_textorl(...)` antes de lanzarlo."),
                    );
                }
            }
            StmtKind::TryCatch {
                try_block,
                err_name,
                catch_block,
            } => {
                self.check_block(try_block);
                self.push_scope();
                self.declare_var(err_name, Type::Textorl, false, catch_block.span);
                for s in &catch_block.stmts {
                    self.check_stmt(s);
                }
                self.pop_scope();
            }
        }
    }

    fn lookup_class_field(&self, class_name: &str, field_name: &str) -> Option<Type> {
        self.type_info
            .classes
            .get(class_name)?
            .all_fields
            .iter()
            .find(|(fname, _)| fname == field_name)
            .map(|(_, fty)| fty.clone())
    }

    fn check_assign_type(&mut self, target_ty: &Type, val_ty: &Type, val_expr: &Expr, span: Span) {
        if *target_ty == Type::Unknown || *val_ty == Type::Unknown {
            return;
        }
        if contains_unknown(val_ty) {
            if !self.unify_literal(val_expr, target_ty) {
                let (msg, note) = if matches!(val_expr.kind, ExprKind::MapLit(_)) {
                    (
                        format!(
                            "¡Jarrrl! No puedo encajar este diccionario `maparl(...)` con el tipo `{}`.",
                            target_ty.display_name()
                        ),
                        "Solo puedes asignar `maparl()` a una variable o elemento de tipo `maparl[K, V]`.",
                    )
                } else {
                    (
                        format!(
                            "¡Jarrrl! No puedo encajar esta lista vacía con el tipo `{}`.",
                            target_ty.display_name()
                        ),
                        "Solo puedes asignar `[]` a una variable o elemento de tipo lista `[T]`.",
                    )
                };
                self.diagnostics.push(
                    Diagnostic::error("E0207", msg, span)
                        .with_label(format!("se esperaba `{}`", target_ty.display_name()))
                        .with_note(note),
                );
            }
            return;
        }
        if !self.is_assignable(target_ty, val_ty) {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0207",
                    format!(
                        "¡Cobarde! No puedes asignar un `{}` donde se esperaba `{}`.",
                        val_ty.display_name(),
                        target_ty.display_name()
                    ),
                    span,
                )
                .with_label(format!(
                    "encontrado `{}`, se esperaba `{}`",
                    val_ty.display_name(),
                    target_ty.display_name()
                ))
                .with_note("Los tipos en ChiquitoRL son estrictos, ¡no los mezcles!"),
            );
        }
    }

    fn unify_literal(&mut self, expr: &Expr, expected: &Type) -> bool {
        match (expected, &expr.kind) {
            (Type::Lista(inner_expected), ExprKind::ListLit(elems)) => {
                if elems.is_empty() {
                    self.type_info
                        .expr_types
                        .insert((expr.span.start, expr.span.end), expected.clone());
                    return true;
                }

                for elem in elems {
                    let Some(elem_ty) = self
                        .type_info
                        .expr_types
                        .get(&(elem.span.start, elem.span.end))
                        .cloned()
                    else {
                        return false;
                    };
                    if contains_unknown(&elem_ty) {
                        if !self.unify_literal(elem, inner_expected) {
                            return false;
                        }
                    } else if !self.is_assignable(inner_expected, &elem_ty) {
                        return false;
                    }
                }

                self.type_info
                    .expr_types
                    .insert((expr.span.start, expr.span.end), expected.clone());
                true
            }
            (Type::Map(key_expected, val_expected), ExprKind::MapLit(entries)) => {
                if entries.is_empty() {
                    self.type_info
                        .expr_types
                        .insert((expr.span.start, expr.span.end), expected.clone());
                    return true;
                }

                for (k_expr, v_expr) in entries {
                    let Some(k_ty) = self
                        .type_info
                        .expr_types
                        .get(&(k_expr.span.start, k_expr.span.end))
                        .cloned()
                    else {
                        return false;
                    };
                    if k_ty != **key_expected {
                        return false;
                    }

                    let Some(v_ty) = self
                        .type_info
                        .expr_types
                        .get(&(v_expr.span.start, v_expr.span.end))
                        .cloned()
                    else {
                        return false;
                    };
                    if contains_unknown(&v_ty) {
                        if !self.unify_literal(v_expr, val_expected) {
                            return false;
                        }
                    } else if !self.is_assignable(val_expected, &v_ty) {
                        return false;
                    }
                }

                self.type_info
                    .expr_types
                    .insert((expr.span.start, expr.span.end), expected.clone());
                true
            }
            _ => false,
        }
    }

    fn check_expr(&mut self, expr: &Expr) -> Type {
        let ty = match &expr.kind {
            ExprKind::IntLit(_) => Type::Enterorl,
            ExprKind::FloatLit(_) => Type::Decimarl,
            ExprKind::StringLit(_) => Type::Textorl,
            ExprKind::BoolLit(_) => Type::Booleanorl,
            ExprKind::Ident(name) => match self.lookup_var(name) {
                Some(entry) => entry.ty.clone(),
                None => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0204",
                            format!(
                                "¡No puedor! La variable `{}` no está definida en este ámbito.",
                                name
                            ),
                            expr.span,
                        )
                        .with_label(format!("`{}` no existe aquí, pecador", name))
                        .with_note("Declárala antes con `fistro` o `porlagloria`."),
                    );
                    Type::Unknown
                }
            },
            ExprKind::ListLit(elems) => self.check_list_lit(elems),
            ExprKind::MapLit(entries) => self.check_map_lit(entries),
            ExprKind::Index { object, index } => self.check_index(object, index),
            ExprKind::Unary { op, operand } => self.check_unary(*op, operand, expr.span),
            ExprKind::Binary { op, left, right } => {
                self.check_binary(*op, left, right, expr.span)
            }
            ExprKind::Call {
                callee,
                callee_span,
                args,
            } => self.check_call(callee, *callee_span, args, expr.span),
            ExprKind::SelfRef => match &self.current_class {
                Some(cls_name) => Type::Class(cls_name.clone()),
                None => {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0218",
                            "¡Quietorl! No puedes usar `yorl` fuera de un método o constructor `parirl`.",
                            expr.span,
                        )
                        .with_label("`yorl` fuera de una clase `condemor`")
                        .with_note("La referencia `yorl` solo existe dentro de métodos y constructores de un `condemor`."),
                    );
                    Type::Unknown
                }
            },
            ExprKind::SuperRef => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0218",
                        "¡No puedor! `paparl` solo es válido como receptor de una llamada a método o constructor (`paparl.metodo(...)` o `paparl.parirl(...)`).",
                        expr.span,
                    )
                    .with_label("uso inválido de `paparl`")
                    .with_note("Usa `paparl.nombre_metodo(...)` dentro de una subclase."),
                );
                Type::Unknown
            }
            ExprKind::FieldAccess {
                object,
                field,
                field_span,
            } => self.check_field_access(object, field, *field_span),
            ExprKind::MethodCall {
                object,
                method,
                method_span,
                args,
            } => self.check_method_call(object, method, *method_span, args, expr.span),
        };

        self.type_info
            .expr_types
            .insert((expr.span.start, expr.span.end), ty.clone());
        ty
    }

    fn check_field_access(&mut self, object: &Expr, field: &str, field_span: Span) -> Type {
        let obj_ty = self.check_expr(object);
        match obj_ty {
            Type::Unknown => Type::Unknown,
            Type::Class(cls_name) => {
                if let Some(field_ty) = self.lookup_class_field(&cls_name, field) {
                    field_ty
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0217",
                            format!(
                                "¡Cobarde! La clase `{}` no tiene ningún campo llamado `{}`.",
                                cls_name, field
                            ),
                            field_span,
                        )
                        .with_label(format!("campo `{}` inexistente en `{}`", field, cls_name))
                        .with_note("Revisa los campos declarados en el `condemor` o en sus padres."),
                    );
                    Type::Unknown
                }
            }
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0217",
                        format!(
                            "¡No puedor! No puedes acceder al campo `{}` sobre un valor de tipo `{}`.",
                            field,
                            other.display_name()
                        ),
                        field_span,
                    )
                    .with_label("se esperaba una instancia de clase `condemor`")
                    .with_note("El acceso con `.` solo funciona sobre instancias de clases."),
                );
                Type::Unknown
            }
        }
    }

    fn check_method_call(
        &mut self,
        object: &Expr,
        method: &str,
        method_span: Span,
        args: &[Expr],
        call_span: Span,
    ) -> Type {
        if matches!(object.kind, ExprKind::SuperRef) {
            let arg_types: Vec<Type> = args.iter().map(|a| self.check_expr(a)).collect();
            let Some(cls_name) = self.current_class.clone() else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0218",
                        "¡Quietorl! No puedes usar `paparl` fuera de una clase `condemor`.",
                        object.span,
                    )
                    .with_label("`paparl` fuera de una clase")
                    .with_note("Solo puedes invocar a `paparl` dentro de una subclase."),
                );
                return Type::Unknown;
            };

            let Some(parent_name) = self
                .type_info
                .classes
                .get(&cls_name)
                .and_then(|c| c.parent.clone())
            else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0218",
                        format!(
                            "¡Fistro! La clase `{}` no hereda de ningún padre, no puedes usar `paparl`.",
                            cls_name
                        ),
                        object.span,
                    )
                    .with_label("clase sin padre `paparl`")
                    .with_note("Añade `paparl Padre` en la declaración de la clase si hereda de otra."),
                );
                return Type::Unknown;
            };

            self.type_info
                .expr_types
                .insert((object.span.start, object.span.end), Type::Class(parent_name.clone()));

            if method == "parirl" {
                if !self.in_constructor {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0218",
                            "¡Quietorl! Solo puedes llamar a `paparl.parirl(...)` dentro del constructor `parirl`.",
                            method_span,
                        )
                        .with_label("llamada a constructor padre fuera de `parirl`")
                        .with_note("Usa `paparl.parirl(...)` únicamente dentro del cuerpo de `parirl`."),
                    );
                    return Type::Nadarl;
                }

                let ctor_params = self
                    .type_info
                    .classes
                    .get(&parent_name)
                    .map(|p| p.constructor_params.clone())
                    .unwrap_or_default();
                self.check_call_args(
                    &format!("{}.parirl", parent_name),
                    &ctor_params,
                    args,
                    &arg_types,
                    call_span,
                );
                return Type::Nadarl;
            }

            let method_sig = self
                .type_info
                .classes
                .get(&parent_name)
                .and_then(|p| p.methods.get(method))
                .cloned();
            let Some((params, ret_ty, _)) = method_sig else {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0217",
                        format!(
                            "¡Jarrrl! La clase padre `{}` no tiene ningún método llamado `{}`.",
                            parent_name, method
                        ),
                        method_span,
                    )
                    .with_label(format!("método `{}` no encontrado en `{}`", method, parent_name))
                    .with_note("Revisa los métodos definidos en la clase padre o sus ancestros."),
                );
                return Type::Unknown;
            };

            self.check_call_args(
                &format!("paparl.{}", method),
                &params,
                args,
                &arg_types,
                call_span,
            );
            return ret_ty;
        }

        let obj_ty = self.check_expr(object);
        let arg_types: Vec<Type> = args.iter().map(|a| self.check_expr(a)).collect();
        match obj_ty {
            Type::Unknown => Type::Unknown,
            Type::Class(cls_name) => {
                let method_sig = self
                    .type_info
                    .classes
                    .get(&cls_name)
                    .and_then(|c| c.methods.get(method))
                    .cloned();
                let Some((params, ret_ty, _)) = method_sig else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0217",
                            format!(
                                "¡Jarrrl! La clase `{}` no tiene ningún método llamado `{}`.",
                                cls_name, method
                            ),
                            method_span,
                        )
                        .with_label(format!("método `{}` no encontrado en `{}`", method, cls_name))
                        .with_note("Revisa los métodos declarados en la clase o en sus padres."),
                    );
                    return Type::Unknown;
                };

                self.check_call_args(
                    &format!("{}.{}", cls_name, method),
                    &params,
                    args,
                    &arg_types,
                    call_span,
                );
                ret_ty
            }
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0217",
                        format!(
                            "¡No puedor! No puedes llamar al método `{}` sobre un valor de tipo `{}`.",
                            method,
                            other.display_name()
                        ),
                        method_span,
                    )
                    .with_label("se esperaba una instancia de clase `condemor`")
                    .with_note("Las llamadas a métodos con `.` solo funcionan sobre instancias de clases."),
                );
                Type::Unknown
            }
        }
    }

    fn check_list_lit(&mut self, elems: &[Expr]) -> Type {
        if elems.is_empty() {
            return Type::Lista(Box::new(Type::Unknown));
        }

        let mut elem_types = Vec::with_capacity(elems.len());
        for elem in elems {
            elem_types.push(self.check_expr(elem));
        }

        let concrete = elem_types.iter().find(|t| !contains_unknown(t)).cloned();
        let Some(mut expected_elem_ty) = concrete else {
            return Type::Lista(Box::new(elem_types[0].clone()));
        };

        if expected_elem_ty == Type::Nadarl {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0212",
                    "¡Por la gloria de mi madre! Una lista no puede guardar valores de tipo `nadarl`.",
                    elems[0].span,
                )
                .with_label("elemento de tipo `nadarl` prohibido en lista")
                .with_note("Las listas solo pueden contener valores con tipo concreto."),
            );
            return Type::Unknown;
        }

        // Calcular supertipo común si todos los elementos concretos son clases compatibles.
        for ty in &elem_types {
            if *ty != Type::Unknown && !contains_unknown(ty) {
                if let Some(common) = self.common_type(&expected_elem_ty, ty) {
                    expected_elem_ty = common;
                }
            }
        }

        let mut ok = true;
        for (elem, ty) in elems.iter().zip(elem_types.iter()) {
            if *ty == Type::Unknown {
                ok = false;
            } else if contains_unknown(ty) {
                if !self.unify_literal(elem, &expected_elem_ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0212",
                            format!(
                                "¡Fistro! Todos los elementos de la lista deben ser `{}`, no `{}`.",
                                expected_elem_ty.display_name(),
                                ty.display_name()
                            ),
                            elem.span,
                        )
                        .with_label(format!("se esperaba `{}`", expected_elem_ty.display_name()))
                        .with_note("En ChiquitoRL las listas son homogéneas: todos los elementos deben tener el mismo tipo."),
                    );
                    ok = false;
                }
            } else if !self.is_assignable(&expected_elem_ty, ty) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0212",
                        format!(
                            "¡Fistro! Mezclaste `{}` dentro de una lista de `{}`.",
                            ty.display_name(),
                            expected_elem_ty.display_name()
                        ),
                        elem.span,
                    )
                    .with_label(format!(
                        "se esperaba `{}`, encontrado `{}`",
                        expected_elem_ty.display_name(),
                        ty.display_name()
                    ))
                    .with_note("Todos los elementos de una lista `[...]` deben compartir exactamente el mismo tipo."),
                );
                ok = false;
            }
        }

        if ok {
            Type::Lista(Box::new(expected_elem_ty))
        } else {
            Type::Unknown
        }
    }

    fn check_map_lit(&mut self, entries: &[(Expr, Expr)]) -> Type {
        if entries.is_empty() {
            return Type::Map(Box::new(Type::Unknown), Box::new(Type::Unknown));
        }

        let mut key_types = Vec::with_capacity(entries.len());
        let mut val_types = Vec::with_capacity(entries.len());
        for (k_expr, v_expr) in entries {
            key_types.push(self.check_expr(k_expr));
            val_types.push(self.check_expr(v_expr));
        }

        let mut ok = true;
        let concrete_key = key_types.iter().find(|t| **t != Type::Unknown).cloned();
        let expected_key_ty = if let Some(k_ty) = concrete_key {
            if !matches!(k_ty, Type::Textorl | Type::Enterorl) {
                let bad_span = entries
                    .iter()
                    .zip(key_types.iter())
                    .find(|(_, t)| **t == k_ty)
                    .map(|((k, _), _)| k.span)
                    .unwrap_or(entries[0].0.span);
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0212",
                        format!(
                            "¡Quietorl! Las claves de `maparl` solo pueden ser `textorl` o `enterorl`, no `{}`.",
                            k_ty.display_name()
                        ),
                        bad_span,
                    )
                    .with_label(format!("clave de tipo `{}` no permitida", k_ty.display_name()))
                    .with_note("Usa claves de tipo `textorl` o `enterorl` en los diccionarios `maparl(...)`."),
                );
                ok = false;
            } else {
                for ((k_expr, _), kt) in entries.iter().zip(key_types.iter()) {
                    if *kt == Type::Unknown {
                        ok = false;
                    } else if *kt != k_ty {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0212",
                                format!(
                                    "¡Fistro! Mezclaste una clave `{}` dentro de un diccionario con claves `{}`.",
                                    kt.display_name(),
                                    k_ty.display_name()
                                ),
                                k_expr.span,
                            )
                            .with_label(format!(
                                "se esperaba `{}`, encontrado `{}`",
                                k_ty.display_name(),
                                kt.display_name()
                            ))
                            .with_note("Todas las claves de un diccionario `maparl(...)` deben tener el mismo tipo."),
                        );
                        ok = false;
                    }
                }
            }
            k_ty
        } else {
            ok = false;
            Type::Unknown
        };

        let concrete_val = val_types.iter().find(|t| !contains_unknown(t)).cloned();
        let Some(mut expected_val_ty) = concrete_val else {
            if val_types.iter().any(|t| *t == Type::Unknown) || !ok {
                return Type::Unknown;
            }
            return Type::Map(Box::new(expected_key_ty), Box::new(val_types[0].clone()));
        };

        if expected_val_ty == Type::Nadarl {
            let nadarl_span = entries
                .iter()
                .zip(val_types.iter())
                .find(|(_, t)| **t == Type::Nadarl)
                .map(|((_, v), _)| v.span)
                .unwrap_or(entries[0].1.span);
            self.diagnostics.push(
                Diagnostic::error(
                    "E0212",
                    "¡Por la gloria de mi madre! Un diccionario `maparl` no puede guardar valores de tipo `nadarl`.",
                    nadarl_span,
                )
                .with_label("valor de tipo `nadarl` prohibido en diccionario")
                .with_note("Los diccionarios solo pueden contener valores con tipo concreto."),
            );
            return Type::Unknown;
        }

        // Calcular supertipo común si los valores concretos son compatibles (p.ej. subclases).
        for ty in &val_types {
            if *ty != Type::Unknown && !contains_unknown(ty) {
                if let Some(common) = self.common_type(&expected_val_ty, ty) {
                    expected_val_ty = common;
                }
            }
        }

        for ((_, v_expr), v_ty) in entries.iter().zip(val_types.iter()) {
            if *v_ty == Type::Unknown {
                ok = false;
            } else if contains_unknown(v_ty) {
                if !self.unify_literal(v_expr, &expected_val_ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0212",
                            format!(
                                "¡Fistro! Todos los valores del diccionario deben ser `{}`, no `{}`.",
                                expected_val_ty.display_name(),
                                v_ty.display_name()
                            ),
                            v_expr.span,
                        )
                        .with_label(format!("se esperaba `{}`", expected_val_ty.display_name()))
                        .with_note("En ChiquitoRL los valores de un `maparl` deben tener un tipo compatible."),
                    );
                    ok = false;
                }
            } else if !self.is_assignable(&expected_val_ty, v_ty) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0212",
                        format!(
                            "¡Fistro! Mezclaste `{}` dentro de un diccionario de valores `{}`.",
                            v_ty.display_name(),
                            expected_val_ty.display_name()
                        ),
                        v_expr.span,
                    )
                    .with_label(format!(
                        "se esperaba `{}`, encontrado `{}`",
                        expected_val_ty.display_name(),
                        v_ty.display_name()
                    ))
                    .with_note("Todos los valores de un `maparl(...)` deben compartir un tipo compatible."),
                );
                ok = false;
            }
        }

        if ok {
            Type::Map(Box::new(expected_key_ty), Box::new(expected_val_ty))
        } else {
            Type::Unknown
        }
    }

    fn check_index(&mut self, object: &Expr, index: &Expr) -> Type {
        let obj_ty = self.check_expr(object);
        let idx_ty = self.check_expr(index);

        match obj_ty {
            Type::Lista(inner) => {
                if idx_ty != Type::Enterorl && idx_ty != Type::Unknown {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0212",
                            format!(
                                "¡Quietorl! El índice de una lista debe ser `enterorl`, no `{}`.",
                                idx_ty.display_name()
                            ),
                            index.span,
                        )
                        .with_label(format!(
                            "se esperaba `enterorl`, encontrado `{}`",
                            idx_ty.display_name()
                        ))
                        .with_note("Usa una expresión entera para acceder a un elemento de la lista."),
                    );
                }
                *inner
            }
            Type::Map(key_ty, val_ty) => {
                if *key_ty == Type::Unknown {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0212",
                            "¡Quietorl! No puedes indexar un diccionario vacío `maparl()` sin tipo conocido.",
                            object.span,
                        )
                        .with_label("diccionario sin tipo de clave conocido")
                        .with_note("Guarda el diccionario en una variable tipada `fistro m: maparl[K, V] = maparl();` antes de indexarlo."),
                    );
                    return Type::Unknown;
                }
                if idx_ty != Type::Unknown && idx_ty != *key_ty {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0212",
                            format!(
                                "¡Quietorl! La clave de este diccionario debe ser `{}`, no `{}`.",
                                key_ty.display_name(),
                                idx_ty.display_name()
                            ),
                            index.span,
                        )
                        .with_label(format!(
                            "se esperaba `{}`, encontrado `{}`",
                            key_ty.display_name(),
                            idx_ty.display_name()
                        ))
                        .with_note("Usa una clave del mismo tipo que las claves del diccionario `maparl`."),
                    );
                }
                *val_ty
            }
            Type::Unknown => Type::Unknown,
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0212",
                        format!(
                            "¡No puedor! No puedes indexar un valor de tipo `{}`.",
                            other.display_name()
                        ),
                        object.span,
                    )
                    .with_label("esto no es una lista ni un diccionario")
                    .with_note("El operador `[idx]` solo se puede usar sobre listas `[T]` o diccionarios `maparl[K, V]`."),
                );
                Type::Unknown
            }
        }
    }

    fn check_unary(&mut self, op: UnaryOp, operand: &Expr, span: Span) -> Type {
        let op_ty = self.check_expr(operand);
        if op_ty == Type::Unknown {
            return Type::Unknown;
        }

        match op {
            UnaryOp::Neg => {
                if is_numeric_type(&op_ty) {
                    op_ty
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0213",
                            format!(
                                "¡Cobarde! No puedes aplicar `-` a un valor de tipo `{}`.",
                                op_ty.display_name()
                            ),
                            span,
                        )
                        .with_label("operando no numérico para `-`")
                        .with_note("La negación aritmética `-` solo funciona sobre `enterorl` o `decimarl`."),
                    );
                    Type::Unknown
                }
            }
            UnaryOp::Not => {
                if op_ty == Type::Booleanorl {
                    Type::Booleanorl
                } else {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0213",
                            format!(
                                "¡No puedor! No puedes aplicar `!` a un valor de tipo `{}`.",
                                op_ty.display_name()
                            ),
                            span,
                        )
                        .with_label("se esperaba `booleanorl`")
                        .with_note("La negación lógica `!` solo funciona sobre `booleanorl` (`sirl` / `norl`)."),
                    );
                    Type::Unknown
                }
            }
        }
    }

    fn check_binary(&mut self, op: BinOp, left: &Expr, right: &Expr, span: Span) -> Type {
        let lt = self.check_expr(left);
        let rt = self.check_expr(right);

        if lt == Type::Unknown || rt == Type::Unknown {
            return Type::Unknown;
        }

        let valid = match op {
            BinOp::Add => match (&lt, &rt) {
                (Type::Enterorl, Type::Enterorl) => Some(Type::Enterorl),
                (Type::Decimarl, Type::Decimarl) => Some(Type::Decimarl),
                (Type::Textorl, Type::Textorl) => Some(Type::Textorl),
                _ => None,
            },
            BinOp::Sub | BinOp::Mul | BinOp::Div => match (&lt, &rt) {
                (Type::Enterorl, Type::Enterorl) => Some(Type::Enterorl),
                (Type::Decimarl, Type::Decimarl) => Some(Type::Decimarl),
                _ => None,
            },
            BinOp::Mod => match (&lt, &rt) {
                (Type::Enterorl, Type::Enterorl) => Some(Type::Enterorl),
                _ => None,
            },
            BinOp::Eq | BinOp::Neq => {
                if lt == rt && is_primitive_eq_type(&lt) {
                    Some(Type::Booleanorl)
                } else {
                    None
                }
            }
            BinOp::Lt | BinOp::Lte | BinOp::Gt | BinOp::Gte => {
                if lt == rt && is_numeric_type(&lt) {
                    Some(Type::Booleanorl)
                } else {
                    None
                }
            }
            BinOp::And | BinOp::Or => match (&lt, &rt) {
                (Type::Booleanorl, Type::Booleanorl) => Some(Type::Booleanorl),
                _ => None,
            },
        };

        if let Some(res) = valid {
            return res;
        }

        let sym = binop_symbol(op);
        let note = match op {
            BinOp::Add => "Con `+` solo puedes sumar `enterorl + enterorl`, `decimarl + decimarl` o concatenar `textorl + textorl`. Usa `a_textorl(...)` si quieres unir números y texto.",
            BinOp::Sub | BinOp::Mul | BinOp::Div => "Los operadores `-`, `*` y `/` requieren ambos lados del mismo tipo numérico (`enterorl` o `decimarl`).",
            BinOp::Mod => "El operador `%` solo admite `enterorl % enterorl`.",
            BinOp::Eq | BinOp::Neq => "`==` y `!=` comparan dos valores del mismo tipo primitivo (`enterorl`, `decimarl`, `textorl` o `booleanorl`).",
            BinOp::Lt | BinOp::Lte | BinOp::Gt | BinOp::Gte => "Las comparaciones de orden solo funcionan entre dos `enterorl` o dos `decimarl`.",
            BinOp::And | BinOp::Or => "Los operadores lógicos `&&` y `||` solo aceptan `booleanorl` a ambos lados.",
        };

        self.diagnostics.push(
            Diagnostic::error(
                "E0206",
                format!(
                    "¡Cobarde pecador! No puedes mezclar `{}` {} `{}`.",
                    lt.display_name(),
                    sym,
                    rt.display_name()
                ),
                span,
            )
            .with_label(format!(
                "tipos incompatibles para `{}`: `{}` y `{}`",
                sym,
                lt.display_name(),
                rt.display_name()
            ))
            .with_note(note),
        );
        Type::Unknown
    }

    fn check_call_args(
        &mut self,
        callee_desc: &str,
        expected_params: &[Type],
        args: &[Expr],
        arg_types: &[Type],
        call_span: Span,
    ) {
        if args.len() != expected_params.len() {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0211",
                    format!(
                        "¡Al ataquerl! `{}` espera {} argumento(s), pero le pasaste {}.",
                        callee_desc,
                        expected_params.len(),
                        args.len()
                    ),
                    call_span,
                )
                .with_label("número incorrecto de argumentos")
                .with_note("Revisa la firma de la función o constructor que estás llamando."),
            );
        }

        for ((arg, actual), expected) in args
            .iter()
            .zip(arg_types.iter())
            .zip(expected_params.iter())
        {
            if *actual == Type::Unknown {
                continue;
            }
            if contains_unknown(actual) {
                if !self.unify_literal(arg, expected) {
                    let msg = if matches!(arg.kind, ExprKind::MapLit(_)) {
                        format!(
                            "¡Fistro! No se puede pasar este diccionario `maparl(...)` aquí; `{}` esperaba `{}`.",
                            callee_desc,
                            expected.display_name()
                        )
                    } else {
                        format!(
                            "¡Fistro! No se puede pasar lista vacía aquí; `{}` esperaba `{}`.",
                            callee_desc,
                            expected.display_name()
                        )
                    };
                    self.diagnostics.push(
                        Diagnostic::error("E0211", msg, arg.span)
                            .with_label(format!("se esperaba `{}`", expected.display_name()))
                            .with_note("El tipo del argumento debe coincidir con el parámetro."),
                    );
                }
            } else if !self.is_assignable(expected, actual) {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0211",
                        format!(
                            "¡Te da cuen! En la llamada a `{}`, se esperaba `{}` pero pasaste `{}`.",
                            callee_desc,
                            expected.display_name(),
                            actual.display_name()
                        ),
                        arg.span,
                    )
                    .with_label(format!(
                        "se esperaba `{}`, encontrado `{}`",
                        expected.display_name(),
                        actual.display_name()
                    ))
                    .with_note("Ajusta el tipo del argumento al que pide el parámetro."),
                );
            }
        }
    }

    fn check_call(
        &mut self,
        callee: &str,
        callee_span: Span,
        args: &[Expr],
        call_span: Span,
    ) -> Type {
        let mut arg_types = Vec::with_capacity(args.len());
        for arg in args {
            arg_types.push(self.check_expr(arg));
        }

        if is_builtin(callee) {
            return self.check_builtin_call(callee, args, &arg_types, call_span);
        }

        if let Some(class_info) = self.type_info.classes.get(callee).cloned() {
            self.check_call_args(
                callee,
                &class_info.constructor_params,
                args,
                &arg_types,
                call_span,
            );
            return Type::Class(class_info.name);
        }

        let Some(sig) = self.type_info.functions.get(callee).cloned() else {
            self.diagnostics.push(
                Diagnostic::error(
                    "E0211",
                    format!(
                        "¡Jarrrl! No conozco a ningún `pecador` ni `condemor` llamado `{}`.",
                        callee
                    ),
                    callee_span,
                )
                .with_label("función o clase no definida")
                .with_note("Asegúrate de declararla con `pecador` o `condemor`, o revisa si es una integrada (`jarl`, `escucharl`, etc.)."),
            );
            return Type::Unknown;
        };

        self.check_call_args(callee, &sig.params, args, &arg_types, call_span);
        sig.return_type
    }

    fn check_arity(&mut self, callee: &str, expected: usize, actual: usize, span: Span) -> bool {
        if expected == actual {
            return true;
        }
        self.diagnostics.push(
            Diagnostic::error(
                "E0211",
                format!(
                    "¡Quietorl! `{}` espera {} argumento(s), pero recibí {}.",
                    callee, expected, actual
                ),
                span,
            )
            .with_label(format!("se esperaban {} argumento(s)", expected))
            .with_note(format!("Revisa cómo se invoca la función integrada `{}`.", callee)),
        );
        false
    }

    /// Valida una función integrada con parámetros de tipo fijo y devuelve su tipo de retorno.
    fn check_fixed_builtin(
        &mut self,
        callee: &str,
        expected_params: &[(&str, Type)],
        return_type: Type,
        args: &[Expr],
        arg_types: &[Type],
        call_span: Span,
    ) -> Type {
        if !self.check_arity(callee, expected_params.len(), args.len(), call_span) {
            return return_type;
        }
        for (i, (param_name, expected_ty)) in expected_params.iter().enumerate() {
            let actual_ty = &arg_types[i];
            if *actual_ty != Type::Unknown && actual_ty != expected_ty {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0211",
                        format!(
                            "¡Te da cuen! En `{}`, el argumento `{}` debe ser `{}`, pero pasaste `{}`.",
                            callee,
                            param_name,
                            expected_ty.display_name(),
                            actual_ty.display_name()
                        ),
                        args[i].span,
                    )
                    .with_label(format!(
                        "se esperaba `{}`, encontrado `{}`",
                        expected_ty.display_name(),
                        actual_ty.display_name()
                    ))
                    .with_note(format!(
                        "La función integrada `{}` requiere `{}` para `{}`.",
                        callee,
                        expected_ty.display_name(),
                        param_name
                    )),
                );
            }
        }
        return_type
    }

    /// Valida `tiene(mapa, clave)` y `quitarl(mapa, clave)`.
    fn check_map_key_builtin(
        &mut self,
        callee: &str,
        args: &[Expr],
        arg_types: &[Type],
        call_span: Span,
    ) -> Type {
        if !self.check_arity(callee, 2, args.len(), call_span) {
            return Type::Booleanorl;
        }
        let map_ty = &arg_types[0];
        let key_ty = &arg_types[1];
        match map_ty {
            Type::Unknown => {}
            Type::Map(k, _) if **k == Type::Unknown => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0211",
                        format!(
                            "¡Quietorl! No puedo deducir el tipo de clave del diccionario vacío `maparl()` en `{}`.",
                            callee
                        ),
                        args[0].span,
                    )
                    .with_label("diccionario con tipo desconocido")
                    .with_note(format!(
                        "Guarda primero el diccionario en una variable `fistro m: maparl[K, V] = maparl();` antes de usar `{}`.",
                        callee
                    )),
                );
            }
            Type::Map(k, _) => {
                if *key_ty != Type::Unknown && key_ty != k.as_ref() {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0211",
                            format!(
                                "¡Te da cuen! En `{}(mapa, clave)`, la clave debe ser `{}`, pero pasaste `{}`.",
                                callee,
                                k.display_name(),
                                key_ty.display_name()
                            ),
                            args[1].span,
                        )
                        .with_label(format!(
                            "se esperaba `{}`, encontrado `{}`",
                            k.display_name(),
                            key_ty.display_name()
                        ))
                        .with_note(format!(
                            "`{}` requiere una clave del mismo tipo que las del diccionario.",
                            callee
                        )),
                    );
                }
            }
            other => {
                self.diagnostics.push(
                    Diagnostic::error(
                        "E0211",
                        format!(
                            "¡No puedor! El primer argumento de `{}` debe ser un diccionario `maparl[K, V]`, no `{}`.",
                            callee,
                            other.display_name()
                        ),
                        args[0].span,
                    )
                    .with_label("se esperaba un diccionario `maparl[K, V]`")
                    .with_note(format!(
                        "Usa `{}(mi_mapa, clave)` sobre un diccionario válido.",
                        callee
                    )),
                );
            }
        }
        Type::Booleanorl
    }

    fn check_builtin_call(
        &mut self,
        callee: &str,
        args: &[Expr],
        arg_types: &[Type],
        call_span: Span,
    ) -> Type {
        match callee {
            "jarl" => {
                if !self.check_arity("jarl", 1, args.len(), call_span) {
                    return Type::Nadarl;
                }
                let ty = &arg_types[0];
                if *ty != Type::Unknown && !is_jarl_printable(ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0211",
                            format!(
                                "¡No puedor! `jarl(...)` no sabe imprimir valores de tipo `{}`.",
                                ty.display_name()
                            ),
                            args[0].span,
                        )
                        .with_label("tipo no imprimible para `jarl`")
                        .with_note("`jarl` acepta `enterorl`, `decimarl`, `textorl`, `booleanorl` o listas simples de estos tipos."),
                    );
                }
                Type::Nadarl
            }
            "escucharl" => {
                self.check_arity("escucharl", 0, args.len(), call_span);
                Type::Textorl
            }
            "a_textorl" => {
                if !self.check_arity("a_textorl", 1, args.len(), call_span) {
                    return Type::Textorl;
                }
                let ty = &arg_types[0];
                if *ty != Type::Unknown && !is_primitive_eq_type(ty) {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0211",
                            format!(
                                "¡Fistro! `a_textorl(...)` no puede convertir `{}` a `textorl`.",
                                ty.display_name()
                            ),
                            args[0].span,
                        )
                        .with_label("tipo no convertible a `textorl`")
                        .with_note("`a_textorl` acepta `enterorl`, `decimarl`, `booleanorl` o `textorl`."),
                    );
                }
                Type::Textorl
            }
            "a_enterorl" => {
                if !self.check_arity("a_enterorl", 1, args.len(), call_span) {
                    return Type::Enterorl;
                }
                let ty = &arg_types[0];
                if *ty != Type::Unknown
                    && !matches!(ty, Type::Decimarl | Type::Textorl | Type::Enterorl)
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0211",
                            format!(
                                "¡Cobarde! `a_enterorl(...)` no puede convertir `{}` a `enterorl`.",
                                ty.display_name()
                            ),
                            args[0].span,
                        )
                        .with_label("tipo no convertible a `enterorl`")
                        .with_note("`a_enterorl` acepta `decimarl`, `textorl` o `enterorl`."),
                    );
                }
                Type::Enterorl
            }
            "a_decimarl" => {
                if !self.check_arity("a_decimarl", 1, args.len(), call_span) {
                    return Type::Decimarl;
                }
                let ty = &arg_types[0];
                if *ty != Type::Unknown
                    && !matches!(ty, Type::Enterorl | Type::Textorl | Type::Decimarl)
                {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0211",
                            format!(
                                "¡Cobarde! `a_decimarl(...)` no puede convertir `{}` a `decimarl`.",
                                ty.display_name()
                            ),
                            args[0].span,
                        )
                        .with_label("tipo no convertible a `decimarl`")
                        .with_note("`a_decimarl` acepta `enterorl`, `textorl` o `decimarl`."),
                    );
                }
                Type::Decimarl
            }
            "largorl" => {
                if !self.check_arity("largorl", 1, args.len(), call_span) {
                    return Type::Enterorl;
                }
                let ty = &arg_types[0];
                let ok = match ty {
                    Type::Unknown | Type::Textorl => true,
                    Type::Lista(inner) => !contains_nadarl(inner),
                    Type::Map(k, v) => !contains_nadarl(k) && !contains_nadarl(v),
                    _ => false,
                };
                if !ok {
                    self.diagnostics.push(
                        Diagnostic::error(
                            "E0211",
                            format!(
                                "¡Te da cuen! `largorl(...)` solo mide `textorl`, listas `[T]` o diccionarios `maparl[K, V]`, no `{}`.",
                                ty.display_name()
                            ),
                            args[0].span,
                        )
                        .with_label("se esperaba `textorl`, lista o diccionario")
                        .with_note("Pasa una cadena de texto, una lista o un diccionario para conocer su tamaño."),
                    );
                }
                Type::Enterorl
            }
            "empujarl" => {
                if !self.check_arity("empujarl", 2, args.len(), call_span) {
                    return Type::Nadarl;
                }
                let list_ty = &arg_types[0];
                let elem_ty = &arg_types[1];
                match list_ty {
                    Type::Unknown => {}
                    Type::Lista(inner) if **inner == Type::Unknown => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0211",
                                "¡Quietorl! No puedo deducir el tipo de la lista vacía en `empujarl`.",
                                args[0].span,
                            )
                            .with_label("lista con tipo de elemento desconocido")
                            .with_note("Guarda primero la lista en una variable `fistro xs: [T] = [];` antes de usar `empujarl`."),
                        );
                    }
                    Type::Lista(inner) => {
                        if *elem_ty != Type::Unknown {
                            if contains_unknown(elem_ty) {
                                if !self.unify_literal(&args[1], inner) {
                                    self.diagnostics.push(
                                        Diagnostic::error(
                                            "E0211",
                                            format!(
                                                "¡Fistro! No puedes empujar este literal en una lista de `{}`.",
                                                inner.display_name()
                                            ),
                                            args[1].span,
                                        )
                                        .with_label(format!("se esperaba `{}`", inner.display_name()))
                                        .with_note("El elemento añadido con `empujarl` debe coincidir con el tipo de la lista."),
                                    );
                                }
                            } else if !self.is_assignable(inner.as_ref(), elem_ty) {
                                self.diagnostics.push(
                                    Diagnostic::error(
                                        "E0211",
                                        format!(
                                            "¡Fistro! No puedes empujar un `{}` en una lista de `{}`.",
                                            elem_ty.display_name(),
                                            inner.display_name()
                                        ),
                                        args[1].span,
                                    )
                                    .with_label(format!(
                                        "se esperaba `{}`, encontrado `{}`",
                                        inner.display_name(),
                                        elem_ty.display_name()
                                    ))
                                    .with_note("`empujarl(lista, elem)` requiere que `elem` tenga el tipo de los elementos de `lista`."),
                                );
                            }
                        }
                    }
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0211",
                                format!(
                                    "¡No puedor! El primer argumento de `empujarl` debe ser una lista, no `{}`.",
                                    other.display_name()
                                ),
                                args[0].span,
                            )
                            .with_label("se esperaba una lista `[T]`")
                            .with_note("Usa `empujarl(mi_lista, elemento)` sobre una lista válida."),
                        );
                    }
                }
                Type::Nadarl
            }
            "sacarl" => {
                if !self.check_arity("sacarl", 1, args.len(), call_span) {
                    return Type::Unknown;
                }
                match &arg_types[0] {
                    Type::Unknown => Type::Unknown,
                    Type::Lista(inner) if **inner == Type::Unknown => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0211",
                                "¡Quietorl! No puedes usar `sacarl` sobre una lista literal vacía `[]` sin tipo.",
                                args[0].span,
                            )
                            .with_label("no se conoce el tipo de los elementos")
                            .with_note("Usa una variable de tipo lista `[T]` con `sacarl`."),
                        );
                        Type::Unknown
                    }
                    Type::Lista(inner) => inner.as_ref().clone(),
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0211",
                                format!(
                                    "¡No puedor! `sacarl(...)` requiere una lista `[T]`, no `{}`.",
                                    other.display_name()
                                ),
                                args[0].span,
                            )
                            .with_label("se esperaba una lista `[T]`")
                            .with_note("Solo puedes extraer el último elemento de una lista."),
                        );
                        Type::Unknown
                    }
                }
            }
            "tiene" => self.check_map_key_builtin("tiene", args, arg_types, call_span),
            "quitarl" => self.check_map_key_builtin("quitarl", args, arg_types, call_span),
            "claves" => {
                if !self.check_arity("claves", 1, args.len(), call_span) {
                    return Type::Unknown;
                }
                match &arg_types[0] {
                    Type::Unknown => Type::Unknown,
                    Type::Map(k, _) if **k == Type::Unknown => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0211",
                                "¡Quietorl! No puedo deducir el tipo de las claves de un diccionario vacío `maparl()` sin anotación.",
                                args[0].span,
                            )
                            .with_label("no se conoce el tipo de las claves")
                            .with_note("Guarda el diccionario en una variable `fistro m: maparl[K, V] = maparl();` antes de llamar a `claves`."),
                        );
                        Type::Unknown
                    }
                    Type::Map(k, _) => Type::Lista(k.clone()),
                    other => {
                        self.diagnostics.push(
                            Diagnostic::error(
                                "E0211",
                                format!(
                                    "¡No puedor! `claves(...)` requiere un diccionario `maparl[K, V]`, no `{}`.",
                                    other.display_name()
                                ),
                                args[0].span,
                            )
                            .with_label("se esperaba un diccionario `maparl[K, V]`")
                            .with_note("Solo puedes obtener las claves de un diccionario `maparl`."),
                        );
                        Type::Unknown
                    }
                }
            }
            "leer_ficherorl" => self.check_fixed_builtin(
                "leer_ficherorl",
                &[("ruta", Type::Textorl)],
                Type::Textorl,
                args,
                arg_types,
                call_span,
            ),
            "escribir_ficherorl" => self.check_fixed_builtin(
                "escribir_ficherorl",
                &[("ruta", Type::Textorl), ("contenido", Type::Textorl)],
                Type::Nadarl,
                args,
                arg_types,
                call_span,
            ),
            "anadir_ficherorl" => self.check_fixed_builtin(
                "anadir_ficherorl",
                &[("ruta", Type::Textorl), ("contenido", Type::Textorl)],
                Type::Nadarl,
                args,
                arg_types,
                call_span,
            ),
            "existe_ficherorl" => self.check_fixed_builtin(
                "existe_ficherorl",
                &[("ruta", Type::Textorl)],
                Type::Booleanorl,
                args,
                arg_types,
                call_span,
            ),
            "borrar_ficherorl" => self.check_fixed_builtin(
                "borrar_ficherorl",
                &[("ruta", Type::Textorl)],
                Type::Nadarl,
                args,
                arg_types,
                call_span,
            ),
            "traepacarl" => self.check_fixed_builtin(
                "traepacarl",
                &[],
                Type::Lista(Box::new(Type::Textorl)),
                args,
                arg_types,
                call_span,
            ),
            "entornorl" => self.check_fixed_builtin(
                "entornorl",
                &[("nombre", Type::Textorl)],
                Type::Textorl,
                args,
                arg_types,
                call_span,
            ),
            "tiempo_ms" => self.check_fixed_builtin(
                "tiempo_ms",
                &[],
                Type::Enterorl,
                args,
                arg_types,
                call_span,
            ),
            "acostarl" => self.check_fixed_builtin(
                "acostarl",
                &[("ms", Type::Enterorl)],
                Type::Nadarl,
                args,
                arg_types,
                call_span,
            ),
            "partirl" => self.check_fixed_builtin(
                "partirl",
                &[("texto", Type::Textorl), ("sep", Type::Textorl)],
                Type::Lista(Box::new(Type::Textorl)),
                args,
                arg_types,
                call_span,
            ),
            "tienerl" => self.check_fixed_builtin(
                "tienerl",
                &[("texto", Type::Textorl), ("sub", Type::Textorl)],
                Type::Booleanorl,
                args,
                arg_types,
                call_span,
            ),
            "reemplazarl" => self.check_fixed_builtin(
                "reemplazarl",
                &[
                    ("texto", Type::Textorl),
                    ("viejo", Type::Textorl),
                    ("nuevo", Type::Textorl),
                ],
                Type::Textorl,
                args,
                arg_types,
                call_span,
            ),
            "recortarl" => self.check_fixed_builtin(
                "recortarl",
                &[("texto", Type::Textorl)],
                Type::Textorl,
                args,
                arg_types,
                call_span,
            ),
            "granderl" => self.check_fixed_builtin(
                "granderl",
                &[("texto", Type::Textorl)],
                Type::Textorl,
                args,
                arg_types,
                call_span,
            ),
            "chicorl" => self.check_fixed_builtin(
                "chicorl",
                &[("texto", Type::Textorl)],
                Type::Textorl,
                args,
                arg_types,
                call_span,
            ),
            "ejecutarl" => self.check_fixed_builtin(
                "ejecutarl",
                &[("cmd", Type::Textorl)],
                Type::Enterorl,
                args,
                arg_types,
                call_span,
            ),
            "leer_mmio" => self.check_fixed_builtin(
                "leer_mmio",
                &[("dir", Type::Enterorl)],
                Type::Enterorl,
                args,
                arg_types,
                call_span,
            ),
            "escribir_mmio" => self.check_fixed_builtin(
                "escribir_mmio",
                &[("dir", Type::Enterorl), ("val", Type::Enterorl)],
                Type::Nadarl,
                args,
                arg_types,
                call_span,
            ),
            _ => Type::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::ExternDecl;

    fn sp(start: usize, end: usize) -> Span {
        Span::new(start, end, 1, start + 1)
    }

    fn texpr(ty: Type, s: usize, e: usize) -> TypeExpr {
        TypeExpr { ty, span: sp(s, e) }
    }

    fn expr(kind: ExprKind, s: usize, e: usize) -> Expr {
        Expr { kind, span: sp(s, e) }
    }

    fn stmt(kind: StmtKind, s: usize, e: usize) -> Stmt {
        Stmt { kind, span: sp(s, e) }
    }

    fn block(stmts: Vec<Stmt>, s: usize, e: usize) -> Block {
        Block { stmts, span: sp(s, e) }
    }

    fn principal_with(stmts: Vec<Stmt>, ret: Type) -> Program {
        Program {
            imports: vec![],
            externs: vec![],
            classes: vec![],
            functions: vec![FuncDecl {
                is_exported: false,
                name: "principal".to_string(),
                name_span: sp(8, 17),
                params: vec![],
                return_type: texpr(ret, 21, 29),
                body: block(stmts, 30, 100),
                span: sp(0, 100),
            }],
        }
    }

    #[test]
    fn accepts_valid_program_and_records_types() {
        let init_list = expr(ExprKind::ListLit(vec![]), 45, 47);
        let decl_xs = stmt(
            StmtKind::VarDecl {
                name: "xs".to_string(),
                is_const: false,
                ty: Some(texpr(Type::Lista(Box::new(Type::Enterorl)), 35, 43)),
                init: init_list,
            },
            31,
            48,
        );
        let push_call = stmt(
            StmtKind::Expr(expr(
                ExprKind::Call {
                    callee: "empujarl".to_string(),
                    callee_span: sp(50, 58),
                    args: vec![
                        expr(ExprKind::Ident("xs".to_string()), 59, 61),
                        expr(ExprKind::IntLit(42), 63, 65),
                    ],
                },
                50,
                66,
            )),
            50,
            67,
        );
        let ret_stmt = stmt(
            StmtKind::Return(Some(expr(
                ExprKind::Call {
                    callee: "sacarl".to_string(),
                    callee_span: sp(80, 86),
                    args: vec![expr(ExprKind::Ident("xs".to_string()), 87, 89)],
                },
                80,
                90,
            ))),
            70,
            91,
        );

        let prog = principal_with(vec![decl_xs, push_call, ret_stmt], Type::Enterorl);
        let info = check(&prog).expect("debería pasar el análisis semántico");

        assert_eq!(
            info.var_types.get(&(31, 48)),
            Some(&Type::Lista(Box::new(Type::Enterorl)))
        );
        assert_eq!(
            info.expr_types.get(&(45, 47)),
            Some(&Type::Lista(Box::new(Type::Enterorl)))
        );
        assert_eq!(info.expr_types.get(&(80, 90)), Some(&Type::Enterorl));
    }

    #[test]
    fn rejects_missing_or_invalid_principal() {
        let prog = Program {
            imports: vec![],
            externs: vec![],
            classes: vec![],
            functions: vec![],
        };
        let errs = check(&prog).unwrap_err();
        assert!(errs.iter().any(|d| d.code == "E0202"));

        let bad_principal = Program {
            imports: vec![],
            externs: vec![],
            classes: vec![],
            functions: vec![FuncDecl {
                is_exported: false,
                name: "principal".to_string(),
                name_span: sp(8, 17),
                params: vec![Param {
                    name: "x".to_string(),
                    ty: texpr(Type::Enterorl, 21, 29),
                    span: sp(18, 29),
                }],
                return_type: texpr(Type::Textorl, 34, 41),
                body: block(vec![], 42, 44),
                span: sp(0, 44),
            }],
        };
        let errs = check(&bad_principal).unwrap_err();
        assert!(errs.iter().any(|d| d.code == "E0202"));
    }

    #[test]
    fn rejects_duplicate_function_and_const_reassignment_and_bad_add() {
        let f1 = FuncDecl {
            is_exported: false,
            name: "principal".to_string(),
            name_span: sp(8, 17),
            params: vec![],
            return_type: texpr(Type::Nadarl, 21, 27),
            body: block(
                vec![
                    stmt(
                        StmtKind::VarDecl {
                            name: "c".to_string(),
                            is_const: true,
                            ty: None,
                            init: expr(ExprKind::IntLit(1), 40, 41),
                        },
                        30,
                        42,
                    ),
                    stmt(
                        StmtKind::Assign {
                            target: AssignTarget::Var {
                                name: "c".to_string(),
                                span: sp(43, 44),
                            },
                            value: expr(ExprKind::IntLit(2), 47, 48),
                        },
                        43,
                        49,
                    ),
                    stmt(
                        StmtKind::Expr(expr(
                            ExprKind::Binary {
                                op: BinOp::Add,
                                left: Box::new(expr(ExprKind::IntLit(1), 50, 51)),
                                right: Box::new(expr(ExprKind::StringLit("a".to_string()), 54, 57)),
                            },
                            50,
                            57,
                        )),
                        50,
                        58,
                    ),
                ],
                28,
                60,
            ),
            span: sp(0, 60),
        };
        let f2 = FuncDecl {
            is_exported: false,
            name: "principal".to_string(),
            name_span: sp(70, 79),
            params: vec![],
            return_type: texpr(Type::Nadarl, 83, 89),
            body: block(vec![], 90, 92),
            span: sp(62, 92),
        };
        let prog = Program {
            imports: vec![],
            externs: vec![],
            classes: vec![],
            functions: vec![f1, f2],
        };
        let errs = check(&prog).unwrap_err();
        assert!(errs.iter().any(|d| d.code == "E0201"));
        assert!(errs.iter().any(|d| d.code == "E0205"));
        assert!(errs.iter().any(|d| d.code == "E0206"));
    }

    #[test]
    fn enforces_scopes_empty_list_inference_and_loop_control() {
        let prog = principal_with(
            vec![
                stmt(
                    StmtKind::VarDecl {
                        name: "vacia".to_string(),
                        is_const: false,
                        ty: None,
                        init: expr(ExprKind::ListLit(vec![]), 45, 47),
                    },
                    31,
                    48,
                ),
                stmt(StmtKind::Break, 50, 59),
                stmt(
                    StmtKind::TryCatch {
                        try_block: block(
                            vec![stmt(
                                StmtKind::Expr(expr(ExprKind::Ident("desconocida".to_string()), 62, 73)),
                                62,
                                74,
                            )],
                            60,
                            75,
                        ),
                        err_name: "err".to_string(),
                        catch_block: block(
                            vec![stmt(
                                StmtKind::Throw(expr(ExprKind::Ident("err".to_string()), 80, 83)),
                                78,
                                85,
                            )],
                            76,
                            86,
                        ),
                    },
                    60,
                    86,
                ),
            ],
            Type::Nadarl,
        );

        let errs = check(&prog).unwrap_err();
        assert!(errs.iter().any(|d| d.code == "E0215"));
        assert!(errs.iter().any(|d| d.code == "E0209"));
        assert!(errs.iter().any(|d| d.code == "E0204"));
        assert!(!errs.iter().any(|d| d.code == "E0214"));
    }

    #[test]
    fn checks_builtins_operators_shadowing_and_loops() {
        let helper = FuncDecl {
            is_exported: false,
            name: "doble".to_string(),
            name_span: sp(8, 13),
            params: vec![Param {
                name: "n".to_string(),
                ty: texpr(Type::Enterorl, 17, 25),
                span: sp(14, 25),
            }],
            return_type: texpr(Type::Enterorl, 30, 38),
            body: block(
                vec![stmt(
                    StmtKind::Return(Some(expr(
                        ExprKind::Binary {
                            op: BinOp::Mul,
                            left: Box::new(expr(ExprKind::Ident("n".to_string()), 45, 46)),
                            right: Box::new(expr(ExprKind::IntLit(2), 49, 50)),
                        },
                        45,
                        50,
                    ))),
                    40,
                    51,
                )],
                39,
                53,
            ),
            span: sp(0, 53),
        };

        let principal = FuncDecl {
            is_exported: false,
            name: "principal".to_string(),
            name_span: sp(62, 71),
            params: vec![],
            return_type: texpr(Type::Nadarl, 75, 81),
            body: block(
                vec![
                    stmt(
                        StmtKind::VarDecl {
                            name: "s".to_string(),
                            is_const: false,
                            ty: None,
                            init: expr(
                                ExprKind::Call {
                                    callee: "escucharl".to_string(),
                                    callee_span: sp(90, 99),
                                    args: vec![],
                                },
                                90,
                                101,
                            ),
                        },
                        85,
                        102,
                    ),
                    stmt(
                        StmtKind::VarDecl {
                            name: "n".to_string(),
                            is_const: false,
                            ty: None,
                            init: expr(
                                ExprKind::Call {
                                    callee: "a_enterorl".to_string(),
                                    callee_span: sp(110, 120),
                                    args: vec![expr(ExprKind::Ident("s".to_string()), 121, 122)],
                                },
                                110,
                                123,
                            ),
                        },
                        105,
                        124,
                    ),
                    stmt(
                        StmtKind::VarDecl {
                            name: "f".to_string(),
                            is_const: false,
                            ty: None,
                            init: expr(
                                ExprKind::Call {
                                    callee: "a_decimarl".to_string(),
                                    callee_span: sp(130, 140),
                                    args: vec![expr(ExprKind::Ident("n".to_string()), 141, 142)],
                                },
                                130,
                                143,
                            ),
                        },
                        126,
                        144,
                    ),
                    stmt(
                        StmtKind::VarDecl {
                            name: "txt".to_string(),
                            is_const: false,
                            ty: None,
                            init: expr(
                                ExprKind::Binary {
                                    op: BinOp::Add,
                                    left: Box::new(expr(
                                        ExprKind::StringLit("v=".to_string()),
                                        150,
                                        154,
                                    )),
                                    right: Box::new(expr(
                                        ExprKind::Call {
                                            callee: "a_textorl".to_string(),
                                            callee_span: sp(157, 166),
                                            args: vec![expr(
                                                ExprKind::Ident("f".to_string()),
                                                167,
                                                168,
                                            )],
                                        },
                                        157,
                                        169,
                                    )),
                                },
                                150,
                                169,
                            ),
                        },
                        146,
                        170,
                    ),
                    stmt(
                        StmtKind::VarDecl {
                            name: "nums".to_string(),
                            is_const: false,
                            ty: None,
                            init: expr(
                                ExprKind::ListLit(vec![
                                    expr(ExprKind::IntLit(1), 180, 181),
                                    expr(
                                        ExprKind::Call {
                                            callee: "doble".to_string(),
                                            callee_span: sp(183, 188),
                                            args: vec![expr(
                                                ExprKind::Ident("n".to_string()),
                                                189,
                                                190,
                                            )],
                                        },
                                        183,
                                        191,
                                    ),
                                ]),
                                179,
                                192,
                            ),
                        },
                        172,
                        193,
                    ),
                    stmt(
                        StmtKind::While {
                            cond: expr(
                                ExprKind::Binary {
                                    op: BinOp::Lt,
                                    left: Box::new(expr(
                                        ExprKind::Index {
                                            object: Box::new(expr(
                                                ExprKind::Ident("nums".to_string()),
                                                200,
                                                204,
                                            )),
                                            index: Box::new(expr(ExprKind::IntLit(0), 205, 206)),
                                        },
                                        200,
                                        207,
                                    )),
                                    right: Box::new(expr(
                                        ExprKind::Call {
                                            callee: "largorl".to_string(),
                                            callee_span: sp(210, 217),
                                            args: vec![expr(
                                                ExprKind::Ident("txt".to_string()),
                                                218,
                                                221,
                                            )],
                                        },
                                        210,
                                        222,
                                    )),
                                },
                                200,
                                222,
                            ),
                            body: block(
                                vec![
                                    stmt(
                                        StmtKind::VarDecl {
                                            name: "n".to_string(),
                                            is_const: false,
                                            ty: None,
                                            init: expr(ExprKind::BoolLit(true), 230, 234),
                                        },
                                        225,
                                        235,
                                    ),
                                    stmt(
                                        StmtKind::If {
                                            cond: expr(
                                                ExprKind::Unary {
                                                    op: UnaryOp::Not,
                                                    operand: Box::new(expr(
                                                        ExprKind::Ident("n".to_string()),
                                                        241,
                                                        242,
                                                    )),
                                                },
                                                240,
                                                242,
                                            ),
                                            then_block: block(
                                                vec![stmt(StmtKind::Continue, 245, 254)],
                                                244,
                                                255,
                                            ),
                                            else_branch: Some(Box::new(ElseBranch::Block(block(
                                                vec![stmt(StmtKind::Break, 260, 268)],
                                                258,
                                                270,
                                            )))),
                                        },
                                        237,
                                        270,
                                    ),
                                ],
                                223,
                                272,
                            ),
                        },
                        195,
                        272,
                    ),
                    stmt(
                        StmtKind::Expr(expr(
                            ExprKind::Call {
                                callee: "jarl".to_string(),
                                callee_span: sp(275, 279),
                                args: vec![expr(ExprKind::Ident("nums".to_string()), 280, 284)],
                            },
                            275,
                            285,
                        )),
                        275,
                        286,
                    ),
                ],
                82,
                290,
            ),
            span: sp(55, 290),
        };

        let prog = Program {
            imports: vec![],
            externs: vec![],
            classes: vec![],
            functions: vec![helper, principal],
        };
        let info = check(&prog).expect("debería validar todas las construcciones");
        assert_eq!(info.expr_types.get(&(150, 169)), Some(&Type::Textorl));
        assert_eq!(info.expr_types.get(&(200, 207)), Some(&Type::Enterorl));
        assert_eq!(info.expr_types.get(&(240, 242)), Some(&Type::Booleanorl));
        assert_eq!(info.expr_types.get(&(275, 285)), Some(&Type::Nadarl));
    }

    #[test]
    fn rejects_redeclaration_and_bad_return_and_nadarl_var() {
        let prog = principal_with(
            vec![
                stmt(
                    StmtKind::VarDecl {
                        name: "x".to_string(),
                        is_const: false,
                        ty: None,
                        init: expr(ExprKind::IntLit(1), 35, 36),
                    },
                    31,
                    37,
                ),
                stmt(
                    StmtKind::VarDecl {
                        name: "x".to_string(),
                        is_const: false,
                        ty: None,
                        init: expr(ExprKind::IntLit(2), 42, 43),
                    },
                    38,
                    44,
                ),
                stmt(
                    StmtKind::VarDecl {
                        name: "v".to_string(),
                        is_const: false,
                        ty: None,
                        init: expr(
                            ExprKind::Call {
                                callee: "jarl".to_string(),
                                callee_span: sp(50, 54),
                                args: vec![expr(ExprKind::IntLit(1), 55, 56)],
                            },
                            50,
                            57,
                        ),
                    },
                    46,
                    58,
                ),
                stmt(
                    StmtKind::Return(Some(expr(ExprKind::StringLit("mal".to_string()), 65, 70))),
                    60,
                    71,
                ),
            ],
            Type::Enterorl,
        );

        let errs = check(&prog).unwrap_err();
        assert!(errs.iter().any(|d| d.code == "E0203"));
        assert!(errs.iter().any(|d| d.code == "E0215"));
        assert!(errs.iter().any(|d| d.code == "E0210"));
    }

    #[test]
    fn checks_new_io_sys_time_and_text_builtins_valid_and_invalid() {
        let call = |name: &str, args: Vec<Expr>, s: usize, e: usize| {
            expr(
                ExprKind::Call {
                    callee: name.to_string(),
                    callee_span: sp(s, s + name.len()),
                    args,
                },
                s,
                e,
            )
        };
        let str_lit = |val: &str, s: usize, e: usize| expr(ExprKind::StringLit(val.to_string()), s, e);
        let int_lit = |val: i64, s: usize, e: usize| expr(ExprKind::IntLit(val), s, e);

        let valid_stmts = vec![
            stmt(
                StmtKind::VarDecl {
                    name: "args".to_string(),
                    is_const: false,
                    ty: Some(texpr(Type::Lista(Box::new(Type::Textorl)), 10, 19)),
                    init: call("traepacarl", vec![], 20, 33),
                },
                5,
                34,
            ),
            stmt(
                StmtKind::VarDecl {
                    name: "env".to_string(),
                    is_const: false,
                    ty: None,
                    init: call("entornorl", vec![str_lit("PATH", 45, 51)], 35, 52),
                },
                35,
                53,
            ),
            stmt(
                StmtKind::VarDecl {
                    name: "t".to_string(),
                    is_const: false,
                    ty: None,
                    init: call("tiempo_ms", vec![], 60, 71),
                },
                55,
                72,
            ),
            stmt(
                StmtKind::Expr(call("acostarl", vec![int_lit(10, 82, 84)], 74, 85)),
                74,
                86,
            ),
            stmt(
                StmtKind::Expr(call(
                    "escribir_ficherorl",
                    vec![str_lit("a.txt", 107, 114), str_lit("hola", 116, 122)],
                    88,
                    123,
                )),
                88,
                124,
            ),
            stmt(
                StmtKind::Expr(call(
                    "anadir_ficherorl",
                    vec![str_lit("a.txt", 143, 150), str_lit("!", 152, 155)],
                    126,
                    156,
                )),
                126,
                157,
            ),
            stmt(
                StmtKind::VarDecl {
                    name: "ex".to_string(),
                    is_const: false,
                    ty: None,
                    init: call("existe_ficherorl", vec![str_lit("a.txt", 177, 184)], 160, 185),
                },
                158,
                186,
            ),
            stmt(
                StmtKind::VarDecl {
                    name: "txt".to_string(),
                    is_const: false,
                    ty: None,
                    init: call("leer_ficherorl", vec![str_lit("a.txt", 205, 212)], 190, 213),
                },
                188,
                214,
            ),
            stmt(
                StmtKind::Expr(call("borrar_ficherorl", vec![str_lit("a.txt", 233, 240)], 216, 241)),
                216,
                242,
            ),
            stmt(
                StmtKind::VarDecl {
                    name: "partes".to_string(),
                    is_const: false,
                    ty: None,
                    init: call(
                        "partirl",
                        vec![expr(ExprKind::Ident("txt".to_string()), 255, 258), str_lit(",", 260, 263)],
                        246,
                        264,
                    ),
                },
                244,
                265,
            ),
            stmt(
                StmtKind::VarDecl {
                    name: "tiene".to_string(),
                    is_const: false,
                    ty: None,
                    init: call(
                        "tienerl",
                        vec![expr(ExprKind::Ident("txt".to_string()), 278, 281), str_lit("ho", 283, 287)],
                        268,
                        288,
                    ),
                },
                266,
                289,
            ),
            stmt(
                StmtKind::VarDecl {
                    name: "reemp".to_string(),
                    is_const: false,
                    ty: None,
                    init: call(
                        "reemplazarl",
                        vec![
                            expr(ExprKind::Ident("txt".to_string()), 305, 308),
                            str_lit("a", 310, 313),
                            str_lit("b", 315, 318),
                        ],
                        292,
                        319,
                    ),
                },
                290,
                320,
            ),
            stmt(
                StmtKind::VarDecl {
                    name: "rec".to_string(),
                    is_const: false,
                    ty: None,
                    init: call("recortarl", vec![str_lit("  x  ", 335, 342)], 324, 343),
                },
                322,
                344,
            ),
            stmt(
                StmtKind::VarDecl {
                    name: "may".to_string(),
                    is_const: false,
                    ty: None,
                    init: call("granderl", vec![str_lit("abc", 360, 365)], 347, 366),
                },
                345,
                367,
            ),
            stmt(
                StmtKind::VarDecl {
                    name: "min".to_string(),
                    is_const: false,
                    ty: None,
                    init: call("chicorl", vec![str_lit("ABC", 383, 388)], 370, 389),
                },
                368,
                390,
            ),
        ];

        let valid_prog = principal_with(valid_stmts, Type::Nadarl);
        let info = check(&valid_prog).expect("todas las llamadas válidas a los nuevos built-ins deberían pasar");
        assert_eq!(
            info.expr_types.get(&(20, 33)),
            Some(&Type::Lista(Box::new(Type::Textorl)))
        );
        assert_eq!(info.expr_types.get(&(35, 52)), Some(&Type::Textorl));
        assert_eq!(info.expr_types.get(&(60, 71)), Some(&Type::Enterorl));
        assert_eq!(info.expr_types.get(&(74, 85)), Some(&Type::Nadarl));
        assert_eq!(info.expr_types.get(&(88, 123)), Some(&Type::Nadarl));
        assert_eq!(info.expr_types.get(&(126, 156)), Some(&Type::Nadarl));
        assert_eq!(info.expr_types.get(&(160, 185)), Some(&Type::Booleanorl));
        assert_eq!(info.expr_types.get(&(190, 213)), Some(&Type::Textorl));
        assert_eq!(info.expr_types.get(&(216, 241)), Some(&Type::Nadarl));
        assert_eq!(
            info.expr_types.get(&(246, 264)),
            Some(&Type::Lista(Box::new(Type::Textorl)))
        );
        assert_eq!(info.expr_types.get(&(268, 288)), Some(&Type::Booleanorl));
        assert_eq!(info.expr_types.get(&(292, 319)), Some(&Type::Textorl));
        assert_eq!(info.expr_types.get(&(324, 343)), Some(&Type::Textorl));
        assert_eq!(info.expr_types.get(&(347, 366)), Some(&Type::Textorl));
        assert_eq!(info.expr_types.get(&(370, 389)), Some(&Type::Textorl));

        // Llamadas inválidas: aridad y tipos incorrectos + reserva de nombre de built-in
        let invalid_stmts = vec![
            stmt(
                StmtKind::Expr(call("traepacarl", vec![str_lit("x", 12, 15)], 1, 16)),
                1,
                17,
            ),
            stmt(
                StmtKind::Expr(call("tiempo_ms", vec![int_lit(1, 28, 29)], 18, 30)),
                18,
                31,
            ),
            stmt(
                StmtKind::Expr(call("acostarl", vec![str_lit("10", 40, 44)], 32, 45)),
                32,
                46,
            ),
            stmt(
                StmtKind::Expr(call("leer_ficherorl", vec![int_lit(1, 62, 63)], 47, 64)),
                47,
                65,
            ),
            stmt(
                StmtKind::Expr(call(
                    "escribir_ficherorl",
                    vec![str_lit("a", 85, 88)],
                    66,
                    89,
                )),
                66,
                90,
            ),
            stmt(
                StmtKind::Expr(call(
                    "anadir_ficherorl",
                    vec![int_lit(1, 108, 109), str_lit("b", 111, 114)],
                    91,
                    115,
                )),
                91,
                116,
            ),
            stmt(
                StmtKind::Expr(call(
                    "existe_ficherorl",
                    vec![expr(ExprKind::BoolLit(true), 134, 138)],
                    117,
                    139,
                )),
                117,
                140,
            ),
            stmt(
                StmtKind::Expr(call("borrar_ficherorl", vec![int_lit(2, 158, 159)], 141, 160)),
                141,
                161,
            ),
            stmt(
                StmtKind::Expr(call("entornorl", vec![int_lit(3, 172, 173)], 162, 174)),
                162,
                175,
            ),
            stmt(
                StmtKind::Expr(call(
                    "partirl",
                    vec![str_lit("a", 184, 187), int_lit(4, 189, 190)],
                    176,
                    191,
                )),
                176,
                192,
            ),
            stmt(
                StmtKind::Expr(call(
                    "tienerl",
                    vec![int_lit(5, 202, 203), str_lit("a", 205, 208)],
                    193,
                    209,
                )),
                193,
                210,
            ),
            stmt(
                StmtKind::Expr(call(
                    "reemplazarl",
                    vec![str_lit("a", 223, 226), str_lit("b", 228, 231)],
                    211,
                    232,
                )),
                211,
                233,
            ),
            stmt(
                StmtKind::Expr(call(
                    "reemplazarl",
                    vec![
                        str_lit("a", 246, 249),
                        int_lit(6, 251, 252),
                        str_lit("c", 254, 257),
                    ],
                    234,
                    258,
                )),
                234,
                259,
            ),
            stmt(
                StmtKind::Expr(call("recortarl", vec![int_lit(7, 270, 271)], 260, 272)),
                260,
                273,
            ),
            stmt(
                StmtKind::Expr(call("granderl", vec![int_lit(8, 286, 287)], 274, 288)),
                274,
                289,
            ),
            stmt(
                StmtKind::Expr(call("chicorl", vec![int_lit(9, 302, 303)], 290, 304)),
                290,
                305,
            ),
        ];

        let reserved_func = FuncDecl {
            is_exported: false,
            name: "acostarl".to_string(),
            name_span: sp(400, 407),
            params: vec![],
            return_type: texpr(Type::Nadarl, 411, 417),
            body: block(vec![], 418, 420),
            span: sp(392, 420),
        };
        let invalid_prog = Program {
            imports: vec![],
            externs: vec![],
            classes: vec![],
            functions: vec![
                FuncDecl {
                    is_exported: false,
                    name: "principal".to_string(),
                    name_span: sp(8, 17),
                    params: vec![],
                    return_type: texpr(Type::Nadarl, 21, 27),
                    body: block(invalid_stmts, 28, 350),
                    span: sp(0, 350),
                },
                reserved_func,
            ],
        };

        let errs = check(&invalid_prog).unwrap_err();
        let e0211_count = errs.iter().filter(|d| d.code == "E0211").count();
        assert_eq!(e0211_count, 16);
        assert!(errs.iter().any(|d| d.code == "E0201"));
    }

    #[test]
    fn validates_classes_inheritance_constructors_subtyping_and_polymorphism() {
        use crate::ast::{ClassDecl, ConstructorDecl, FieldDecl, MethodDecl};

        let animal = ClassDecl {
            name: "Animal".to_string(),
            name_span: sp(9, 15),
            parent: None,
            fields: vec![FieldDecl {
                name: "nombre".to_string(),
                ty: texpr(Type::Textorl, 25, 32),
                span: sp(18, 33),
            }],
            constructor: Some(ConstructorDecl {
                params: vec![Param {
                    name: "nombre".to_string(),
                    ty: texpr(Type::Textorl, 45, 52),
                    span: sp(37, 52),
                }],
                body: block(
                    vec![
                        stmt(
                            StmtKind::Assign {
                                target: AssignTarget::Field {
                                    object: expr(ExprKind::SelfRef, 55, 59),
                                    field: "nombre".to_string(),
                                    span: sp(55, 66),
                                },
                                value: expr(ExprKind::Ident("nombre".to_string()), 69, 75),
                            },
                            55,
                            76,
                        ),
                        stmt(StmtKind::Return(None), 77, 89),
                    ],
                    53,
                    90,
                ),
                span: sp(34, 90),
            }),
            methods: vec![MethodDecl {
                name: "hablar".to_string(),
                name_span: sp(100, 106),
                params: vec![],
                return_type: texpr(Type::Textorl, 112, 119),
                body: block(
                    vec![stmt(
                        StmtKind::Return(Some(expr(
                            ExprKind::FieldAccess {
                                object: Box::new(expr(ExprKind::SelfRef, 130, 134)),
                                field: "nombre".to_string(),
                                field_span: sp(135, 141),
                            },
                            130,
                            141,
                        ))),
                        121,
                        142,
                    )],
                    120,
                    143,
                ),
                span: sp(92, 143),
            }],
            span: sp(0, 144),
        };

        let perro = ClassDecl {
            name: "Perro".to_string(),
            name_span: sp(154, 159),
            parent: Some(("Animal".to_string(), sp(167, 173))),
            fields: vec![FieldDecl {
                name: "patas".to_string(),
                ty: texpr(Type::Enterorl, 184, 192),
                span: sp(176, 193),
            }],
            constructor: Some(ConstructorDecl {
                params: vec![
                    Param {
                        name: "nombre".to_string(),
                        ty: texpr(Type::Textorl, 208, 215),
                        span: sp(200, 215),
                    },
                    Param {
                        name: "patas".to_string(),
                        ty: texpr(Type::Enterorl, 224, 232),
                        span: sp(217, 232),
                    },
                ],
                body: block(
                    vec![
                        stmt(
                            StmtKind::Expr(expr(
                                ExprKind::MethodCall {
                                    object: Box::new(expr(ExprKind::SuperRef, 235, 241)),
                                    method: "parirl".to_string(),
                                    method_span: sp(242, 248),
                                    args: vec![expr(
                                        ExprKind::Ident("nombre".to_string()),
                                        249,
                                        255,
                                    )],
                                },
                                235,
                                256,
                            )),
                            235,
                            257,
                        ),
                        stmt(
                            StmtKind::Assign {
                                target: AssignTarget::Field {
                                    object: expr(ExprKind::SelfRef, 258, 262),
                                    field: "patas".to_string(),
                                    span: sp(258, 268),
                                },
                                value: expr(ExprKind::Ident("patas".to_string()), 271, 276),
                            },
                            258,
                            277,
                        ),
                    ],
                    233,
                    278,
                ),
                span: sp(194, 278),
            }),
            methods: vec![
                MethodDecl {
                    name: "hablar".to_string(),
                    name_span: sp(288, 294),
                    params: vec![],
                    return_type: texpr(Type::Textorl, 300, 307),
                    body: block(
                        vec![stmt(
                            StmtKind::Return(Some(expr(
                                ExprKind::Binary {
                                    op: BinOp::Add,
                                    left: Box::new(expr(
                                        ExprKind::MethodCall {
                                            object: Box::new(expr(ExprKind::SuperRef, 320, 326)),
                                            method: "hablar".to_string(),
                                            method_span: sp(327, 333),
                                            args: vec![],
                                        },
                                        320,
                                        335,
                                    )),
                                    right: Box::new(expr(
                                        ExprKind::StringLit(" guau".to_string()),
                                        338,
                                        345,
                                    )),
                                },
                                320,
                                345,
                            ))),
                            310,
                            346,
                        )],
                        308,
                        347,
                    ),
                    span: sp(280, 347),
                },
                MethodDecl {
                    name: "ladrar".to_string(),
                    name_span: sp(356, 362),
                    params: vec![],
                    return_type: texpr(Type::Enterorl, 368, 376),
                    body: block(
                        vec![stmt(
                            StmtKind::Return(Some(expr(
                                ExprKind::FieldAccess {
                                    object: Box::new(expr(ExprKind::SelfRef, 390, 394)),
                                    field: "patas".to_string(),
                                    field_span: sp(395, 400),
                                },
                                390,
                                400,
                            ))),
                            378,
                            401,
                        )],
                        377,
                        402,
                    ),
                    span: sp(348, 402),
                },
            ],
            span: sp(145, 403),
        };

        let vacia = ClassDecl {
            name: "Vacia".to_string(),
            name_span: sp(413, 418),
            parent: None,
            fields: vec![],
            constructor: None,
            methods: vec![],
            span: sp(404, 420),
        };

        let adoptar = FuncDecl {
            is_exported: false,
            name: "adoptar".to_string(),
            name_span: sp(430, 437),
            params: vec![Param {
                name: "a".to_string(),
                ty: texpr(Type::Class("Animal".to_string()), 441, 447),
                span: sp(438, 447),
            }],
            return_type: texpr(Type::Class("Animal".to_string()), 452, 458),
            body: block(
                vec![stmt(
                    StmtKind::Return(Some(expr(
                        ExprKind::Call {
                            callee: "Perro".to_string(),
                            callee_span: sp(472, 477),
                            args: vec![
                                expr(ExprKind::StringLit("Boby".to_string()), 478, 484),
                                expr(ExprKind::IntLit(4), 486, 487),
                            ],
                        },
                        472,
                        488,
                    ))),
                    460,
                    489,
                )],
                459,
                490,
            ),
            span: sp(422, 490),
        };

        let principal = FuncDecl {
            is_exported: false,
            name: "principal".to_string(),
            name_span: sp(500, 509),
            params: vec![],
            return_type: texpr(Type::Enterorl, 515, 523),
            body: block(
                vec![
                    stmt(
                        StmtKind::VarDecl {
                            name: "p".to_string(),
                            is_const: false,
                            ty: None,
                            init: expr(
                                ExprKind::Call {
                                    callee: "Perro".to_string(),
                                    callee_span: sp(535, 540),
                                    args: vec![
                                        expr(ExprKind::StringLit("Rex".to_string()), 541, 546),
                                        expr(ExprKind::IntLit(4), 548, 549),
                                    ],
                                },
                                535,
                                550,
                            ),
                        },
                        525,
                        551,
                    ),
                    stmt(
                        StmtKind::VarDecl {
                            name: "a".to_string(),
                            is_const: false,
                            ty: Some(texpr(Type::Class("Animal".to_string()), 560, 566)),
                            init: expr(ExprKind::Ident("p".to_string()), 569, 570),
                        },
                        552,
                        571,
                    ),
                    stmt(
                        StmtKind::Assign {
                            target: AssignTarget::Var {
                                name: "a".to_string(),
                                span: sp(572, 573),
                            },
                            value: expr(
                                ExprKind::Call {
                                    callee: "adoptar".to_string(),
                                    callee_span: sp(576, 583),
                                    args: vec![expr(ExprKind::Ident("p".to_string()), 584, 585)],
                                },
                                576,
                                586,
                            ),
                        },
                        572,
                        587,
                    ),
                    stmt(
                        StmtKind::VarDecl {
                            name: "manada".to_string(),
                            is_const: false,
                            ty: Some(texpr(
                                Type::Lista(Box::new(Type::Class("Animal".to_string()))),
                                600,
                                608,
                            )),
                            init: expr(ExprKind::ListLit(vec![]), 611, 613),
                        },
                        588,
                        614,
                    ),
                    stmt(
                        StmtKind::Expr(expr(
                            ExprKind::Call {
                                callee: "empujarl".to_string(),
                                callee_span: sp(615, 623),
                                args: vec![
                                    expr(ExprKind::Ident("manada".to_string()), 624, 630),
                                    expr(ExprKind::Ident("p".to_string()), 632, 633),
                                ],
                            },
                            615,
                            634,
                        )),
                        615,
                        635,
                    ),
                    stmt(
                        StmtKind::VarDecl {
                            name: "v".to_string(),
                            is_const: false,
                            ty: None,
                            init: expr(
                                ExprKind::Call {
                                    callee: "Vacia".to_string(),
                                    callee_span: sp(645, 650),
                                    args: vec![],
                                },
                                645,
                                652,
                            ),
                        },
                        636,
                        653,
                    ),
                    stmt(
                        StmtKind::VarDecl {
                            name: "voz".to_string(),
                            is_const: false,
                            ty: None,
                            init: expr(
                                ExprKind::MethodCall {
                                    object: Box::new(expr(
                                        ExprKind::Ident("a".to_string()),
                                        665,
                                        666,
                                    )),
                                    method: "hablar".to_string(),
                                    method_span: sp(667, 673),
                                    args: vec![],
                                },
                                665,
                                675,
                            ),
                        },
                        654,
                        676,
                    ),
                    stmt(
                        StmtKind::Return(Some(expr(
                            ExprKind::MethodCall {
                                object: Box::new(expr(ExprKind::Ident("p".to_string()), 690, 691)),
                                method: "ladrar".to_string(),
                                method_span: sp(692, 698),
                                args: vec![],
                            },
                            690,
                            700,
                        ))),
                        677,
                        701,
                    ),
                ],
                524,
                705,
            ),
            span: sp(492, 705),
        };

        let prog = Program {
            imports: vec![],
            externs: vec![],
            classes: vec![perro, animal, vacia], // Orden inverso para probar orden topológico
            functions: vec![adoptar, principal],
        };

        let info = check(&prog).expect("el programa OOP válido debería compilar sin errores");
        assert_eq!(
            info.expr_types.get(&(535, 550)),
            Some(&Type::Class("Perro".to_string()))
        );
        assert_eq!(
            info.expr_types.get(&(645, 652)),
            Some(&Type::Class("Vacia".to_string()))
        );
        assert_eq!(info.expr_types.get(&(665, 675)), Some(&Type::Textorl));
        assert_eq!(info.expr_types.get(&(690, 700)), Some(&Type::Enterorl));

        let perro_info = info.classes.get("Perro").expect("Perro debe estar en classes");
        assert_eq!(perro_info.parent.as_deref(), Some("Animal"));
        assert_eq!(
            perro_info.all_fields,
            vec![
                ("nombre".to_string(), Type::Textorl),
                ("patas".to_string(), Type::Enterorl),
            ]
        );
        assert_eq!(
            perro_info.constructor_params,
            vec![Type::Textorl, Type::Enterorl]
        );
        assert_eq!(
            perro_info.methods.get("hablar").map(|m| m.2.as_str()),
            Some("Perro")
        );
    }

    #[test]
    fn rejects_cyclic_inheritance_missing_field_and_yorl_outside_class() {
        use crate::ast::{ClassDecl, ConstructorDecl, FieldDecl, MethodDecl};

        let cls_a = ClassDecl {
            name: "A".to_string(),
            name_span: sp(9, 10),
            parent: Some(("B".to_string(), sp(18, 19))),
            fields: vec![FieldDecl {
                name: "x".to_string(),
                ty: texpr(Type::Enterorl, 24, 32),
                span: sp(20, 33),
            }],
            constructor: Some(ConstructorDecl {
                params: vec![],
                body: block(
                    vec![stmt(
                        StmtKind::Return(Some(expr(ExprKind::IntLit(1), 45, 46))),
                        38,
                        47,
                    )],
                    35,
                    48,
                ),
                span: sp(34, 48),
            }),
            methods: vec![],
            span: sp(0, 49),
        };
        let cls_b = ClassDecl {
            name: "B".to_string(),
            name_span: sp(59, 60),
            parent: Some(("A".to_string(), sp(68, 69))),
            fields: vec![],
            constructor: None,
            methods: vec![],
            span: sp(50, 72),
        };

        let base = ClassDecl {
            name: "Base".to_string(),
            name_span: sp(82, 86),
            parent: None,
            fields: vec![FieldDecl {
                name: "id".to_string(),
                ty: texpr(Type::Enterorl, 93, 101),
                span: sp(88, 102),
            }],
            constructor: None,
            methods: vec![MethodDecl {
                name: "saludar".to_string(),
                name_span: sp(110, 117),
                params: vec![],
                return_type: texpr(Type::Textorl, 123, 130),
                body: block(
                    vec![stmt(
                        StmtKind::Return(Some(expr(ExprKind::StringLit("hola".to_string()), 140, 146))),
                        132,
                        147,
                    )],
                    131,
                    148,
                ),
                span: sp(103, 148),
            }],
            span: sp(73, 149),
        };

        let hija = ClassDecl {
            name: "Hija".to_string(),
            name_span: sp(159, 163),
            parent: Some(("Base".to_string(), sp(171, 175))),
            fields: vec![FieldDecl {
                name: "id".to_string(),
                ty: texpr(Type::Enterorl, 182, 190),
                span: sp(177, 191),
            }],
            constructor: None,
            methods: vec![MethodDecl {
                name: "saludar".to_string(),
                name_span: sp(200, 207),
                params: vec![],
                return_type: texpr(Type::Enterorl, 213, 221), // firma incompatible
                body: block(
                    vec![stmt(
                        StmtKind::Return(Some(expr(ExprKind::IntLit(0), 230, 231))),
                        223,
                        232,
                    )],
                    222,
                    233,
                ),
                span: sp(192, 233),
            }],
            span: sp(150, 234),
        };

        let principal = FuncDecl {
            is_exported: false,
            name: "principal".to_string(),
            name_span: sp(245, 254),
            params: vec![],
            return_type: texpr(Type::Nadarl, 260, 266),
            body: block(
                vec![
                    stmt(
                        StmtKind::VarDecl {
                            name: "b".to_string(),
                            is_const: false,
                            ty: None,
                            init: expr(
                                ExprKind::Call {
                                    callee: "Base".to_string(),
                                    callee_span: sp(275, 279),
                                    args: vec![],
                                },
                                275,
                                281,
                            ),
                        },
                        268,
                        282,
                    ),
                    // Campo inexistente
                    stmt(
                        StmtKind::Expr(expr(
                            ExprKind::FieldAccess {
                                object: Box::new(expr(ExprKind::Ident("b".to_string()), 283, 284)),
                                field: "no_existe".to_string(),
                                field_span: sp(285, 294),
                            },
                            283,
                            294,
                        )),
                        283,
                        295,
                    ),
                    // yorl fuera de clase
                    stmt(
                        StmtKind::Expr(expr(ExprKind::SelfRef, 296, 300)),
                        296,
                        301,
                    ),
                ],
                267,
                305,
            ),
            span: sp(236, 305),
        };

        let prog = Program {
            imports: vec![],
            externs: vec![],
            classes: vec![cls_a, cls_b, base, hija],
            functions: vec![principal],
        };

        let errs = check(&prog).unwrap_err();
        assert!(errs.iter().any(|d| d.code == "E0216")); // herencia cíclica y override incompatible
        assert!(errs.iter().any(|d| d.code == "E0217")); // campo redeclarado y campo inexistente
        assert!(errs.iter().any(|d| d.code == "E0218")); // yorl fuera de clase
        assert!(errs.iter().any(|d| d.code == "E0210")); // return con valor en parirl
    }

    #[test]
    fn validates_maps_builtins_common_type_and_grijander() {
        use crate::ast::{ClassDecl, MethodDecl};

        let call = |name: &str, args: Vec<Expr>, s: usize, e: usize| {
            expr(
                ExprKind::Call {
                    callee: name.to_string(),
                    callee_span: sp(s, s + name.len()),
                    args,
                },
                s,
                e,
            )
        };
        let str_lit = |val: &str, s: usize, e: usize| expr(ExprKind::StringLit(val.to_string()), s, e);
        let int_lit = |val: i64, s: usize, e: usize| expr(ExprKind::IntLit(val), s, e);

        let animal = ClassDecl {
            name: "Animal".to_string(),
            name_span: sp(1, 7),
            parent: None,
            fields: vec![],
            constructor: None,
            methods: vec![],
            span: sp(0, 10),
        };
        let perro = ClassDecl {
            name: "Perro".to_string(),
            name_span: sp(12, 17),
            parent: Some(("Animal".to_string(), sp(25, 31))),
            fields: vec![],
            constructor: None,
            methods: vec![],
            span: sp(11, 35),
        };
        let gato = ClassDecl {
            name: "Gato".to_string(),
            name_span: sp(37, 41),
            parent: Some(("Animal".to_string(), sp(49, 55))),
            fields: vec![],
            constructor: None,
            methods: vec![MethodDecl {
                name: "miau".to_string(),
                name_span: sp(56, 60),
                params: vec![],
                return_type: texpr(Type::Nadarl, 62, 68),
                body: block(vec![], 69, 71),
                span: sp(56, 71),
            }],
            span: sp(36, 72),
        };

        let map_text_int = Type::Map(Box::new(Type::Textorl), Box::new(Type::Enterorl));

        let stmts = vec![
            // fistro vacio: maparl[textorl, enterorl] = maparl();
            stmt(
                StmtKind::VarDecl {
                    name: "vacio".to_string(),
                    is_const: false,
                    ty: Some(texpr(map_text_int.clone(), 105, 125)),
                    init: expr(ExprKind::MapLit(vec![]), 128, 136),
                },
                100,
                137,
            ),
            // fistro edades = maparl("ana": 30, "pepe": 40);
            stmt(
                StmtKind::VarDecl {
                    name: "edades".to_string(),
                    is_const: false,
                    ty: None,
                    init: expr(
                        ExprKind::MapLit(vec![
                            (str_lit("ana", 150, 155), int_lit(30, 157, 159)),
                            (str_lit("pepe", 161, 167), int_lit(40, 169, 171)),
                        ]),
                        145,
                        172,
                    ),
                },
                140,
                173,
            ),
            // edades["luis"] = 25;
            stmt(
                StmtKind::Assign {
                    target: AssignTarget::Index {
                        object: expr(ExprKind::Ident("edades".to_string()), 175, 181),
                        index: str_lit("luis", 182, 188),
                        span: sp(175, 189),
                    },
                    value: int_lit(25, 192, 194),
                },
                175,
                195,
            ),
            // fistro edad_ana = edades["ana"];
            stmt(
                StmtKind::VarDecl {
                    name: "edad_ana".to_string(),
                    is_const: false,
                    ty: None,
                    init: expr(
                        ExprKind::Index {
                            object: Box::new(expr(ExprKind::Ident("edades".to_string()), 205, 211)),
                            index: Box::new(str_lit("ana", 212, 217)),
                        },
                        205,
                        218,
                    ),
                },
                196,
                219,
            ),
            // tiene(edades, "ana"), quitarl(edades, "pepe"), claves(edades), largorl(edades)
            stmt(
                StmtKind::VarDecl {
                    name: "esta".to_string(),
                    is_const: false,
                    ty: None,
                    init: call(
                        "tiene",
                        vec![
                            expr(ExprKind::Ident("edades".to_string()), 230, 236),
                            str_lit("ana", 238, 243),
                        ],
                        220,
                        244,
                    ),
                },
                220,
                245,
            ),
            stmt(
                StmtKind::VarDecl {
                    name: "quitado".to_string(),
                    is_const: false,
                    ty: None,
                    init: call(
                        "quitarl",
                        vec![
                            expr(ExprKind::Ident("edades".to_string()), 260, 266),
                            str_lit("pepe", 268, 274),
                        ],
                        246,
                        275,
                    ),
                },
                246,
                276,
            ),
            stmt(
                StmtKind::VarDecl {
                    name: "ks".to_string(),
                    is_const: false,
                    ty: None,
                    init: call(
                        "claves",
                        vec![expr(ExprKind::Ident("edades".to_string()), 286, 292)],
                        277,
                        293,
                    ),
                },
                277,
                294,
            ),
            stmt(
                StmtKind::VarDecl {
                    name: "tam".to_string(),
                    is_const: false,
                    ty: None,
                    init: call(
                        "largorl",
                        vec![expr(ExprKind::Ident("edades".to_string()), 305, 311)],
                        295,
                        312,
                    ),
                },
                295,
                313,
            ),
            // fistro bichos = maparl(1: Perro(), 2: Gato()); -> maparl[enterorl, Animal]
            stmt(
                StmtKind::VarDecl {
                    name: "bichos".to_string(),
                    is_const: false,
                    ty: None,
                    init: expr(
                        ExprKind::MapLit(vec![
                            (int_lit(1, 325, 326), call("Perro", vec![], 328, 335)),
                            (int_lit(2, 337, 338), call("Gato", vec![], 340, 346)),
                        ]),
                        320,
                        347,
                    ),
                },
                315,
                348,
            ),
            // grijander (k en claves(edades)) { tedacuen (k == "ana") { siguejarl; } quietorl; }
            stmt(
                StmtKind::ForIn {
                    var_name: "k".to_string(),
                    var_span: sp(360, 361),
                    iterable: expr(ExprKind::Ident("ks".to_string()), 365, 367),
                    body: block(
                        vec![
                            stmt(
                                StmtKind::If {
                                    cond: expr(
                                        ExprKind::Binary {
                                            op: BinOp::Eq,
                                            left: Box::new(expr(ExprKind::Ident("k".to_string()), 375, 376)),
                                            right: Box::new(str_lit("ana", 380, 385)),
                                        },
                                        375,
                                        385,
                                    ),
                                    then_block: block(
                                        vec![stmt(StmtKind::Continue, 388, 398)],
                                        387,
                                        399,
                                    ),
                                    else_branch: None,
                                },
                                370,
                                400,
                            ),
                            stmt(StmtKind::Break, 402, 411),
                        ],
                        369,
                        412,
                    ),
                },
                350,
                413,
            ),
            stmt(
                StmtKind::Return(Some(expr(ExprKind::Ident("tam".to_string()), 420, 423))),
                414,
                424,
            ),
        ];

        let prog = Program {
            imports: vec![],
            externs: vec![],
            classes: vec![animal, perro, gato],
            functions: vec![FuncDecl {
                is_exported: false,
                name: "principal".to_string(),
                name_span: sp(80, 89),
                params: vec![],
                return_type: texpr(Type::Enterorl, 90, 98),
                body: block(stmts, 99, 430),
                span: sp(75, 430),
            }],
        };

        let info = check(&prog).expect("el uso válido de maparl, built-ins y grijander debería compilar");
        assert_eq!(info.var_types.get(&(100, 137)), Some(&map_text_int));
        assert_eq!(info.expr_types.get(&(128, 136)), Some(&map_text_int));
        assert_eq!(info.expr_types.get(&(145, 172)), Some(&map_text_int));
        assert_eq!(info.expr_types.get(&(205, 218)), Some(&Type::Enterorl));
        assert_eq!(info.expr_types.get(&(220, 244)), Some(&Type::Booleanorl));
        assert_eq!(info.expr_types.get(&(246, 275)), Some(&Type::Booleanorl));
        assert_eq!(
            info.expr_types.get(&(277, 293)),
            Some(&Type::Lista(Box::new(Type::Textorl)))
        );
        assert_eq!(info.expr_types.get(&(295, 312)), Some(&Type::Enterorl));
        assert_eq!(
            info.expr_types.get(&(320, 347)),
            Some(&Type::Map(
                Box::new(Type::Enterorl),
                Box::new(Type::Class("Animal".to_string()))
            ))
        );
    }

    #[test]
    fn rejects_invalid_maps_builtins_and_grijander() {
        let call = |name: &str, args: Vec<Expr>, s: usize, e: usize| {
            expr(
                ExprKind::Call {
                    callee: name.to_string(),
                    callee_span: sp(s, s + name.len()),
                    args,
                },
                s,
                e,
            )
        };
        let str_lit = |val: &str, s: usize, e: usize| expr(ExprKind::StringLit(val.to_string()), s, e);
        let int_lit = |val: i64, s: usize, e: usize| expr(ExprKind::IntLit(val), s, e);

        let stmts = vec![
            // Clave decimarl en anotación -> E0215
            stmt(
                StmtKind::VarDecl {
                    name: "m_dec".to_string(),
                    is_const: false,
                    ty: Some(texpr(
                        Type::Map(Box::new(Type::Decimarl), Box::new(Type::Enterorl)),
                        10,
                        30,
                    )),
                    init: expr(ExprKind::MapLit(vec![]), 33, 41),
                },
                5,
                42,
            ),
            // Clave nadarl en anotación -> E0215
            stmt(
                StmtKind::VarDecl {
                    name: "m_nad".to_string(),
                    is_const: false,
                    ty: Some(texpr(
                        Type::Map(Box::new(Type::Nadarl), Box::new(Type::Textorl)),
                        45,
                        65,
                    )),
                    init: expr(ExprKind::MapLit(vec![]), 68, 76),
                },
                43,
                77,
            ),
            // Valor nadarl en anotación -> E0215
            stmt(
                StmtKind::VarDecl {
                    name: "m_val_nad".to_string(),
                    is_const: false,
                    ty: Some(texpr(
                        Type::Map(Box::new(Type::Textorl), Box::new(Type::Nadarl)),
                        80,
                        100,
                    )),
                    init: expr(ExprKind::MapLit(vec![]), 103, 111),
                },
                78,
                112,
            ),
            // maparl() sin anotación -> E0215
            stmt(
                StmtKind::VarDecl {
                    name: "sin_tipo".to_string(),
                    is_const: false,
                    ty: None,
                    init: expr(ExprKind::MapLit(vec![]), 125, 133),
                },
                115,
                134,
            ),
            // Literal con clave booleana inválida -> E0212
            stmt(
                StmtKind::Expr(expr(
                    ExprKind::MapLit(vec![(expr(ExprKind::BoolLit(true), 140, 144), int_lit(1, 146, 147))]),
                    136,
                    148,
                )),
                135,
                149,
            ),
            // Literal con claves heterogéneas -> E0212
            stmt(
                StmtKind::Expr(expr(
                    ExprKind::MapLit(vec![
                        (str_lit("a", 155, 158), int_lit(1, 160, 161)),
                        (int_lit(2, 163, 164), int_lit(3, 166, 167)),
                    ]),
                    150,
                    168,
                )),
                150,
                169,
            ),
            // Mapa válido para probar indexación y built-ins erróneos
            stmt(
                StmtKind::VarDecl {
                    name: "m".to_string(),
                    is_const: false,
                    ty: None,
                    init: expr(
                        ExprKind::MapLit(vec![(str_lit("ok", 180, 184), int_lit(1, 186, 187))]),
                        175,
                        188,
                    ),
                },
                170,
                189,
            ),
            // Lectura con clave de tipo incorrecto -> E0212
            stmt(
                StmtKind::Expr(expr(
                    ExprKind::Index {
                        object: Box::new(expr(ExprKind::Ident("m".to_string()), 190, 191)),
                        index: Box::new(int_lit(9, 192, 193)),
                    },
                    190,
                    194,
                )),
                190,
                195,
            ),
            // Escritura con clave incorrecta -> E0212, y valor incorrecto -> E0207
            stmt(
                StmtKind::Assign {
                    target: AssignTarget::Index {
                        object: expr(ExprKind::Ident("m".to_string()), 196, 197),
                        index: int_lit(5, 198, 199),
                        span: sp(196, 200),
                    },
                    value: str_lit("mal", 203, 208),
                },
                196,
                209,
            ),
            // Built-ins inválidos: tiene(m, 5), quitarl(5, "a"), claves(5), largorl(5) -> 4x E0211
            stmt(
                StmtKind::Expr(call(
                    "tiene",
                    vec![
                        expr(ExprKind::Ident("m".to_string()), 216, 217),
                        int_lit(5, 219, 220),
                    ],
                    210,
                    221,
                )),
                210,
                222,
            ),
            stmt(
                StmtKind::Expr(call(
                    "quitarl",
                    vec![int_lit(5, 232, 233), str_lit("a", 235, 238)],
                    223,
                    239,
                )),
                223,
                240,
            ),
            stmt(
                StmtKind::Expr(call("claves", vec![int_lit(5, 248, 249)], 241, 250)),
                241,
                251,
            ),
            stmt(
                StmtKind::Expr(call("largorl", vec![int_lit(5, 260, 261)], 252, 262)),
                252,
                263,
            ),
            // grijander sobre un diccionario directamente (no es lista) -> E0208
            stmt(
                StmtKind::ForIn {
                    var_name: "item".to_string(),
                    var_span: sp(275, 279),
                    iterable: expr(ExprKind::Ident("m".to_string()), 283, 284),
                    body: block(vec![], 285, 287),
                },
                265,
                288,
            ),
            // La variable del bucle `item` no debe existir fuera del grijander -> E0204
            stmt(
                StmtKind::Expr(expr(ExprKind::Ident("item".to_string()), 290, 294)),
                290,
                295,
            ),
        ];

        let prog = principal_with(stmts, Type::Nadarl);
        let errs = check(&prog).unwrap_err();
        assert_eq!(errs.iter().filter(|d| d.code == "E0215").count(), 4);
        assert_eq!(errs.iter().filter(|d| d.code == "E0212").count(), 4);
        assert!(errs.iter().any(|d| d.code == "E0207"));
        assert_eq!(errs.iter().filter(|d| d.code == "E0211").count(), 4);
        assert!(errs.iter().any(|d| d.code == "E0208"));
        assert!(errs.iter().any(|d| d.code == "E0204"));
    }

    #[test]
    fn validates_externorl_exportarl_check_library_and_ejecutarl() {
        // 1) Librería válida con externorl, exportarl y llamada a extern + ejecutarl (sin principal)
        let ext_sumar = ExternDecl {
            name: "c_sumar".to_string(),
            name_span: sp(18, 25),
            params: vec![
                Param {
                    name: "a".to_string(),
                    ty: texpr(Type::Enterorl, 29, 37),
                    span: sp(26, 37),
                },
                Param {
                    name: "b".to_string(),
                    ty: texpr(Type::Decimarl, 42, 50),
                    span: sp(39, 50),
                },
                Param {
                    name: "ok".to_string(),
                    ty: texpr(Type::Booleanorl, 56, 66),
                    span: sp(52, 66),
                },
                Param {
                    name: "msg".to_string(),
                    ty: texpr(Type::Textorl, 73, 80),
                    span: sp(68, 80),
                },
            ],
            return_type: texpr(Type::Enterorl, 85, 93),
            span: sp(0, 94),
        };
        let ext_log = ExternDecl {
            name: "c_log".to_string(),
            name_span: sp(113, 118),
            params: vec![Param {
                name: "msg".to_string(),
                ty: texpr(Type::Textorl, 125, 132),
                span: sp(120, 132),
            }],
            return_type: texpr(Type::Nadarl, 137, 143),
            span: sp(95, 144),
        };

        let exported_fn = FuncDecl {
            is_exported: true,
            name: "mi_api".to_string(),
            name_span: sp(163, 169),
            params: vec![Param {
                name: "cmd".to_string(),
                ty: texpr(Type::Textorl, 176, 183),
                span: sp(171, 183),
            }],
            return_type: texpr(Type::Enterorl, 188, 196),
            body: block(
                vec![
                    stmt(
                        StmtKind::Expr(expr(
                            ExprKind::Call {
                                callee: "c_log".to_string(),
                                callee_span: sp(200, 205),
                                args: vec![expr(ExprKind::Ident("cmd".to_string()), 206, 209)],
                            },
                            200,
                            210,
                        )),
                        200,
                        211,
                    ),
                    stmt(
                        StmtKind::VarDecl {
                            name: "rc".to_string(),
                            is_const: false,
                            ty: None,
                            init: expr(
                                ExprKind::Call {
                                    callee: "ejecutarl".to_string(),
                                    callee_span: sp(224, 233),
                                    args: vec![expr(ExprKind::Ident("cmd".to_string()), 234, 237)],
                                },
                                224,
                                238,
                            ),
                        },
                        212,
                        239,
                    ),
                    stmt(
                        StmtKind::Return(Some(expr(
                            ExprKind::Call {
                                callee: "c_sumar".to_string(),
                                callee_span: sp(255, 262),
                                args: vec![
                                    expr(ExprKind::Ident("rc".to_string()), 263, 265),
                                    expr(ExprKind::FloatLit(1.5), 267, 270),
                                    expr(ExprKind::BoolLit(true), 272, 276),
                                    expr(ExprKind::Ident("cmd".to_string()), 278, 281),
                                ],
                            },
                            255,
                            282,
                        ))),
                        245,
                        283,
                    ),
                ],
                197,
                285,
            ),
            span: sp(145, 285),
        };

        let lib_prog = Program {
            imports: vec![],
            externs: vec![ext_sumar, ext_log],
            classes: vec![],
            functions: vec![exported_fn],
        };

        // `check` exige `principal`, `check_library` no
        let errs_exec = check(&lib_prog).unwrap_err();
        assert!(errs_exec.iter().any(|d| d.code == "E0202"));

        let lib_info = check_library(&lib_prog).expect("check_library debería aceptar librería sin principal");
        assert!(lib_info.externs.contains_key("c_sumar"));
        assert!(lib_info.externs.contains_key("c_log"));
        assert!(lib_info.functions.contains_key("c_sumar"));
        assert!(lib_info.functions.contains_key("c_log"));
        assert!(lib_info.functions.contains_key("mi_api"));
        assert!(!lib_info.externs.contains_key("mi_api"));
        assert_eq!(lib_info.expr_types.get(&(224, 238)), Some(&Type::Enterorl));
        assert_eq!(lib_info.expr_types.get(&(255, 282)), Some(&Type::Enterorl));
    }

    #[test]
    fn rejects_invalid_ffi_types_collisions_and_bad_ejecutarl() {
        let cosa = ClassDecl {
            name: "Cosa".to_string(),
            name_span: sp(9, 13),
            parent: None,
            fields: vec![],
            constructor: None,
            methods: vec![],
            span: sp(0, 16),
        };

        // Colisión con built-in, colisión con clase, extern duplicado, param lista y retorno clase
        let ext_builtin = ExternDecl {
            name: "ejecutarl".to_string(),
            name_span: sp(20, 29),
            params: vec![],
            return_type: texpr(Type::Nadarl, 33, 39),
            span: sp(17, 40),
        };
        let ext_cls = ExternDecl {
            name: "Cosa".to_string(),
            name_span: sp(45, 49),
            params: vec![],
            return_type: texpr(Type::Nadarl, 53, 59),
            span: sp(41, 60),
        };
        let ext_ok = ExternDecl {
            name: "dup_ext".to_string(),
            name_span: sp(65, 72),
            params: vec![],
            return_type: texpr(Type::Enterorl, 76, 84),
            span: sp(61, 85),
        };
        let ext_dup = ExternDecl {
            name: "dup_ext".to_string(),
            name_span: sp(90, 97),
            params: vec![],
            return_type: texpr(Type::Enterorl, 101, 109),
            span: sp(86, 110),
        };
        let ext_bad_types = ExternDecl {
            name: "ext_malo".to_string(),
            name_span: sp(115, 123),
            params: vec![Param {
                name: "xs".to_string(),
                ty: texpr(Type::Lista(Box::new(Type::Enterorl)), 128, 138),
                span: sp(124, 138),
            }],
            return_type: texpr(Type::Class("Cosa".to_string()), 143, 147),
            span: sp(111, 148),
        };

        // Función normal que colisiona con externorl
        let fn_collide_ext = FuncDecl {
            is_exported: false,
            name: "dup_ext".to_string(),
            name_span: sp(155, 162),
            params: vec![],
            return_type: texpr(Type::Nadarl, 166, 172),
            body: block(vec![], 173, 175),
            span: sp(150, 175),
        };

        // Función exportarl con tipos incompatibles con FFI C (maparl en param, lista en retorno)
        let fn_bad_export = FuncDecl {
            is_exported: true,
            name: "exp_malo".to_string(),
            name_span: sp(185, 193),
            params: vec![Param {
                name: "m".to_string(),
                ty: texpr(
                    Type::Map(Box::new(Type::Textorl), Box::new(Type::Enterorl)),
                    197,
                    221,
                ),
                span: sp(194, 221),
            }],
            return_type: texpr(Type::Lista(Box::new(Type::Textorl)), 226, 235),
            body: block(vec![], 236, 238),
            span: sp(176, 238),
        };

        // Llamadas inválidas a ejecutarl
        let principal = FuncDecl {
            is_exported: false,
            name: "principal".to_string(),
            name_span: sp(245, 254),
            params: vec![],
            return_type: texpr(Type::Nadarl, 258, 264),
            body: block(
                vec![
                    stmt(
                        StmtKind::Expr(expr(
                            ExprKind::Call {
                                callee: "ejecutarl".to_string(),
                                callee_span: sp(270, 279),
                                args: vec![expr(ExprKind::IntLit(123), 280, 283)],
                            },
                            270,
                            284,
                        )),
                        270,
                        285,
                    ),
                    stmt(
                        StmtKind::Expr(expr(
                            ExprKind::Call {
                                callee: "ejecutarl".to_string(),
                                callee_span: sp(290, 299),
                                args: vec![],
                            },
                            290,
                            301,
                        )),
                        290,
                        302,
                    ),
                ],
                265,
                305,
            ),
            span: sp(240, 305),
        };

        let prog = Program {
            imports: vec![],
            externs: vec![ext_builtin, ext_cls, ext_ok, ext_dup, ext_bad_types],
            classes: vec![cosa],
            functions: vec![fn_collide_ext, fn_bad_export, principal],
        };

        let errs = check(&prog).unwrap_err();
        // 4 colisiones E0201: ext_builtin, ext_cls, ext_dup, fn_collide_ext
        assert_eq!(errs.iter().filter(|d| d.code == "E0201").count(), 4);
        // 4 errores E0215 de compatibilidad FFI C: 2 en ext_bad_types + 2 en fn_bad_export
        assert_eq!(errs.iter().filter(|d| d.code == "E0215").count(), 4);
        // 2 errores E0211 de ejecutarl (tipo y aridad)
        assert_eq!(errs.iter().filter(|d| d.code == "E0211").count(), 2);
    }
}
