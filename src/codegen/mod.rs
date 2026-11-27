pub mod chpu;
mod chpu_rt;

pub use chpu::generate_chpu;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use crate::ast::{
    AssignTarget, BinOp, Block, ClassDecl, ElseBranch, Expr, ExprKind, FuncDecl, MethodDecl,
    Param, Program, Stmt, StmtKind, Type, UnaryOp,
};
use crate::sema::TypeInfo;
use crate::span::Span;

pub const RUNTIME_H: &str = include_str!("../../runtime/chiquito_rt.h");
pub const RUNTIME_C: &str = include_str!("../../runtime/chiquito_rt.c");

/// Genera código C11 estricto y portable a partir de un programa ChiquitoRL tipado.
pub fn generate_c(program: &Program, type_info: &TypeInfo, source_name: &str) -> String {
    let mut gen = Codegen::new(program, type_info, source_name);
    gen.generate(program, false)
}

/// Genera código C11 para una librería nativa sin `main` y con wrappers públicos ABI C para `exportarl`.
pub fn generate_c_library(program: &Program, type_info: &TypeInfo, source_name: &str) -> String {
    let mut gen = Codegen::new(program, type_info, source_name);
    gen.generate(program, true)
}

/// Genera una cabecera C11 (`.h`) con las declaraciones ABI C de las funciones `exportarl`.
pub fn generate_c_header(program: &Program, guard_name: &str) -> String {
    let guard = normalize_header_guard(guard_name);
    let mut out = String::new();
    out.push_str("/* Cabecera C11 generada por ChiquitoRL */\n");
    let _ = writeln!(out, "#ifndef {guard}");
    let _ = writeln!(out, "#define {guard}\n");
    out.push_str("#include <stdint.h>\n");
    out.push_str("#include <stdbool.h>\n\n");
    out.push_str("#ifdef __cplusplus\n");
    out.push_str("extern \"C\" {\n");
    out.push_str("#endif\n\n");

    for func in program.functions.iter().filter(|f| f.is_exported) {
        let ffi_ret = ffi_c_type(&func.return_type.ty);
        let params = ffi_param_list(&func.params);
        let _ = writeln!(out, "{ffi_ret} {}({params});", func.name);
    }

    out.push_str("\n#ifdef __cplusplus\n");
    out.push_str("}\n");
    out.push_str("#endif\n\n");
    let _ = writeln!(out, "#endif /* {guard} */");
    out
}

enum LoopArenaMode {
    None,
    Scratch(String),
    Compact {
        mark_name: String,
        arr_name: String,
        live_vars: Vec<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArenaQueryKind {
    Any,
    ClassOnly,
}

struct Codegen<'a> {
    type_info: &'a TypeInfo,
    source_name_lit: String,
    func_sigs: HashMap<String, (Vec<Type>, Type)>,
    func_uses_arena: HashMap<String, bool>,
    ctor_uses_arena: HashMap<String, bool>,
    method_uses_arena: HashMap<(String, String), bool>,
    func_uses_class: HashMap<String, bool>,
    ctor_uses_class: HashMap<String, bool>,
    method_uses_class: HashMap<(String, String), bool>,
    class_ids: HashMap<String, i32>,
    current_class: Option<String>,
    scopes: Vec<HashMap<String, (String, Type)>>,
    scope_frees: Vec<Vec<String>>,
    used_names_in_fn: HashMap<String, usize>,
    current_func: String,
    current_ret_type: Type,
    has_fn_arena: bool,
    try_depth: usize,
    loop_try_depths: Vec<usize>,
    loop_scope_depths: Vec<usize>,
    loop_marks: Vec<LoopArenaMode>,
    loop_mark_counter: usize,
    tmp_counter: usize,
    /// (type_tag, elem_c_type) -> needs push helper
    push_helpers: BTreeMap<String, String>,
    /// (type_tag, elem_c_type) -> needs pop helper
    pop_helpers: BTreeMap<String, String>,
    /// (type_tag, len) -> elem_ty
    list_lit_helpers: BTreeMap<(String, usize), Type>,
    /// (map_tag, len) -> (key_ty, val_ty)
    map_lit_helpers: BTreeMap<(String, usize), (Type, Type)>,
    /// map_tag -> (key_ty, val_ty)
    map_put_helpers: BTreeMap<String, (Type, Type)>,
    /// Funciones auxiliares para imprimir listas anidadas si hiciera falta
    nested_list_print_needed: BTreeSet<String>,
}

impl<'a> Codegen<'a> {
    fn new(program: &Program, type_info: &'a TypeInfo, source_name: &str) -> Self {
        let mut func_sigs = HashMap::new();
        for f in &program.functions {
            let params = f.params.iter().map(|p| p.ty.ty.clone()).collect();
            func_sigs.insert(f.name.clone(), (params, f.return_type.ty.clone()));
        }

        Self {
            type_info,
            source_name_lit: c_string_lit(source_name),
            func_sigs,
            func_uses_arena: HashMap::new(),
            ctor_uses_arena: HashMap::new(),
            method_uses_arena: HashMap::new(),
            func_uses_class: HashMap::new(),
            ctor_uses_class: HashMap::new(),
            method_uses_class: HashMap::new(),
            class_ids: HashMap::new(),
            current_class: None,
            scopes: Vec::new(),
            scope_frees: Vec::new(),
            used_names_in_fn: HashMap::new(),
            current_func: String::new(),
            current_ret_type: Type::Nadarl,
            has_fn_arena: false,
            try_depth: 0,
            loop_try_depths: Vec::new(),
            loop_scope_depths: Vec::new(),
            loop_marks: Vec::new(),
            loop_mark_counter: 0,
            tmp_counter: 0,
            push_helpers: BTreeMap::new(),
            pop_helpers: BTreeMap::new(),
            list_lit_helpers: BTreeMap::new(),
            map_lit_helpers: BTreeMap::new(),
            map_put_helpers: BTreeMap::new(),
            nested_list_print_needed: BTreeSet::new(),
        }
    }

    fn compute_arenas(&mut self, program: &Program) {
        self.func_uses_arena.clear();
        self.ctor_uses_arena.clear();
        self.method_uses_arena.clear();
        self.func_uses_class.clear();
        self.ctor_uses_class.clear();
        self.method_uses_class.clear();
        loop {
            let mut changed = false;
            self.current_class = None;
            for func in &program.functions {
                if !self.func_uses_class.get(&func.name).copied().unwrap_or(false)
                    && (type_contains_class(&func.return_type.ty)
                        || self.block_uses_class(&func.body))
                {
                    self.func_uses_class.insert(func.name.clone(), true);
                    changed = true;
                }
                if !self.func_uses_arena.get(&func.name).copied().unwrap_or(false)
                    && (matches!(func.return_type.ty, Type::Textorl)
                        || type_contains_class(&func.return_type.ty)
                        || self.block_uses_arena(&func.body))
                {
                    self.func_uses_arena.insert(func.name.clone(), true);
                    changed = true;
                }
            }
            for cls in &program.classes {
                self.current_class = Some(cls.name.clone());
                if let Some(ctor) = &cls.constructor {
                    if !self.ctor_uses_class.get(&cls.name).copied().unwrap_or(false)
                        && self.block_uses_class(&ctor.body)
                    {
                        self.ctor_uses_class.insert(cls.name.clone(), true);
                        changed = true;
                    }
                    if !self.ctor_uses_arena.get(&cls.name).copied().unwrap_or(false)
                        && self.block_uses_arena(&ctor.body)
                    {
                        self.ctor_uses_arena.insert(cls.name.clone(), true);
                        changed = true;
                    }
                }
                for method in &cls.methods {
                    let key = (cls.name.clone(), method.name.clone());
                    if !self.method_uses_class.get(&key).copied().unwrap_or(false)
                        && (type_contains_class(&method.return_type.ty)
                            || self.block_uses_class(&method.body))
                    {
                        self.method_uses_class.insert(key.clone(), true);
                        changed = true;
                    }
                    if !self.method_uses_arena.get(&key).copied().unwrap_or(false)
                        && (matches!(method.return_type.ty, Type::Textorl)
                            || type_contains_class(&method.return_type.ty)
                            || self.block_uses_arena(&method.body))
                    {
                        self.method_uses_arena.insert(key, true);
                        changed = true;
                    }
                }
            }
            self.current_class = None;
            if !changed {
                break;
            }
        }
    }

    fn topological_class_order<'b>(&self, program: &'b Program) -> Vec<&'b ClassDecl> {
        let by_name: HashMap<&str, &'b ClassDecl> = program
            .classes
            .iter()
            .map(|c| (c.name.as_str(), c))
            .collect();
        let mut visited: HashSet<&str> = HashSet::new();
        let mut visiting: HashSet<&str> = HashSet::new();
        let mut order: Vec<&'b ClassDecl> = Vec::with_capacity(program.classes.len());

        fn visit<'b>(
            name: &'b str,
            by_name: &HashMap<&'b str, &'b ClassDecl>,
            type_info: &TypeInfo,
            visited: &mut HashSet<&'b str>,
            visiting: &mut HashSet<&'b str>,
            order: &mut Vec<&'b ClassDecl>,
        ) {
            if visited.contains(name) || visiting.contains(name) {
                return;
            }
            visiting.insert(name);
            if let Some(cls) = by_name.get(name).copied() {
                let parent_name = cls
                    .parent
                    .as_ref()
                    .map(|(p, _)| p.as_str())
                    .or_else(|| {
                        type_info
                            .classes
                            .get(name)
                            .and_then(|ci| ci.parent.as_deref())
                    });
                if let Some(p) = parent_name {
                    if let Some((p_key, _)) = by_name.get_key_value(p) {
                        visit(p_key, by_name, type_info, visited, visiting, order);
                    }
                }
                visited.insert(name);
                order.push(cls);
            }
            visiting.remove(name);
        }

        for cls in &program.classes {
            visit(
                cls.name.as_str(),
                &by_name,
                self.type_info,
                &mut visited,
                &mut visiting,
                &mut order,
            );
        }
        order
    }

    fn generate(&mut self, program: &Program, is_library: bool) -> String {
        let topo_classes = self.topological_class_order(program);
        self.class_ids.clear();
        for (idx, cls) in topo_classes.iter().enumerate() {
            self.class_ids.insert(cls.name.clone(), (idx + 1) as i32);
        }

        self.compute_arenas(program);

        let mut classes_buf = String::new();
        self.emit_class_impls(&topo_classes, &mut classes_buf);

        let mut funcs_buf = String::new();
        for func in &program.functions {
            self.emit_function(func, &mut funcs_buf);
            funcs_buf.push('\n');
        }

        let mut out = String::new();
        out.push_str("/* Generado por ChiquitoRL (C11) */\n");
        out.push_str("#include \"chiquito_rt.h\"\n");
        out.push_str("#include <stdint.h>\n");
        out.push_str("#include <stdbool.h>\n");
        out.push_str("#include <stddef.h>\n");
        out.push_str("#include <stdlib.h>\n");
        out.push_str("#include <setjmp.h>\n\n");

        if !program.externs.is_empty() {
            out.push_str("/* Declaraciones FFI externas (externorl) */\n");
            for ext in &program.externs {
                let ffi_ret = ffi_c_type(&ext.return_type.ty);
                let ffi_params = ffi_param_list(&ext.params);
                let _ = writeln!(out, "extern {ffi_ret} {}({ffi_params});", ext.name);
            }
            out.push('\n');
        }

        self.emit_class_structs(&topo_classes, &mut out);
        self.emit_helpers(&mut out);
        self.emit_class_prototypes(&topo_classes, &mut out);

        if !program.functions.is_empty() {
            out.push_str("/* Prototipos de funciones */\n");
            for func in &program.functions {
                self.emit_prototype(func, &mut out);
                out.push_str(";\n");
            }
            out.push('\n');
        }

        out.push_str(&classes_buf);
        out.push_str(&funcs_buf);

        if is_library {
            self.emit_exported_wrappers(program, &mut out);
        } else {
            // Punto de entrada C estándar
            out.push_str("int main(int argc, char **argv) {\n");
            out.push_str("    cqt_rt_init_args(argc, argv);\n");
            let principal_ret = program
                .functions
                .iter()
                .find(|f| f.name == "principal")
                .map(|f| &f.return_type.ty);
            match principal_ret {
                Some(Type::Enterorl) => {
                    out.push_str("    return (int)cqt_fn_principal();\n");
                }
                Some(_) => {
                    out.push_str("    cqt_fn_principal();\n");
                    out.push_str("    return 0;\n");
                }
                None => {
                    out.push_str("    return 0;\n");
                }
            }
            out.push_str("}\n");
        }

        out
    }

    fn emit_exported_wrappers(&self, program: &Program, out: &mut String) {
        let exported: Vec<&FuncDecl> = program.functions.iter().filter(|f| f.is_exported).collect();
        if exported.is_empty() {
            return;
        }
        out.push_str("/* Wrappers públicos con ABI C (exportarl) */\n");
        for func in exported {
            let ret_ty = &func.return_type.ty;
            let ffi_ret = ffi_c_type(ret_ty);
            let params_str = ffi_param_list(&func.params);
            let _ = writeln!(out, "{ffi_ret} {}({params_str}) {{", func.name);
            out.push_str("    cqt_rt_init();\n");

            let call_args: Vec<String> = func
                .params
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let p_name = sanitize_ffi_param_name(&p.name, i);
                    if matches!(p.ty.ty, Type::Textorl) {
                        format!("cqt_str_from_lit({p_name})")
                    } else {
                        p_name
                    }
                })
                .collect();
            let call_expr = format!("cqt_fn_{}({})", func.name, call_args.join(", "));

            match ret_ty {
                Type::Nadarl => {
                    let _ = writeln!(out, "    {call_expr};");
                }
                Type::Textorl => {
                    let _ = writeln!(out, "    CqtStr __res = {call_expr};");
                    out.push_str("    return cqt_str_heap_dup(__res).data;\n");
                }
                _ => {
                    let _ = writeln!(out, "    return {call_expr};");
                }
            }
            out.push_str("}\n\n");
        }
    }

    fn emit_class_structs(&self, topo_classes: &[&ClassDecl], out: &mut String) {
        if topo_classes.is_empty() {
            return;
        }
        out.push_str("/* Declaraciones adelantadas y estructuras de clases */\n");
        for cls in topo_classes {
            let _ = writeln!(out, "typedef struct CqtCls_{0} CqtCls_{0};", cls.name);
        }
        out.push('\n');
        for cls in topo_classes {
            let _ = writeln!(out, "struct CqtCls_{} {{", cls.name);
            out.push_str("    int32_t _cqt_tid;\n");
            if let Some(info) = self.type_info.classes.get(&cls.name) {
                for (fname, fty) in &info.all_fields {
                    let _ = writeln!(out, "    {} cqt_f_{};", c_type(fty), fname);
                }
            } else {
                for f in &cls.fields {
                    let _ = writeln!(out, "    {} cqt_f_{};", c_type(&f.ty.ty), f.name);
                }
            }
            out.push_str("};\n\n");
        }
    }

    fn emit_ctor_prototype(&self, cls: &ClassDecl, out: &mut String) {
        let _ = write!(
            out,
            "static void cqt_ctor_{}(CqtCls_{} *cqt_v_yorl",
            cls.name, cls.name
        );
        if let Some(ctor) = &cls.constructor {
            for p in &ctor.params {
                let _ = write!(out, ", {} cqt_v_{}", c_type(&p.ty.ty), p.name);
            }
        } else if let Some(info) = self.type_info.classes.get(&cls.name) {
            for (i, ty) in info.constructor_params.iter().enumerate() {
                let _ = write!(out, ", {} cqt_p_{i}", c_type(ty));
            }
        }
        out.push(')');
    }

    fn emit_new_prototype(&self, cls: &ClassDecl, out: &mut String) {
        let _ = write!(out, "static CqtCls_{0} *cqt_new_{0}(", cls.name);
        if let Some(ctor) = &cls.constructor {
            if ctor.params.is_empty() {
                out.push_str("void");
            } else {
                for (i, p) in ctor.params.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    let _ = write!(out, "{} cqt_v_{}", c_type(&p.ty.ty), p.name);
                }
            }
        } else if let Some(info) = self.type_info.classes.get(&cls.name) {
            if info.constructor_params.is_empty() {
                out.push_str("void");
            } else {
                for (i, ty) in info.constructor_params.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    let _ = write!(out, "{} cqt_p_{i}", c_type(ty));
                }
            }
        } else {
            out.push_str("void");
        }
        out.push(')');
    }

    fn emit_method_impl_prototype(&self, cls_name: &str, method: &MethodDecl, out: &mut String) {
        let ret = c_type(&method.return_type.ty);
        let _ = write!(
            out,
            "static {ret} cqt_impl_{cls_name}_{}(CqtCls_{cls_name} *cqt_v_yorl",
            method.name
        );
        for p in &method.params {
            let _ = write!(out, ", {} cqt_v_{}", c_type(&p.ty.ty), p.name);
        }
        out.push(')');
    }

    fn emit_method_disp_prototype(
        &self,
        cls_name: &str,
        method_name: &str,
        param_tys: &[Type],
        ret_ty: &Type,
        out: &mut String,
    ) {
        let ret = c_type(ret_ty);
        let _ = write!(
            out,
            "static {ret} cqt_disp_{cls_name}_{method_name}(CqtCls_{cls_name} *self"
        );
        for (i, ty) in param_tys.iter().enumerate() {
            let _ = write!(out, ", {} cqt_p_{i}", c_type(ty));
        }
        out.push(')');
    }

    fn emit_class_prototypes(&self, topo_classes: &[&ClassDecl], out: &mut String) {
        if topo_classes.is_empty() {
            return;
        }
        out.push_str("/* Prototipos de constructores y métodos de clases */\n");
        for cls in topo_classes {
            self.emit_ctor_prototype(cls, out);
            out.push_str(";\n");
            self.emit_new_prototype(cls, out);
            out.push_str(";\n");
            for method in &cls.methods {
                self.emit_method_impl_prototype(&cls.name, method, out);
                out.push_str(";\n");
            }
            if let Some(info) = self.type_info.classes.get(&cls.name) {
                let mut sorted: Vec<(&String, &(Vec<Type>, Type, String))> =
                    info.methods.iter().collect();
                sorted.sort_by(|a, b| a.0.cmp(b.0));
                for (m_name, (param_tys, ret_ty, _)) in sorted {
                    self.emit_method_disp_prototype(&cls.name, m_name, param_tys, ret_ty, out);
                    out.push_str(";\n");
                }
            }
        }
        out.push('\n');
    }

    fn emit_class_impls(&mut self, topo_classes: &[&ClassDecl], out: &mut String) {
        for cls in topo_classes {
            self.emit_constructor(cls, out);
            out.push('\n');
            self.emit_new_wrapper(cls, out);
            out.push('\n');
            for method in &cls.methods {
                self.emit_method_impl(&cls.name, method, out);
                out.push('\n');
            }
            if let Some(info) = self.type_info.classes.get(&cls.name) {
                let mut sorted: Vec<(&String, &(Vec<Type>, Type, String))> =
                    info.methods.iter().collect();
                sorted.sort_by(|a, b| a.0.cmp(b.0));
                for (m_name, (param_tys, ret_ty, def_cls)) in sorted {
                    self.emit_method_dispatcher(
                        &cls.name,
                        m_name,
                        param_tys,
                        ret_ty,
                        def_cls,
                        topo_classes,
                        out,
                    );
                    out.push('\n');
                }
            }
        }
    }

    fn emit_constructor(&mut self, cls: &ClassDecl, out: &mut String) {
        self.scopes.clear();
        self.scope_frees.clear();
        self.used_names_in_fn.clear();
        self.used_names_in_fn.insert("yorl".to_string(), 1);
        self.current_class = Some(cls.name.clone());
        self.current_func = format!("{}::parirl", cls.name);
        self.current_ret_type = Type::Nadarl;
        let uses_arena = self.ctor_uses_arena.get(&cls.name).copied().unwrap_or(false);
        let uses_class = self.ctor_uses_class.get(&cls.name).copied().unwrap_or(false);
        self.has_fn_arena = uses_arena
            && !cls.constructor.as_ref().is_some_and(|ctor| {
                uses_class && self.fn_escapes_class_to_caller(&ctor.params, true, &ctor.body)
            });
        self.try_depth = 0;
        self.loop_try_depths.clear();
        self.loop_scope_depths.clear();
        self.loop_marks.clear();
        self.loop_mark_counter = 0;

        self.emit_ctor_prototype(cls, out);
        out.push_str(" {\n");

        if let Some(ctor) = &cls.constructor {
            if self.has_fn_arena {
                out.push_str("    CqtArenaMark __cqt_fn_mark = cqt_arena_mark();\n");
            }
            self.push_scope();
            for p in &ctor.params {
                let c_name = format!("cqt_v_{}", p.name);
                self.used_names_in_fn.insert(p.name.clone(), 1);
                self.bind_var(&p.name, c_name, p.ty.ty.clone());
            }
            self.emit_block_stmts(&ctor.body, 1, out);
            self.pop_scope();
            if self.has_fn_arena
                && !matches!(
                    ctor.body.stmts.last().map(|s| &s.kind),
                    Some(StmtKind::Return(_))
                )
            {
                out.push_str("    cqt_arena_reset(__cqt_fn_mark);\n");
            }
        } else {
            out.push_str("    (void)cqt_v_yorl;\n");
        }

        out.push_str("}\n");
        self.current_class = None;
    }

    fn emit_new_wrapper(&self, cls: &ClassDecl, out: &mut String) {
        self.emit_new_prototype(cls, out);
        out.push_str(" {\n");
        let tid = self.class_ids.get(&cls.name).copied().unwrap_or(1);
        let _ = writeln!(
            out,
            "    CqtCls_{0} *self = (CqtCls_{0}*)cqt_arena_alloc_zeroed(sizeof(CqtCls_{0}));",
            cls.name
        );
        let _ = writeln!(out, "    self->_cqt_tid = {tid};");
        let _ = write!(out, "    cqt_ctor_{}(self", cls.name);
        if let Some(ctor) = &cls.constructor {
            for p in &ctor.params {
                let _ = write!(out, ", cqt_v_{}", p.name);
            }
        } else if let Some(info) = self.type_info.classes.get(&cls.name) {
            for i in 0..info.constructor_params.len() {
                let _ = write!(out, ", cqt_p_{i}");
            }
        }
        out.push_str(");\n");
        out.push_str("    return self;\n");
        out.push_str("}\n");
    }

    fn emit_method_impl(&mut self, cls_name: &str, method: &MethodDecl, out: &mut String) {
        self.scopes.clear();
        self.scope_frees.clear();
        self.used_names_in_fn.clear();
        self.used_names_in_fn.insert("yorl".to_string(), 1);
        self.current_class = Some(cls_name.to_string());
        self.current_func = format!("{cls_name}::{}", method.name);
        self.current_ret_type = method.return_type.ty.clone();
        let method_key = (cls_name.to_string(), method.name.clone());
        let uses_arena = self
            .method_uses_arena
            .get(&method_key)
            .copied()
            .unwrap_or(false);
        let uses_class = self
            .method_uses_class
            .get(&method_key)
            .copied()
            .unwrap_or(false);
        self.has_fn_arena = uses_arena
            && !type_contains_class(&method.return_type.ty)
            && !(uses_class && self.fn_escapes_class_to_caller(&method.params, true, &method.body));
        self.try_depth = 0;
        self.loop_try_depths.clear();
        self.loop_scope_depths.clear();
        self.loop_marks.clear();
        self.loop_mark_counter = 0;

        self.emit_method_impl_prototype(cls_name, method, out);
        out.push_str(" {\n");

        if self.has_fn_arena {
            out.push_str("    CqtArenaMark __cqt_fn_mark = cqt_arena_mark();\n");
        }

        self.push_scope();
        for p in &method.params {
            let c_name = format!("cqt_v_{}", p.name);
            self.used_names_in_fn.insert(p.name.clone(), 1);
            self.bind_var(&p.name, c_name, p.ty.ty.clone());
        }

        self.emit_block_stmts(&method.body, 1, out);
        self.pop_scope();

        if self.has_fn_arena
            && matches!(self.current_ret_type, Type::Nadarl)
            && !matches!(
                method.body.stmts.last().map(|s| &s.kind),
                Some(StmtKind::Return(_))
            )
        {
            out.push_str("    cqt_arena_reset(__cqt_fn_mark);\n");
        }

        out.push_str("}\n");
        self.current_class = None;
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_method_dispatcher(
        &self,
        cls_name: &str,
        method_name: &str,
        param_tys: &[Type],
        ret_ty: &Type,
        def_cls: &str,
        topo_classes: &[&ClassDecl],
        out: &mut String,
    ) {
        self.emit_method_disp_prototype(cls_name, method_name, param_tys, ret_ty, out);
        out.push_str(" {\n");

        let is_void = matches!(ret_ty, Type::Nadarl);
        let mut extra_args = String::new();
        for i in 0..param_tys.len() {
            let _ = write!(extra_args, ", cqt_p_{i}");
        }

        for sub_cls in topo_classes {
            if !self.is_subclass(&sub_cls.name, cls_name) {
                continue;
            }
            let Some(sub_info) = self.type_info.classes.get(&sub_cls.name) else {
                continue;
            };
            let Some((_, sub_ret_ty, sub_def_cls)) = sub_info.methods.get(method_name) else {
                continue;
            };
            if sub_def_cls != def_cls {
                let sub_tid = self.class_ids.get(&sub_cls.name).copied().unwrap_or(0);
                let call = format!(
                    "cqt_impl_{sub_def_cls}_{method_name}((CqtCls_{sub_def_cls}*)self{extra_args})"
                );
                if is_void {
                    let _ = writeln!(
                        out,
                        "    if (self->_cqt_tid == {sub_tid}) {{ {call}; return; }}"
                    );
                } else {
                    let ret_expr = match (ret_ty, sub_ret_ty) {
                        (Type::Class(base), Type::Class(sub_r)) if base != sub_r => {
                            format!("(CqtCls_{base}*){call}")
                        }
                        _ => call,
                    };
                    let _ = writeln!(
                        out,
                        "    if (self->_cqt_tid == {sub_tid}) {{ return {ret_expr}; }}"
                    );
                }
            }
        }

        let fallback_call =
            format!("cqt_impl_{def_cls}_{method_name}((CqtCls_{def_cls}*)self{extra_args})");
        if is_void {
            let _ = writeln!(out, "    {fallback_call};");
        } else {
            let _ = writeln!(out, "    return {fallback_call};");
        }
        out.push_str("}\n");
    }

    fn is_subclass(&self, sub: &str, ancestor: &str) -> bool {
        let mut cur = sub;
        let mut depth = 0;
        while let Some(info) = self.type_info.classes.get(cur) {
            if let Some(ref parent) = info.parent {
                if parent == ancestor {
                    return true;
                }
                cur = parent.as_str();
            } else {
                break;
            }
            depth += 1;
            if depth > self.type_info.classes.len() {
                break;
            }
        }
        false
    }

    fn current_class_parent(&self) -> Option<String> {
        self.current_class
            .as_deref()
            .and_then(|c| self.type_info.classes.get(c))
            .and_then(|ci| ci.parent.clone())
    }

    fn field_type(&self, cls_name: &str, field: &str) -> Type {
        self.type_info
            .classes
            .get(cls_name)
            .and_then(|ci| {
                ci.all_fields
                    .iter()
                    .find(|(n, _)| n == field)
                    .map(|(_, ty)| ty.clone())
            })
            .unwrap_or(Type::Unknown)
    }

    fn maybe_upcast(&self, expr: &Expr, code: String, expected: Option<&Type>) -> String {
        if let Some(Type::Class(base)) = expected {
            if let Type::Class(sub) = self.expr_type(expr) {
                if sub != *base {
                    return format!("((CqtCls_{base}*)({code}))");
                }
            }
        }
        code
    }

    fn emit_helpers(&self, out: &mut String) {
        if self.push_helpers.is_empty()
            && self.pop_helpers.is_empty()
            && self.list_lit_helpers.is_empty()
            && self.map_lit_helpers.is_empty()
            && self.map_put_helpers.is_empty()
            && self.nested_list_print_needed.is_empty()
        {
            return;
        }

        out.push_str("/* Helpers internos C11 */\n");

        for (tag, c_ty) in &self.push_helpers {
            let _ = writeln!(
                out,
                "static inline void cqt_push_{tag}(CqtList *list, {c_ty} elem) {{\n    cqt_list_push(list, &elem);\n}}"
            );
        }

        for (tag, c_ty) in &self.pop_helpers {
            let _ = writeln!(
                out,
                "static inline {c_ty} cqt_pop_{tag}(CqtList *list, const char *file, int line, int col, const char *func) {{\n    {c_ty} out;\n    cqt_list_pop(list, &out, file, line, col, func);\n    return out;\n}}"
            );
        }

        for ((tag, len), elem_ty) in &self.list_lit_helpers {
            let elem_c_ty = c_type(elem_ty);
            let mut params = String::new();
            for i in 0..*len {
                if i > 0 {
                    params.push_str(", ");
                }
                let _ = write!(params, "{elem_c_ty} e{i}");
            }
            let cap = (*len).max(4);
            if let Some((list_c_ty, suffix)) = mono_list_info(elem_ty) {
                let _ = writeln!(
                    out,
                    "static {list_c_ty} cqt_make_list_{tag}_{len}({params}) {{\n    {list_c_ty} list = cqt_list_{suffix}_new({cap});"
                );
                for i in 0..*len {
                    let _ = writeln!(out, "    cqt_list_{suffix}_push(list, e{i});");
                }
            } else {
                let _ = writeln!(
                    out,
                    "static CqtList *cqt_make_list_{tag}_{len}({params}) {{\n    CqtList *list = cqt_list_new(sizeof({elem_c_ty}), {cap});"
                );
                for i in 0..*len {
                    let _ = writeln!(out, "    cqt_list_push(list, &e{i});");
                }
            }
            out.push_str("    return list;\n}\n");
        }

        for ((tag, len), (k_ty, v_ty)) in &self.map_lit_helpers {
            let k_c_ty = c_type(k_ty);
            let v_c_ty = c_type(v_ty);
            let mut params = String::new();
            for i in 0..*len {
                if i > 0 {
                    params.push_str(", ");
                }
                let _ = write!(params, "{k_c_ty} k{i}, {v_c_ty} v{i}");
            }
            let key_kind = map_key_kind(k_ty);
            let v_is_str = if matches!(v_ty, Type::Textorl) {
                "true"
            } else {
                "false"
            };
            let set_fn = map_set_fn(k_ty);
            let _ = writeln!(
                out,
                "static CqtMap *cqt_make_map_{tag}_{len}({params}) {{\n    CqtMap *map = cqt_map_new({key_kind}, sizeof({v_c_ty}), {v_is_str});"
            );
            for i in 0..*len {
                let _ = writeln!(out, "    {set_fn}(map, k{i}, &v{i});");
            }
            out.push_str("    return map;\n}\n");
        }

        for (tag, (k_ty, v_ty)) in &self.map_put_helpers {
            let k_c_ty = c_type(k_ty);
            let v_c_ty = c_type(v_ty);
            let set_fn = map_set_fn(k_ty);
            let _ = writeln!(
                out,
                "static inline void cqt_map_put_{tag}(CqtMap *m, {k_c_ty} k, {v_c_ty} v) {{\n    {set_fn}(m, k, &v);\n}}"
            );
        }

        if !self.nested_list_print_needed.is_empty() {
            out.push_str(
                "static inline void cqt_print_list_nested(CqtList *list) {\n    (void)list;\n    cqt_print_str(cqt_str_from_lit(\"[lista]\"));\n}\n",
            );
        }

        out.push('\n');
    }

    fn emit_prototype(&self, func: &FuncDecl, out: &mut String) {
        let ret = c_type(&func.return_type.ty);
        let _ = write!(out, "static {ret} cqt_fn_{}(", func.name);
        if func.params.is_empty() {
            out.push_str("void");
        } else {
            for (i, p) in func.params.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "{} cqt_v_{}", c_type(&p.ty.ty), p.name);
            }
        }
        out.push(')');
    }

    fn emit_function(&mut self, func: &FuncDecl, out: &mut String) {
        self.scopes.clear();
        self.scope_frees.clear();
        self.used_names_in_fn.clear();
        self.current_func = func.name.clone();
        self.current_ret_type = func.return_type.ty.clone();
        let uses_arena = self
            .func_uses_arena
            .get(&func.name)
            .copied()
            .unwrap_or(false);
        let uses_class = self
            .func_uses_class
            .get(&func.name)
            .copied()
            .unwrap_or(false);
        self.has_fn_arena = uses_arena
            && !type_contains_class(&func.return_type.ty)
            && !(uses_class && self.fn_escapes_class_to_caller(&func.params, false, &func.body));
        self.try_depth = 0;
        self.loop_try_depths.clear();
        self.loop_scope_depths.clear();
        self.loop_marks.clear();
        self.loop_mark_counter = 0;

        self.emit_prototype(func, out);
        out.push_str(" {\n");

        if self.has_fn_arena {
            out.push_str("    CqtArenaMark __cqt_fn_mark = cqt_arena_mark();\n");
        }

        self.push_scope();
        for p in &func.params {
            let c_name = format!("cqt_v_{}", p.name);
            self.used_names_in_fn.insert(p.name.clone(), 1);
            self.bind_var(&p.name, c_name, p.ty.ty.clone());
        }

        self.emit_block_stmts(&func.body, 1, out);
        self.pop_scope();

        if self.has_fn_arena
            && matches!(self.current_ret_type, Type::Nadarl)
            && !matches!(
                func.body.stmts.last().map(|s| &s.kind),
                Some(StmtKind::Return(_))
            )
        {
            out.push_str("    cqt_arena_reset(__cqt_fn_mark);\n");
        }

        out.push_str("}\n");
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
        self.scope_frees.push(Vec::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
        self.scope_frees.pop();
    }

    fn alloc_var_c_name(&mut self, name: &str) -> String {
        let count = self.used_names_in_fn.entry(name.to_string()).or_insert(0);
        let c_name = if *count == 0 {
            format!("cqt_v_{name}")
        } else {
            format!("cqt_v_{name}_{}", *count)
        };
        *count += 1;
        c_name
    }

    fn bind_var(&mut self, name: &str, c_name: String, ty: Type) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), (c_name, ty));
        }
    }

    fn lookup_var(&self, name: &str) -> Option<&(String, Type)> {
        for scope in self.scopes.iter().rev() {
            if let Some(entry) = scope.get(name) {
                return Some(entry);
            }
        }
        None
    }

    fn next_tmp(&mut self) -> String {
        let id = self.tmp_counter;
        self.tmp_counter += 1;
        format!("cqt_tmp_{id}")
    }

    fn emit_block_stmts(&mut self, block: &Block, indent: usize, out: &mut String) {
        let pad = "    ".repeat(indent);
        for (idx, stmt) in block.stmts.iter().enumerate() {
            self.emit_stmt(stmt, indent, out);
            if let StmtKind::VarDecl { name, init, .. } = &stmt.kind {
                if let Some((c_name, var_ty)) = self
                    .scopes
                    .last()
                    .and_then(|scope| scope.get(name))
                    .cloned()
                {
                    if let Some(free_stmt) = free_call_for_local_var(&c_name, &var_ty, init) {
                        if !self.var_escapes_in_stmts(name, &block.stmts[idx + 1..]) {
                            if let Some(frees) = self.scope_frees.last_mut() {
                                frees.push(free_stmt);
                            }
                        }
                    }
                }
            }
        }
        if !block_always_terminates(block) {
            if let Some(frees) = self.scope_frees.last() {
                for free_stmt in frees.iter().rev() {
                    let _ = writeln!(out, "{pad}{free_stmt}");
                }
            }
        }
    }

    fn emit_stmt(&mut self, stmt: &Stmt, indent: usize, out: &mut String) {
        let pad = "    ".repeat(indent);
        match &stmt.kind {
            StmtKind::VarDecl {
                name,
                is_const: _,
                ty,
                init,
            } => {
                let var_ty = self.resolve_var_decl_type(stmt.span, ty.as_ref().map(|t| &t.ty), init);
                let init_code = self.gen_expr(init, Some(&var_ty));
                let c_name = self.alloc_var_c_name(name);
                self.bind_var(name, c_name.clone(), var_ty.clone());
                let _ = writeln!(out, "{pad}{} {c_name} = {init_code};", c_type(&var_ty));
            }

            StmtKind::Assign { target, value } => match target {
                AssignTarget::Var { name, .. } => {
                    let (c_name, var_ty) = self
                        .lookup_var(name)
                        .cloned()
                        .unwrap_or_else(|| (format!("cqt_v_{name}"), Type::Unknown));
                    let val_code = self.gen_expr(value, Some(&var_ty));
                    let _ = writeln!(out, "{pad}{c_name} = {val_code};");
                }
                AssignTarget::Index {
                    object,
                    index,
                    span,
                } => {
                    let obj_ty = self.expr_type(object);
                    if let Type::Map(k_ty, v_ty) = obj_ty {
                        let tag = format!("{}_{}", type_tag(&k_ty), type_tag(&v_ty));
                        self.map_put_helpers
                            .insert(tag.clone(), ((*k_ty).clone(), (*v_ty).clone()));
                        let obj_code = self.gen_expr(object, None);
                        let idx_code = self.gen_expr(index, Some(&k_ty));
                        let val_code = self.gen_expr(value, Some(&v_ty));
                        let _ = writeln!(
                            out,
                            "{pad}cqt_map_put_{tag}({obj_code}, {idx_code}, {val_code});"
                        );
                    } else {
                        let elem_ty = match &obj_ty {
                            Type::Lista(inner) => (**inner).clone(),
                            _ => self.expr_type(value),
                        };
                        let elem_c_ty = c_type(&elem_ty);
                        let val_code = self.gen_expr(value, Some(&elem_ty));
                        let val_expr = if matches!(elem_ty, Type::Textorl) {
                            format!("cqt_str_heap_dup({val_code})")
                        } else {
                            val_code
                        };
                        let obj_code = self.gen_expr(object, None);
                        let idx_code = self.gen_expr(index, Some(&Type::Enterorl));
                        let tmp = self.next_tmp();
                        let loc = self.loc_args(*span);
                        let _ = writeln!(out, "{pad}{{");
                        let _ = writeln!(out, "{pad}    {elem_c_ty} {tmp} = {val_expr};");
                        if let Some((_, suffix)) = mono_list_info(&elem_ty) {
                            let _ = writeln!(
                                out,
                                "{pad}    (*cqt_list_{suffix}_at({obj_code}, {idx_code}, {loc})) = {tmp};"
                            );
                        } else {
                            let _ = writeln!(
                                out,
                                "{pad}    (*({elem_c_ty}*)cqt_list_at({obj_code}, {idx_code}, {loc})) = {tmp};"
                            );
                        }
                        let _ = writeln!(out, "{pad}}}");
                    }
                }
                AssignTarget::Field { object, field, .. } => {
                    let obj_ty = self.expr_type(object);
                    let field_ty = match &obj_ty {
                        Type::Class(cls_name) => self.field_type(cls_name, field),
                        _ => self.expr_type(value),
                    };
                    let val_code = self.gen_expr(value, Some(&field_ty));
                    let val_expr = if matches!(field_ty, Type::Textorl) {
                        format!("cqt_str_heap_dup({val_code})")
                    } else {
                        val_code
                    };
                    let obj_code = self.gen_expr(object, None);
                    let _ = writeln!(out, "{pad}({obj_code})->cqt_f_{field} = {val_expr};");
                }
            },

            StmtKind::Expr(expr) => {
                let code = self.gen_expr(expr, None);
                let _ = writeln!(out, "{pad}{code};");
            }

            StmtKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                let cond_code = self.gen_expr(cond, Some(&Type::Booleanorl));
                let _ = writeln!(out, "{pad}if ({cond_code}) {{");
                self.push_scope();
                self.emit_block_stmts(then_block, indent + 1, out);
                self.pop_scope();
                if let Some(branch) = else_branch {
                    self.emit_else_branch(branch, indent, out);
                } else {
                    let _ = writeln!(out, "{pad}}}");
                }
            }

            StmtKind::While { cond, body } => {
                let loop_arena = self.choose_loop_arena_mode(body, None);
                if let LoopArenaMode::Compact { ref mark_name, .. } = loop_arena {
                    let _ = writeln!(out, "{pad}CqtArenaMark {mark_name} = cqt_arena_mark();");
                }
                let cond_code = self.gen_expr(cond, Some(&Type::Booleanorl));
                let _ = writeln!(out, "{pad}while ({cond_code}) {{");
                if let LoopArenaMode::Scratch(ref mark_name) = loop_arena {
                    let _ = writeln!(
                        out,
                        "{pad}    CqtArenaMark {mark_name} = cqt_arena_mark();"
                    );
                }
                self.loop_marks.push(loop_arena);
                self.loop_try_depths.push(self.try_depth);
                self.loop_scope_depths.push(self.scopes.len());
                self.push_scope();
                self.emit_block_stmts(body, indent + 1, out);
                self.pop_scope();
                self.loop_scope_depths.pop();
                self.loop_try_depths.pop();
                let inner_pad = format!("{pad}    ");
                match self.loop_marks.pop() {
                    Some(LoopArenaMode::Scratch(mark_name)) => {
                        let _ = writeln!(out, "{inner_pad}cqt_arena_reset({mark_name});");
                    }
                    Some(LoopArenaMode::Compact {
                        mark_name,
                        arr_name,
                        live_vars,
                    }) => {
                        emit_compact_call(&inner_pad, &mark_name, &arr_name, &live_vars, out);
                    }
                    _ => {}
                }
                let _ = writeln!(out, "{pad}}}");
            }

            StmtKind::ForIn {
                var_name,
                iterable,
                body,
                ..
            } => {
                let iter_ty = self.expr_type(iterable);
                let elem_ty = match &iter_ty {
                    Type::Lista(inner) => (**inner).clone(),
                    _ => Type::Unknown,
                };
                let list_c_ty = c_type(&iter_ty);
                let elem_c_ty = c_type(&elem_ty);
                let iter_code = self.gen_expr(iterable, None);

                let loop_id = self.tmp_counter;
                self.tmp_counter += 1;
                let iter_var = format!("__cqt_iter_{loop_id}");
                let len_var = format!("__cqt_len_{loop_id}");
                let idx_var = format!("__cqt_idx_{loop_id}");

                let len_call = if let Some((_, suffix)) = mono_list_info(&elem_ty) {
                    format!("cqt_list_{suffix}_len({iter_var})")
                } else {
                    format!("cqt_list_len({iter_var})")
                };

                let loop_arena = self.choose_loop_arena_mode(body, Some((var_name, &elem_ty)));

                let _ = writeln!(out, "{pad}{{");
                let _ = writeln!(out, "{pad}    {list_c_ty} {iter_var} = {iter_code};");
                let _ = writeln!(out, "{pad}    int64_t {len_var} = {len_call};");
                if let LoopArenaMode::Compact { ref mark_name, .. } = loop_arena {
                    let _ = writeln!(
                        out,
                        "{pad}    CqtArenaMark {mark_name} = cqt_arena_mark();"
                    );
                }
                let _ = writeln!(
                    out,
                    "{pad}    for (int64_t {idx_var} = 0; {idx_var} < {len_var}; {idx_var}++) {{"
                );
                if let LoopArenaMode::Scratch(ref mark_name) = loop_arena {
                    let _ = writeln!(
                        out,
                        "{pad}        CqtArenaMark {mark_name} = cqt_arena_mark();"
                    );
                }

                self.loop_marks.push(loop_arena);
                self.loop_try_depths.push(self.try_depth);
                self.loop_scope_depths.push(self.scopes.len());
                self.push_scope();
                let var_c_name = self.alloc_var_c_name(var_name);
                self.bind_var(var_name, var_c_name.clone(), elem_ty.clone());
                let elem_access = if mono_list_info(&elem_ty).is_some() {
                    format!("{iter_var}->data[{idx_var}]")
                } else {
                    format!("(({elem_c_ty}*){iter_var}->data)[{idx_var}]")
                };
                let _ = writeln!(
                    out,
                    "{pad}        {elem_c_ty} {var_c_name} = {elem_access};"
                );
                self.emit_block_stmts(body, indent + 2, out);
                self.pop_scope();
                self.loop_scope_depths.pop();
                self.loop_try_depths.pop();
                let inner_pad = format!("{pad}        ");
                match self.loop_marks.pop() {
                    Some(LoopArenaMode::Scratch(mark_name)) => {
                        let _ = writeln!(out, "{inner_pad}cqt_arena_reset({mark_name});");
                    }
                    Some(LoopArenaMode::Compact {
                        mark_name,
                        arr_name,
                        live_vars,
                    }) => {
                        emit_compact_call(&inner_pad, &mark_name, &arr_name, &live_vars, out);
                    }
                    _ => {}
                }
                let _ = writeln!(out, "{pad}    }}");
                let _ = writeln!(out, "{pad}}}");
            }

            StmtKind::Break => {
                self.emit_loop_scope_frees(&pad, out);
                let pops = self
                    .try_depth
                    .saturating_sub(*self.loop_try_depths.last().unwrap_or(&0));
                for _ in 0..pops {
                    let _ = writeln!(out, "{pad}cqt_try_pop();");
                }
                if let Some(LoopArenaMode::Scratch(mark_name)) = self.loop_marks.last() {
                    let _ = writeln!(out, "{pad}cqt_arena_reset({mark_name});");
                }
                let _ = writeln!(out, "{pad}break;");
            }

            StmtKind::Continue => {
                self.emit_loop_scope_frees(&pad, out);
                let pops = self
                    .try_depth
                    .saturating_sub(*self.loop_try_depths.last().unwrap_or(&0));
                for _ in 0..pops {
                    let _ = writeln!(out, "{pad}cqt_try_pop();");
                }
                match self.loop_marks.last() {
                    Some(LoopArenaMode::Scratch(mark_name)) => {
                        let _ = writeln!(out, "{pad}cqt_arena_reset({mark_name});");
                    }
                    Some(LoopArenaMode::Compact {
                        mark_name,
                        arr_name,
                        live_vars,
                    }) => {
                        emit_compact_call(&pad, mark_name, arr_name, live_vars, out);
                    }
                    _ => {}
                }
                let _ = writeln!(out, "{pad}continue;");
            }

            StmtKind::Return(opt_expr) => match opt_expr {
                Some(expr) => {
                    let ret_ty = self.current_ret_type.clone();
                    let val_code = self.gen_expr(expr, Some(&ret_ty));
                    let has_frees = self.has_any_fn_frees();
                    if self.has_fn_arena {
                        let c_ty = c_type(&ret_ty);
                        let inner_pad = format!("{pad}    ");
                        let _ = writeln!(out, "{pad}{{");
                        let _ = writeln!(out, "{inner_pad}{c_ty} __cqt_ret = {val_code};");
                        self.emit_all_scope_frees(&inner_pad, out);
                        for _ in 0..self.try_depth {
                            let _ = writeln!(out, "{inner_pad}cqt_try_pop();");
                        }
                        if matches!(self.current_ret_type, Type::Textorl) {
                            let _ = writeln!(
                                out,
                                "{inner_pad}__cqt_ret = cqt_arena_reset_keep_str(__cqt_fn_mark, __cqt_ret);"
                            );
                        } else {
                            let _ = writeln!(out, "{inner_pad}cqt_arena_reset(__cqt_fn_mark);");
                        }
                        let _ = writeln!(out, "{inner_pad}return __cqt_ret;");
                        let _ = writeln!(out, "{pad}}}");
                    } else if self.try_depth > 0 || has_frees {
                        let tmp = self.next_tmp();
                        let c_ty = c_type(&ret_ty);
                        let inner_pad = format!("{pad}    ");
                        let _ = writeln!(out, "{pad}{{");
                        let _ = writeln!(out, "{inner_pad}{c_ty} {tmp} = {val_code};");
                        self.emit_all_scope_frees(&inner_pad, out);
                        for _ in 0..self.try_depth {
                            let _ = writeln!(out, "{inner_pad}cqt_try_pop();");
                        }
                        let _ = writeln!(out, "{inner_pad}return {tmp};");
                        let _ = writeln!(out, "{pad}}}");
                    } else {
                        let _ = writeln!(out, "{pad}return {val_code};");
                    }
                }
                None => {
                    self.emit_all_scope_frees(&pad, out);
                    for _ in 0..self.try_depth {
                        let _ = writeln!(out, "{pad}cqt_try_pop();");
                    }
                    if self.has_fn_arena {
                        let _ = writeln!(out, "{pad}cqt_arena_reset(__cqt_fn_mark);");
                    }
                    let _ = writeln!(out, "{pad}return;");
                }
            },

            StmtKind::Throw(expr) => {
                let msg_code = self.gen_expr(expr, Some(&Type::Textorl));
                let loc = self.loc_args(stmt.span);
                let _ = writeln!(out, "{pad}cqt_throw({msg_code}, {loc});");
            }

            StmtKind::TryCatch {
                try_block,
                err_name,
                catch_block,
            } => {
                let _ = writeln!(out, "{pad}if (setjmp(*cqt_try_push()) == 0) {{");
                self.try_depth += 1;
                self.push_scope();
                self.emit_block_stmts(try_block, indent + 1, out);
                self.pop_scope();
                self.try_depth -= 1;
                let _ = writeln!(out, "{pad}    cqt_try_pop();");
                let _ = writeln!(out, "{pad}}} else {{");
                self.push_scope();
                let err_c_name = self.alloc_var_c_name(err_name);
                self.bind_var(err_name, err_c_name.clone(), Type::Textorl);
                let _ = writeln!(out, "{pad}    CqtStr {err_c_name} = cqt_catch_error();");
                self.emit_block_stmts(catch_block, indent + 1, out);
                self.pop_scope();
                let _ = writeln!(out, "{pad}}}");
            }
        }
    }

    fn emit_else_branch(&mut self, branch: &ElseBranch, indent: usize, out: &mut String) {
        let pad = "    ".repeat(indent);
        match branch {
            ElseBranch::Block(block) => {
                let _ = writeln!(out, "{pad}}} else {{");
                self.push_scope();
                self.emit_block_stmts(block, indent + 1, out);
                self.pop_scope();
                let _ = writeln!(out, "{pad}}}");
            }
            ElseBranch::ElseIf(if_stmt) => {
                if let StmtKind::If {
                    cond,
                    then_block,
                    else_branch,
                } = &if_stmt.kind
                {
                    let cond_code = self.gen_expr(cond, Some(&Type::Booleanorl));
                    let _ = writeln!(out, "{pad}}} else if ({cond_code}) {{");
                    self.push_scope();
                    self.emit_block_stmts(then_block, indent + 1, out);
                    self.pop_scope();
                    if let Some(next_branch) = else_branch {
                        self.emit_else_branch(next_branch, indent, out);
                    } else {
                        let _ = writeln!(out, "{pad}}}");
                    }
                } else {
                    let _ = writeln!(out, "{pad}}} else {{");
                    self.push_scope();
                    self.emit_stmt(if_stmt, indent + 1, out);
                    self.pop_scope();
                    let _ = writeln!(out, "{pad}}}");
                }
            }
        }
    }

    fn gen_expr(&mut self, expr: &Expr, expected: Option<&Type>) -> String {
        let raw = self.gen_expr_raw(expr, expected);
        self.maybe_upcast(expr, raw, expected)
    }

    fn gen_expr_raw(&mut self, expr: &Expr, expected: Option<&Type>) -> String {
        match &expr.kind {
            ExprKind::IntLit(v) => format_i64(*v),
            ExprKind::FloatLit(v) => format_f64(*v),
            ExprKind::StringLit(s) => format!("cqt_str_from_lit({})", c_string_lit(s)),
            ExprKind::BoolLit(b) => if *b { "true" } else { "false" }.to_string(),
            ExprKind::Ident(name) => self
                .lookup_var(name)
                .map(|(c_name, _)| c_name.clone())
                .unwrap_or_else(|| format!("cqt_v_{name}")),

            ExprKind::SelfRef => "cqt_v_yorl".to_string(),

            ExprKind::SuperRef => {
                if let Some(parent) = self.current_class_parent() {
                    format!("((CqtCls_{parent}*)cqt_v_yorl)")
                } else {
                    "cqt_v_yorl".to_string()
                }
            }

            ExprKind::FieldAccess { object, field, .. } => {
                let obj_code = self.gen_expr(object, None);
                format!("({obj_code})->cqt_f_{field}")
            }

            ExprKind::MethodCall {
                object,
                method,
                args,
                ..
            } => {
                if matches!(object.kind, ExprKind::SuperRef) {
                    let parent = self.current_class_parent().unwrap_or_default();
                    if method == "parirl" {
                        let param_tys = self
                            .type_info
                            .classes
                            .get(&parent)
                            .map(|ci| ci.constructor_params.clone())
                            .unwrap_or_default();
                        let mut arg_codes = Vec::with_capacity(args.len() + 1);
                        arg_codes.push(format!("(CqtCls_{parent}*)cqt_v_yorl"));
                        for (i, arg) in args.iter().enumerate() {
                            arg_codes.push(self.gen_expr(arg, param_tys.get(i)));
                        }
                        format!("cqt_ctor_{parent}({})", arg_codes.join(", "))
                    } else {
                        let (param_tys, def_cls) = self
                            .type_info
                            .classes
                            .get(&parent)
                            .and_then(|ci| ci.methods.get(method))
                            .map(|(p, _, def)| (p.clone(), def.clone()))
                            .unwrap_or_else(|| (Vec::new(), parent.clone()));
                        let mut arg_codes = Vec::with_capacity(args.len() + 1);
                        arg_codes.push(format!("(CqtCls_{def_cls}*)cqt_v_yorl"));
                        for (i, arg) in args.iter().enumerate() {
                            arg_codes.push(self.gen_expr(arg, param_tys.get(i)));
                        }
                        format!("cqt_impl_{def_cls}_{method}({})", arg_codes.join(", "))
                    }
                } else {
                    let obj_ty = self.expr_type(object);
                    let cls_name = match &obj_ty {
                        Type::Class(name) => name.clone(),
                        _ => String::new(),
                    };
                    let param_tys = self
                        .type_info
                        .classes
                        .get(&cls_name)
                        .and_then(|ci| ci.methods.get(method))
                        .map(|(p, _, _)| p.clone())
                        .unwrap_or_default();
                    let obj_code = self.gen_expr(object, None);
                    let mut arg_codes = Vec::with_capacity(args.len() + 1);
                    arg_codes.push(obj_code);
                    for (i, arg) in args.iter().enumerate() {
                        arg_codes.push(self.gen_expr(arg, param_tys.get(i)));
                    }
                    format!("cqt_disp_{cls_name}_{method}({})", arg_codes.join(", "))
                }
            }

            ExprKind::ListLit(elems) => {
                let mut list_ty = self.expr_type(expr);
                if matches!(list_ty, Type::Unknown)
                    || matches!(&list_ty, Type::Lista(inner) if matches!(**inner, Type::Unknown))
                {
                    if let Some(exp) = expected {
                        if !matches!(exp, Type::Unknown) {
                            list_ty = exp.clone();
                        }
                    }
                }

                let elem_ty = match &list_ty {
                    Type::Lista(inner) => (**inner).clone(),
                    _ => elems
                        .first()
                        .map(|e| self.expr_type(e))
                        .unwrap_or(Type::Enterorl),
                };
                let elem_c_ty = c_type(&elem_ty);

                if elems.is_empty() {
                    if let Some((_, suffix)) = mono_list_info(&elem_ty) {
                        format!("cqt_list_{suffix}_new(4)")
                    } else {
                        format!("cqt_list_new(sizeof({elem_c_ty}), 4)")
                    }
                } else {
                    let tag = type_tag(&elem_ty);
                    let len = elems.len();
                    self.list_lit_helpers
                        .insert((tag.clone(), len), elem_ty.clone());
                    let args: Vec<String> = elems
                        .iter()
                        .map(|e| self.gen_expr(e, Some(&elem_ty)))
                        .collect();
                    format!("cqt_make_list_{tag}_{len}({})", args.join(", "))
                }
            }

            ExprKind::MapLit(entries) => {
                let mut map_ty = self.expr_type(expr);
                if matches!(map_ty, Type::Unknown)
                    || matches!(
                        &map_ty,
                        Type::Map(k, v)
                            if matches!(**k, Type::Unknown) || matches!(**v, Type::Unknown)
                    )
                {
                    if let Some(exp) = expected {
                        if !matches!(exp, Type::Unknown) {
                            map_ty = exp.clone();
                        }
                    }
                }

                let (k_ty, v_ty) = match &map_ty {
                    Type::Map(k, v) => ((**k).clone(), (**v).clone()),
                    _ => entries
                        .first()
                        .map(|(k, v)| (self.expr_type(k), self.expr_type(v)))
                        .unwrap_or((Type::Textorl, Type::Enterorl)),
                };
                let v_c_ty = c_type(&v_ty);

                if entries.is_empty() {
                    let key_kind = map_key_kind(&k_ty);
                    let v_is_str = if matches!(v_ty, Type::Textorl) {
                        "true"
                    } else {
                        "false"
                    };
                    format!("cqt_map_new({key_kind}, sizeof({v_c_ty}), {v_is_str})")
                } else {
                    let tag = format!("{}_{}", type_tag(&k_ty), type_tag(&v_ty));
                    let len = entries.len();
                    self.map_lit_helpers
                        .insert((tag.clone(), len), (k_ty.clone(), v_ty.clone()));
                    let mut args = Vec::with_capacity(len * 2);
                    for (k_expr, v_expr) in entries {
                        args.push(self.gen_expr(k_expr, Some(&k_ty)));
                        args.push(self.gen_expr(v_expr, Some(&v_ty)));
                    }
                    format!("cqt_make_map_{tag}_{len}({})", args.join(", "))
                }
            }

            ExprKind::Index { object, index } => {
                let obj_ty = self.expr_type(object);
                if let Type::Map(k_ty, v_ty) = obj_ty {
                    let v_c_ty = c_type(&v_ty);
                    let obj_code = self.gen_expr(object, None);
                    let idx_code = self.gen_expr(index, Some(&k_ty));
                    let loc = self.loc_args(expr.span);
                    let get_fn = map_get_fn(&k_ty);
                    format!("(*({v_c_ty}*){get_fn}({obj_code}, {idx_code}, {loc}))")
                } else {
                    let elem_ty = match &obj_ty {
                        Type::Lista(inner) => (**inner).clone(),
                        _ => self.expr_type(expr),
                    };
                    let elem_c_ty = c_type(&elem_ty);
                    let obj_code = self.gen_expr(object, None);
                    let idx_code = self.gen_expr(index, Some(&Type::Enterorl));
                    let loc = self.loc_args(expr.span);
                    if let Some((_, suffix)) = mono_list_info(&elem_ty) {
                        format!("(*cqt_list_{suffix}_at({obj_code}, {idx_code}, {loc}))")
                    } else {
                        format!("(*({elem_c_ty}*)cqt_list_at({obj_code}, {idx_code}, {loc}))")
                    }
                }
            }

            ExprKind::Unary { op, operand } => {
                let ty = self.expr_type(operand);
                let op_code = self.gen_expr(operand, Some(&ty));
                match op {
                    UnaryOp::Neg => format!("(-({op_code}))"),
                    UnaryOp::Not => format!("(!({op_code}))"),
                }
            }

            ExprKind::Binary { op, left, right } => {
                let lty = self.expr_type(left);
                let rty = self.expr_type(right);
                let l_code = self.gen_expr(left, Some(&lty));
                let r_code = self.gen_expr(right, Some(&rty));
                match op {
                    BinOp::Add => {
                        if matches!(lty, Type::Textorl) || matches!(rty, Type::Textorl) {
                            format!("cqt_str_concat({l_code}, {r_code})")
                        } else {
                            format!("({l_code} + {r_code})")
                        }
                    }
                    BinOp::Sub => format!("({l_code} - {r_code})"),
                    BinOp::Mul => format!("({l_code} * {r_code})"),
                    BinOp::Div => {
                        let loc = self.loc_args(expr.span);
                        if matches!(lty, Type::Decimarl) || matches!(rty, Type::Decimarl) {
                            format!("cqt_div_f64({l_code}, {r_code}, {loc})")
                        } else {
                            format!("cqt_div_i64({l_code}, {r_code}, {loc})")
                        }
                    }
                    BinOp::Mod => {
                        let loc = self.loc_args(expr.span);
                        format!("cqt_mod_i64({l_code}, {r_code}, {loc})")
                    }
                    BinOp::Eq => {
                        if matches!(lty, Type::Textorl) || matches!(rty, Type::Textorl) {
                            format!("cqt_str_eq({l_code}, {r_code})")
                        } else if matches!(lty, Type::Class(_))
                            && matches!(rty, Type::Class(_))
                            && lty != rty
                        {
                            format!("((const void*)({l_code}) == (const void*)({r_code}))")
                        } else {
                            format!("({l_code} == {r_code})")
                        }
                    }
                    BinOp::Neq => {
                        if matches!(lty, Type::Textorl) || matches!(rty, Type::Textorl) {
                            format!("(!cqt_str_eq({l_code}, {r_code}))")
                        } else if matches!(lty, Type::Class(_))
                            && matches!(rty, Type::Class(_))
                            && lty != rty
                        {
                            format!("((const void*)({l_code}) != (const void*)({r_code}))")
                        } else {
                            format!("({l_code} != {r_code})")
                        }
                    }
                    BinOp::Lt => format!("({l_code} < {r_code})"),
                    BinOp::Lte => format!("({l_code} <= {r_code})"),
                    BinOp::Gt => format!("({l_code} > {r_code})"),
                    BinOp::Gte => format!("({l_code} >= {r_code})"),
                    BinOp::And => format!("({l_code} && {r_code})"),
                    BinOp::Or => format!("({l_code} || {r_code})"),
                }
            }

            ExprKind::Call { callee, args, .. } => self.gen_call(callee, args, expr.span, expected),
        }
    }

    fn gen_call(
        &mut self,
        callee: &str,
        args: &[Expr],
        span: Span,
        expected: Option<&Type>,
    ) -> String {
        match callee {
            "jarl" => {
                if let Some(arg) = args.first() {
                    let arg_ty = self.expr_type(arg);
                    let arg_code = self.gen_expr(arg, Some(&arg_ty));
                    match arg_ty {
                        Type::Enterorl => format!("cqt_print_i64({arg_code})"),
                        Type::Decimarl => format!("cqt_print_f64({arg_code})"),
                        Type::Booleanorl => format!("cqt_print_bool({arg_code})"),
                        Type::Textorl => format!("cqt_print_str({arg_code})"),
                        Type::Lista(inner) => {
                            if let Some((_, suffix)) = mono_list_info(&inner) {
                                format!("cqt_print_list_{suffix}({arg_code})")
                            } else {
                                self.nested_list_print_needed.insert("nested".to_string());
                                format!("cqt_print_list_nested({arg_code})")
                            }
                        }
                        _ => format!("cqt_print_i64({arg_code})"),
                    }
                } else {
                    "cqt_print_str(cqt_str_from_lit(\"\"))".to_string()
                }
            }

            "escucharl" => "cqt_read_line()".to_string(),

            "a_textorl" => {
                let arg = &args[0];
                let arg_ty = self.expr_type(arg);
                let arg_code = self.gen_expr(arg, Some(&arg_ty));
                match arg_ty {
                    Type::Enterorl => format!("cqt_i64_to_str({arg_code})"),
                    Type::Decimarl => format!("cqt_f64_to_str({arg_code})"),
                    Type::Booleanorl => format!("cqt_bool_to_str({arg_code})"),
                    Type::Textorl => arg_code,
                    _ => format!("cqt_i64_to_str({arg_code})"),
                }
            }

            "a_enterorl" => {
                let arg = &args[0];
                let arg_ty = self.expr_type(arg);
                let arg_code = self.gen_expr(arg, Some(&arg_ty));
                match arg_ty {
                    Type::Enterorl => arg_code,
                    Type::Decimarl | Type::Booleanorl => format!("((int64_t)({arg_code}))"),
                    Type::Textorl => {
                        let loc = self.loc_args(span);
                        format!("cqt_str_to_i64({arg_code}, {loc})")
                    }
                    _ => format!("((int64_t)({arg_code}))"),
                }
            }

            "a_decimarl" => {
                let arg = &args[0];
                let arg_ty = self.expr_type(arg);
                let arg_code = self.gen_expr(arg, Some(&arg_ty));
                match arg_ty {
                    Type::Decimarl => arg_code,
                    Type::Enterorl | Type::Booleanorl => format!("((double)({arg_code}))"),
                    Type::Textorl => {
                        let loc = self.loc_args(span);
                        format!("cqt_str_to_f64({arg_code}, {loc})")
                    }
                    _ => format!("((double)({arg_code}))"),
                }
            }

            "largorl" => {
                let arg = &args[0];
                let arg_ty = self.expr_type(arg);
                let arg_code = self.gen_expr(arg, Some(&arg_ty));
                match &arg_ty {
                    Type::Textorl => format!("cqt_str_len({arg_code})"),
                    Type::Lista(inner) => {
                        if let Some((_, suffix)) = mono_list_info(inner) {
                            format!("cqt_list_{suffix}_len({arg_code})")
                        } else {
                            format!("cqt_list_len({arg_code})")
                        }
                    }
                    Type::Map(_, _) => format!("cqt_map_len({arg_code})"),
                    _ => format!("cqt_list_len({arg_code})"),
                }
            }

            "tiene" => {
                let map_arg = &args[0];
                let key_arg = &args[1];
                let map_ty = self.expr_type(map_arg);
                let k_ty = match &map_ty {
                    Type::Map(k, _) => (**k).clone(),
                    _ => self.expr_type(key_arg),
                };
                let map_code = self.gen_expr(map_arg, None);
                let key_code = self.gen_expr(key_arg, Some(&k_ty));
                let has_fn = if matches!(k_ty, Type::Enterorl) {
                    "cqt_map_has_i64"
                } else {
                    "cqt_map_has_str"
                };
                format!("{has_fn}({map_code}, {key_code})")
            }

            "quitarl" => {
                let map_arg = &args[0];
                let key_arg = &args[1];
                let map_ty = self.expr_type(map_arg);
                let k_ty = match &map_ty {
                    Type::Map(k, _) => (**k).clone(),
                    _ => self.expr_type(key_arg),
                };
                let map_code = self.gen_expr(map_arg, None);
                let key_code = self.gen_expr(key_arg, Some(&k_ty));
                let del_fn = if matches!(k_ty, Type::Enterorl) {
                    "cqt_map_del_i64"
                } else {
                    "cqt_map_del_str"
                };
                format!("{del_fn}({map_code}, {key_code})")
            }

            "claves" => {
                let map_arg = &args[0];
                let map_ty = self.expr_type(map_arg);
                let is_i64 = matches!(&map_ty, Type::Map(k, _) if matches!(**k, Type::Enterorl));
                let map_code = self.gen_expr(map_arg, None);
                if is_i64 {
                    format!("cqt_map_keys_i64({map_code})")
                } else {
                    format!("cqt_map_keys_str({map_code})")
                }
            }

            "empujarl" => {
                let list_arg = &args[0];
                let elem_arg = &args[1];
                let list_ty = self.expr_type(list_arg);
                let elem_ty = match &list_ty {
                    Type::Lista(inner) if !matches!(**inner, Type::Unknown) => (**inner).clone(),
                    _ => self.expr_type(elem_arg),
                };
                let list_code = self.gen_expr(list_arg, None);
                let elem_code = self.gen_expr(elem_arg, Some(&elem_ty));
                if let Some((_, suffix)) = mono_list_info(&elem_ty) {
                    format!("cqt_list_{suffix}_push({list_code}, {elem_code})")
                } else {
                    let tag = type_tag(&elem_ty);
                    let elem_c_ty = c_type(&elem_ty);
                    self.push_helpers
                        .insert(tag.clone(), elem_c_ty.to_string());
                    format!("cqt_push_{tag}({list_code}, {elem_code})")
                }
            }

            "sacarl" => {
                let list_arg = &args[0];
                let list_ty = self.expr_type(list_arg);
                let elem_ty = match &list_ty {
                    Type::Lista(inner) if !matches!(**inner, Type::Unknown) => (**inner).clone(),
                    _ => expected.cloned().unwrap_or(Type::Enterorl),
                };
                let list_code = self.gen_expr(list_arg, None);
                let loc = self.loc_args(span);
                if let Some((_, suffix)) = mono_list_info(&elem_ty) {
                    format!("cqt_list_{suffix}_pop({list_code}, {loc})")
                } else {
                    let tag = type_tag(&elem_ty);
                    let elem_c_ty = c_type(&elem_ty);
                    self.pop_helpers.insert(tag.clone(), elem_c_ty.to_string());
                    format!("cqt_pop_{tag}({list_code}, {loc})")
                }
            }

            "leer_ficherorl"
            | "escribir_ficherorl"
            | "anadir_ficherorl"
            | "existe_ficherorl"
            | "borrar_ficherorl"
            | "traepacarl"
            | "entornorl"
            | "tiempo_ms"
            | "acostarl"
            | "partirl"
            | "tienerl"
            | "reemplazarl"
            | "recortarl"
            | "granderl"
            | "chicorl"
            | "ejecutarl" => self.gen_fixed_builtin(callee, args, span),

            "leer_mmio" => {
                let dir_code = self.gen_expr(&args[0], Some(&Type::Enterorl));
                let loc = self.loc_args(span);
                format!(
                    "((void)({dir_code}), cqt_throw(cqt_str_from_lit(\"¡No puedor! `leer_mmio` solo está soportado en --target chpu.\"), {loc}), (int64_t)0)"
                )
            }

            "escribir_mmio" => {
                let dir_code = self.gen_expr(&args[0], Some(&Type::Enterorl));
                let val_code = self.gen_expr(&args[1], Some(&Type::Enterorl));
                let loc = self.loc_args(span);
                format!(
                    "((void)({dir_code}), (void)({val_code}), cqt_throw(cqt_str_from_lit(\"¡No puedor! `escribir_mmio` solo está soportado en --target chpu.\"), {loc}))"
                )
            }

            _ => {
                if let Some(cls_info) = self.type_info.classes.get(callee) {
                    let param_tys = &cls_info.constructor_params;
                    let mut arg_codes = Vec::with_capacity(args.len());
                    for (i, arg) in args.iter().enumerate() {
                        let expected_param = param_tys.get(i);
                        arg_codes.push(self.gen_expr(arg, expected_param));
                    }
                    format!("cqt_new_{callee}({})", arg_codes.join(", "))
                } else if self.class_ids.contains_key(callee) {
                    let arg_codes: Vec<String> =
                        args.iter().map(|a| self.gen_expr(a, None)).collect();
                    format!("cqt_new_{callee}({})", arg_codes.join(", "))
                } else if let Some(ext_sig) = self.type_info.externs.get(callee) {
                    let mut arg_codes = Vec::with_capacity(args.len());
                    for (i, arg) in args.iter().enumerate() {
                        let expected_param = ext_sig.params.get(i);
                        let code = self.gen_expr(arg, expected_param);
                        if matches!(expected_param, Some(Type::Textorl)) {
                            arg_codes.push(format!("({code}).data"));
                        } else {
                            arg_codes.push(code);
                        }
                    }
                    let call = format!("{callee}({})", arg_codes.join(", "));
                    if matches!(ext_sig.return_type, Type::Textorl) {
                        format!("cqt_str_from_lit({call})")
                    } else {
                        call
                    }
                } else {
                    let param_tys = self
                        .func_sigs
                        .get(callee)
                        .map(|(p, _)| p.clone())
                        .unwrap_or_default();
                    let mut arg_codes = Vec::with_capacity(args.len());
                    for (i, arg) in args.iter().enumerate() {
                        let expected_param = param_tys.get(i);
                        arg_codes.push(self.gen_expr(arg, expected_param));
                    }
                    format!("cqt_fn_{callee}({})", arg_codes.join(", "))
                }
            }
        }
    }

    fn gen_fixed_builtin(&mut self, callee: &str, args: &[Expr], span: Span) -> String {
        let (c_fn, param_tys, needs_loc): (&str, &[Type], bool) = match callee {
            "leer_ficherorl" => ("cqt_file_read", &[Type::Textorl], true),
            "escribir_ficherorl" => ("cqt_file_write", &[Type::Textorl, Type::Textorl], true),
            "anadir_ficherorl" => ("cqt_file_append", &[Type::Textorl, Type::Textorl], true),
            "existe_ficherorl" => ("cqt_file_exists", &[Type::Textorl], false),
            "borrar_ficherorl" => ("cqt_file_delete", &[Type::Textorl], true),
            "traepacarl" => ("cqt_args_list", &[], false),
            "entornorl" => ("cqt_env_get", &[Type::Textorl], false),
            "tiempo_ms" => ("cqt_time_ms", &[], false),
            "acostarl" => ("cqt_sleep_ms", &[Type::Enterorl], false),
            "partirl" => ("cqt_str_split", &[Type::Textorl, Type::Textorl], false),
            "tienerl" => ("cqt_str_contains", &[Type::Textorl, Type::Textorl], false),
            "reemplazarl" => (
                "cqt_str_replace",
                &[Type::Textorl, Type::Textorl, Type::Textorl],
                false,
            ),
            "recortarl" => ("cqt_str_trim", &[Type::Textorl], false),
            "granderl" => ("cqt_str_upper", &[Type::Textorl], false),
            "chicorl" => ("cqt_str_lower", &[Type::Textorl], false),
            "ejecutarl" => ("cqt_exec_cmd", &[Type::Textorl], false),
            _ => unreachable!("builtin desconocido: {callee}"),
        };
        let mut c_args: Vec<String> = args
            .iter()
            .enumerate()
            .map(|(i, arg)| self.gen_expr(arg, param_tys.get(i)))
            .collect();
        if needs_loc {
            c_args.push(self.loc_args(span));
        }
        format!("{c_fn}({})", c_args.join(", "))
    }

    fn resolve_var_decl_type(
        &self,
        stmt_span: Span,
        explicit_ty: Option<&Type>,
        init: &Expr,
    ) -> Type {
        if let Some(ty) = explicit_ty {
            if !matches!(ty, Type::Unknown) {
                return ty.clone();
            }
        }
        if let Some(ty) = self.type_info.var_types.get(&(stmt_span.start, stmt_span.end)) {
            if !matches!(ty, Type::Unknown) {
                return ty.clone();
            }
        }
        self.expr_type(init)
    }

    fn expr_type(&self, expr: &Expr) -> Type {
        if let Some(ty) = self
            .type_info
            .expr_types
            .get(&(expr.span.start, expr.span.end))
        {
            if !matches!(ty, Type::Unknown) {
                return ty.clone();
            }
        }
        self.infer_expr_fallback(expr)
    }

    fn infer_expr_fallback(&self, expr: &Expr) -> Type {
        match &expr.kind {
            ExprKind::IntLit(_) => Type::Enterorl,
            ExprKind::FloatLit(_) => Type::Decimarl,
            ExprKind::StringLit(_) => Type::Textorl,
            ExprKind::BoolLit(_) => Type::Booleanorl,
            ExprKind::Ident(name) => self
                .lookup_var(name)
                .map(|(_, ty)| ty.clone())
                .unwrap_or(Type::Unknown),
            ExprKind::ListLit(elems) => {
                let inner = elems
                    .first()
                    .map(|e| self.expr_type(e))
                    .unwrap_or(Type::Unknown);
                Type::Lista(Box::new(inner))
            }
            ExprKind::MapLit(entries) => {
                let (k, v) = entries
                    .first()
                    .map(|(k, v)| (self.expr_type(k), self.expr_type(v)))
                    .unwrap_or((Type::Unknown, Type::Unknown));
                Type::Map(Box::new(k), Box::new(v))
            }
            ExprKind::Index { object, .. } => match self.expr_type(object) {
                Type::Lista(inner) => *inner,
                Type::Map(_, val) => *val,
                _ => Type::Unknown,
            },
            ExprKind::Unary { op, operand } => match op {
                UnaryOp::Neg => self.expr_type(operand),
                UnaryOp::Not => Type::Booleanorl,
            },
            ExprKind::Binary { op, left, right } => match op {
                BinOp::Eq
                | BinOp::Neq
                | BinOp::Lt
                | BinOp::Lte
                | BinOp::Gt
                | BinOp::Gte
                | BinOp::And
                | BinOp::Or => Type::Booleanorl,
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                    let lt = self.expr_type(left);
                    if !matches!(lt, Type::Unknown) {
                        lt
                    } else {
                        self.expr_type(right)
                    }
                }
            },
            ExprKind::Call { callee, args, .. } => match callee.as_str() {
                "jarl"
                | "empujarl"
                | "quitarl"
                | "escribir_ficherorl"
                | "anadir_ficherorl"
                | "borrar_ficherorl"
                | "acostarl"
                | "escribir_mmio" => Type::Nadarl,
                "escucharl"
                | "a_textorl"
                | "leer_ficherorl"
                | "entornorl"
                | "reemplazarl"
                | "recortarl"
                | "granderl"
                | "chicorl" => Type::Textorl,
                "a_enterorl" | "largorl" | "tiempo_ms" | "ejecutarl" | "leer_mmio" => {
                    Type::Enterorl
                }
                "a_decimarl" => Type::Decimarl,
                "existe_ficherorl" | "tienerl" | "tiene" => Type::Booleanorl,
                "traepacarl" | "partirl" => Type::Lista(Box::new(Type::Textorl)),
                "claves" => args
                    .first()
                    .and_then(|a| match self.expr_type(a) {
                        Type::Map(k, _) => Some(Type::Lista(k)),
                        _ => None,
                    })
                    .unwrap_or(Type::Unknown),
                "sacarl" => args
                    .first()
                    .and_then(|a| match self.expr_type(a) {
                        Type::Lista(inner) => Some(*inner),
                        _ => None,
                    })
                    .unwrap_or(Type::Unknown),
                _ => {
                    if let Some(ext_sig) = self.type_info.externs.get(callee) {
                        ext_sig.return_type.clone()
                    } else if self.type_info.classes.contains_key(callee)
                        || self.class_ids.contains_key(callee)
                    {
                        Type::Class(callee.clone())
                    } else {
                        self.func_sigs
                            .get(callee)
                            .map(|(_, ret)| ret.clone())
                            .unwrap_or(Type::Unknown)
                    }
                }
            },
            ExprKind::SelfRef => self
                .current_class
                .as_ref()
                .map(|c| Type::Class(c.clone()))
                .unwrap_or(Type::Unknown),
            ExprKind::SuperRef => self
                .current_class_parent()
                .map(Type::Class)
                .unwrap_or(Type::Unknown),
            ExprKind::FieldAccess { object, field, .. } => match self.expr_type(object) {
                Type::Class(cls_name) => self.field_type(&cls_name, field),
                _ => Type::Unknown,
            },
            ExprKind::MethodCall { object, method, .. } => {
                if matches!(object.kind, ExprKind::SuperRef) && method == "parirl" {
                    Type::Nadarl
                } else if let Type::Class(cls_name) = self.expr_type(object) {
                    self.type_info
                        .classes
                        .get(&cls_name)
                        .and_then(|ci| ci.methods.get(method))
                        .map(|(_, ret, _)| ret.clone())
                        .unwrap_or(Type::Unknown)
                } else {
                    Type::Unknown
                }
            }
        }
    }

    fn block_uses_arena(&self, block: &Block) -> bool {
        self.block_uses_arena_kind(block, ArenaQueryKind::Any)
    }

    fn block_uses_class(&self, block: &Block) -> bool {
        self.block_uses_arena_kind(block, ArenaQueryKind::ClassOnly)
    }

    fn block_uses_arena_kind(&self, block: &Block, kind: ArenaQueryKind) -> bool {
        block
            .stmts
            .iter()
            .any(|s| self.stmt_uses_arena_kind(s, kind))
    }

    fn stmt_uses_arena_kind(&self, stmt: &Stmt, kind: ArenaQueryKind) -> bool {
        match &stmt.kind {
            StmtKind::VarDecl { ty, init, .. } => {
                let decl_uses_text = kind == ArenaQueryKind::Any
                    && (ty.as_ref().is_some_and(|t| matches!(t.ty, Type::Textorl))
                        || self
                            .type_info
                            .var_types
                            .get(&(stmt.span.start, stmt.span.end))
                            .is_some_and(|t| matches!(t, Type::Textorl)));
                decl_uses_text || self.expr_uses_arena_kind(init, kind)
            }
            StmtKind::Assign { target, value } => {
                let target_uses = match target {
                    AssignTarget::Var { .. } => false,
                    AssignTarget::Index { object, index, .. } => {
                        self.expr_uses_arena_kind(object, kind)
                            || self.expr_uses_arena_kind(index, kind)
                    }
                    AssignTarget::Field { object, .. } => {
                        self.expr_uses_arena_kind(object, kind)
                    }
                };
                target_uses || self.expr_uses_arena_kind(value, kind)
            }
            StmtKind::Expr(expr) => self.expr_uses_arena_kind(expr, kind),
            StmtKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.expr_uses_arena_kind(cond, kind)
                    || self.block_uses_arena_kind(then_block, kind)
                    || else_branch
                        .as_deref()
                        .is_some_and(|b| self.else_branch_uses_arena_kind(b, kind))
            }
            StmtKind::While { cond, body } => {
                self.expr_uses_arena_kind(cond, kind) || self.block_uses_arena_kind(body, kind)
            }
            StmtKind::ForIn { iterable, body, .. } => {
                self.expr_uses_arena_kind(iterable, kind)
                    || self.block_uses_arena_kind(body, kind)
            }
            StmtKind::Break | StmtKind::Continue => false,
            StmtKind::Return(opt_expr) => opt_expr
                .as_ref()
                .is_some_and(|e| self.expr_uses_arena_kind(e, kind)),
            StmtKind::Throw(_) => kind == ArenaQueryKind::Any,
            StmtKind::TryCatch {
                try_block,
                catch_block,
                ..
            } => {
                self.block_uses_arena_kind(try_block, kind)
                    || self.block_uses_arena_kind(catch_block, kind)
            }
        }
    }

    fn else_branch_uses_arena_kind(&self, branch: &ElseBranch, kind: ArenaQueryKind) -> bool {
        match branch {
            ElseBranch::Block(block) => self.block_uses_arena_kind(block, kind),
            ElseBranch::ElseIf(stmt) => self.stmt_uses_arena_kind(stmt, kind),
        }
    }

    fn method_call_uses_flag(
        &self,
        object: &Expr,
        method: &str,
        ctor_map: &HashMap<String, bool>,
        method_map: &HashMap<(String, String), bool>,
    ) -> bool {
        if matches!(object.kind, ExprKind::SuperRef) {
            if let Some(parent) = self.current_class_parent() {
                if method == "parirl" {
                    ctor_map.get(&parent).copied().unwrap_or(false)
                } else {
                    let def_cls = self
                        .type_info
                        .classes
                        .get(&parent)
                        .and_then(|ci| ci.methods.get(method))
                        .map(|(_, _, def)| def.clone())
                        .unwrap_or(parent);
                    method_map.get(&(def_cls, method.to_string())).copied().unwrap_or(false)
                }
            } else {
                false
            }
        } else if let Type::Class(cls_name) = self.expr_type(object) {
            method_map.iter().any(|((c, m), &used)| {
                used && m == method && (c == &cls_name || self.is_subclass(c, &cls_name))
            }) || self
                .type_info
                .classes
                .get(&cls_name)
                .and_then(|ci| ci.methods.get(method))
                .is_some_and(|(_, _, def)| {
                    method_map
                        .get(&(def.clone(), method.to_string()))
                        .copied()
                        .unwrap_or(false)
                })
        } else {
            false
        }
    }

    fn expr_uses_arena_kind(&self, expr: &Expr, kind: ArenaQueryKind) -> bool {
        match &expr.kind {
            ExprKind::IntLit(_) | ExprKind::FloatLit(_) | ExprKind::BoolLit(_) => false,
            ExprKind::StringLit(_) => kind == ArenaQueryKind::Any,
            ExprKind::Ident(_) | ExprKind::SelfRef | ExprKind::SuperRef => false,
            ExprKind::ListLit(elems) => elems.iter().any(|e| self.expr_uses_arena_kind(e, kind)),
            ExprKind::MapLit(entries) => entries.iter().any(|(k, v)| {
                self.expr_uses_arena_kind(k, kind) || self.expr_uses_arena_kind(v, kind)
            }),
            ExprKind::Index { object, index } => {
                self.expr_uses_arena_kind(object, kind) || self.expr_uses_arena_kind(index, kind)
            }
            ExprKind::FieldAccess { object, .. } => self.expr_uses_arena_kind(object, kind),
            ExprKind::Unary { operand, .. } => self.expr_uses_arena_kind(operand, kind),
            ExprKind::Binary { op, left, right } => {
                (kind == ArenaQueryKind::Any
                    && matches!(op, BinOp::Add)
                    && matches!(self.expr_type(expr), Type::Textorl))
                    || self.expr_uses_arena_kind(left, kind)
                    || self.expr_uses_arena_kind(right, kind)
            }
            ExprKind::Call { callee, args, .. } => {
                let is_class_ctor = self.type_info.classes.contains_key(callee)
                    || self.class_ids.contains_key(callee);
                let expr_ty = self.expr_type(expr);
                let ret_has_class = type_contains_class(&expr_ty);
                let text_hit = kind == ArenaQueryKind::Any
                    && (matches!(
                        callee.as_str(),
                        "escucharl"
                            | "a_textorl"
                            | "leer_ficherorl"
                            | "entornorl"
                            | "reemplazarl"
                            | "recortarl"
                            | "granderl"
                            | "chicorl"
                    ) || matches!(expr_ty, Type::Textorl));
                let (fn_map, ctor_map) = match kind {
                    ArenaQueryKind::Any => (&self.func_uses_arena, &self.ctor_uses_arena),
                    ArenaQueryKind::ClassOnly => (&self.func_uses_class, &self.ctor_uses_class),
                };
                text_hit
                    || is_class_ctor
                    || ret_has_class
                    || fn_map.get(callee).copied().unwrap_or(false)
                    || ctor_map.get(callee).copied().unwrap_or(false)
                    || args.iter().any(|a| self.expr_uses_arena_kind(a, kind))
            }
            ExprKind::MethodCall {
                object,
                method,
                args,
                ..
            } => {
                let expr_ty = self.expr_type(expr);
                let ret_has_class = type_contains_class(&expr_ty);
                let (ctor_map, method_map) = match kind {
                    ArenaQueryKind::Any => (&self.ctor_uses_arena, &self.method_uses_arena),
                    ArenaQueryKind::ClassOnly => (&self.ctor_uses_class, &self.method_uses_class),
                };
                let callee_uses = self.method_call_uses_flag(object, method, ctor_map, method_map);
                let text_hit = kind == ArenaQueryKind::Any && matches!(expr_ty, Type::Textorl);
                text_hit
                    || ret_has_class
                    || callee_uses
                    || self.expr_uses_arena_kind(object, kind)
                    || args.iter().any(|a| self.expr_uses_arena_kind(a, kind))
            }
        }
    }

    fn fn_escapes_class_to_caller(
        &self,
        params: &[Param],
        has_self: bool,
        body: &Block,
    ) -> bool {
        let outer_vars: HashMap<String, Type> = params
            .iter()
            .map(|p| (p.name.clone(), p.ty.ty.clone()))
            .collect();
        self.block_escapes_class_to_outer_with(body, &outer_vars, has_self, None)
    }

    fn block_escapes_class_to_outer(
        &self,
        body: &Block,
        loop_var: Option<(&str, &Type)>,
    ) -> bool {
        let mut outer_vars = HashMap::new();
        for scope in &self.scopes {
            for (name, (_, ty)) in scope {
                outer_vars.insert(name.clone(), ty.clone());
            }
        }
        self.block_escapes_class_to_outer_with(
            body,
            &outer_vars,
            self.current_class.is_some(),
            loop_var,
        )
    }

    fn block_escapes_class_to_outer_with(
        &self,
        block: &Block,
        outer_vars: &HashMap<String, Type>,
        has_self: bool,
        loop_var: Option<(&str, &Type)>,
    ) -> bool {
        let mut init_scope = HashMap::new();
        if let Some((var_name, elem_ty)) = loop_var {
            init_scope.insert(var_name.to_string(), type_contains_class(elem_ty));
        }
        let mut ctx = ClassEscapeCtx {
            outer_vars,
            has_self,
            inner_locals: vec![init_scope],
        };
        self.block_escapes_class_in(block, &mut ctx)
    }

    fn block_escapes_class_in(&self, block: &Block, ctx: &mut ClassEscapeCtx<'_>) -> bool {
        block
            .stmts
            .iter()
            .any(|s| self.stmt_escapes_class_in(s, ctx))
    }

    fn else_branch_escapes_class_in(
        &self,
        branch: &ElseBranch,
        ctx: &mut ClassEscapeCtx<'_>,
    ) -> bool {
        match branch {
            ElseBranch::Block(block) => {
                ctx.inner_locals.push(HashMap::new());
                let esc = self.block_escapes_class_in(block, ctx);
                ctx.inner_locals.pop();
                esc
            }
            ElseBranch::ElseIf(stmt) => self.stmt_escapes_class_in(stmt, ctx),
        }
    }

    fn stmt_escapes_class_in(&self, stmt: &Stmt, ctx: &mut ClassEscapeCtx<'_>) -> bool {
        match &stmt.kind {
            StmtKind::VarDecl { name, init, .. } => {
                if self.expr_escapes_class_in(init, ctx) {
                    return true;
                }
                let tainted = self.expr_mentions_outer_class_ref(init, ctx);
                if let Some(scope) = ctx.inner_locals.last_mut() {
                    scope.insert(name.clone(), tainted);
                }
                false
            }
            StmtKind::Assign { target, value } => {
                if self.expr_escapes_class_in(value, ctx) {
                    return true;
                }
                match target {
                    AssignTarget::Var { name, .. } => {
                        let mentions_outer = self.expr_mentions_outer_class_ref(value, ctx);
                        if let Some(tainted_slot) = ctx.lookup_inner_mut(name) {
                            if mentions_outer {
                                *tainted_slot = true;
                            }
                            false
                        } else {
                            ctx.outer_vars.get(name).is_some_and(type_contains_class)
                                || type_contains_class(&self.expr_type(value))
                        }
                    }
                    AssignTarget::Field { object, field, .. } => {
                        if self.expr_escapes_class_in(object, ctx) {
                            return true;
                        }
                        let field_ty = match self.expr_type(object) {
                            Type::Class(cls_name) => self.field_type(&cls_name, field),
                            _ => self.expr_type(value),
                        };
                        (type_contains_class(&field_ty)
                            || type_contains_class(&self.expr_type(value)))
                            && ctx.is_target_outer_or_tainted(object)
                    }
                    AssignTarget::Index { object, index, .. } => {
                        if self.expr_escapes_class_in(object, ctx)
                            || self.expr_escapes_class_in(index, ctx)
                        {
                            return true;
                        }
                        (type_contains_class(&self.expr_type(object))
                            || type_contains_class(&self.expr_type(value)))
                            && ctx.is_target_outer_or_tainted(object)
                    }
                }
            }
            StmtKind::Expr(expr) => self.expr_escapes_class_in(expr, ctx),
            StmtKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                if self.expr_escapes_class_in(cond, ctx) {
                    return true;
                }
                ctx.inner_locals.push(HashMap::new());
                let then_esc = self.block_escapes_class_in(then_block, ctx);
                ctx.inner_locals.pop();
                then_esc
                    || else_branch
                        .as_deref()
                        .is_some_and(|b| self.else_branch_escapes_class_in(b, ctx))
            }
            StmtKind::While { cond, body } => {
                if self.expr_escapes_class_in(cond, ctx) {
                    return true;
                }
                ctx.inner_locals.push(HashMap::new());
                let body_esc = self.block_escapes_class_in(body, ctx);
                ctx.inner_locals.pop();
                body_esc
            }
            StmtKind::ForIn {
                var_name,
                iterable,
                body,
                ..
            } => {
                if self.expr_escapes_class_in(iterable, ctx) {
                    return true;
                }
                let iter_tainted = self.expr_mentions_outer_class_ref(iterable, ctx);
                ctx.inner_locals.push(HashMap::new());
                if let Some(scope) = ctx.inner_locals.last_mut() {
                    scope.insert(var_name.clone(), iter_tainted);
                }
                let body_esc = self.block_escapes_class_in(body, ctx);
                ctx.inner_locals.pop();
                body_esc
            }
            StmtKind::Break | StmtKind::Continue => false,
            StmtKind::Return(opt_expr) => opt_expr
                .as_ref()
                .is_some_and(|e| self.expr_escapes_class_in(e, ctx)),
            StmtKind::Throw(expr) => self.expr_escapes_class_in(expr, ctx),
            StmtKind::TryCatch {
                try_block,
                err_name,
                catch_block,
            } => {
                ctx.inner_locals.push(HashMap::new());
                let try_esc = self.block_escapes_class_in(try_block, ctx);
                ctx.inner_locals.pop();
                if try_esc {
                    return true;
                }
                ctx.inner_locals.push(HashMap::new());
                if let Some(scope) = ctx.inner_locals.last_mut() {
                    scope.insert(err_name.clone(), false);
                }
                let catch_esc = self.block_escapes_class_in(catch_block, ctx);
                ctx.inner_locals.pop();
                catch_esc
            }
        }
    }

    fn expr_escapes_class_in(&self, expr: &Expr, ctx: &ClassEscapeCtx<'_>) -> bool {
        match &expr.kind {
            ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::StringLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::Ident(_)
            | ExprKind::SelfRef
            | ExprKind::SuperRef => false,
            ExprKind::ListLit(elems) => elems.iter().any(|e| self.expr_escapes_class_in(e, ctx)),
            ExprKind::MapLit(entries) => entries.iter().any(|(k, v)| {
                self.expr_escapes_class_in(k, ctx) || self.expr_escapes_class_in(v, ctx)
            }),
            ExprKind::Index { object, index } => {
                self.expr_escapes_class_in(object, ctx) || self.expr_escapes_class_in(index, ctx)
            }
            ExprKind::FieldAccess { object, .. } => self.expr_escapes_class_in(object, ctx),
            ExprKind::Unary { operand, .. } => self.expr_escapes_class_in(operand, ctx),
            ExprKind::Binary { left, right, .. } => {
                self.expr_escapes_class_in(left, ctx) || self.expr_escapes_class_in(right, ctx)
            }
            ExprKind::Call { callee, args, .. } => {
                if args.iter().any(|a| self.expr_escapes_class_in(a, ctx)) {
                    return true;
                }
                if callee == "empujarl" {
                    return args.first().is_some_and(|list| {
                        (type_contains_class(&self.expr_type(list))
                            || args
                                .get(1)
                                .is_some_and(|elem| type_contains_class(&self.expr_type(elem))))
                            && ctx.is_target_outer_or_tainted(list)
                    });
                }
                if is_pure_builtin(callee) {
                    return false;
                }
                let has_outer_ref = args
                    .iter()
                    .any(|a| self.expr_mentions_outer_class_ref(a, ctx));
                if !has_outer_ref {
                    return false;
                }
                let callee_allocates_class = self
                    .func_uses_class
                    .get(callee)
                    .copied()
                    .unwrap_or(false)
                    || self.ctor_uses_class.get(callee).copied().unwrap_or(false);
                let class_arg_count = args
                    .iter()
                    .filter(|a| type_contains_class(&self.expr_type(a)))
                    .count();
                callee_allocates_class || class_arg_count >= 2
            }
            ExprKind::MethodCall {
                object,
                method,
                args,
                ..
            } => {
                if self.expr_escapes_class_in(object, ctx)
                    || args.iter().any(|a| self.expr_escapes_class_in(a, ctx))
                {
                    return true;
                }
                let has_outer_ref = self.expr_mentions_outer_class_ref(object, ctx)
                    || args
                        .iter()
                        .any(|a| self.expr_mentions_outer_class_ref(a, ctx));
                if !has_outer_ref {
                    return false;
                }
                let callee_allocates_class = self.method_call_uses_flag(
                    object,
                    method,
                    &self.ctor_uses_class,
                    &self.method_uses_class,
                );
                callee_allocates_class
                    || args.iter().any(|a| type_contains_class(&self.expr_type(a)))
            }
        }
    }

    fn expr_mentions_outer_class_ref(&self, expr: &Expr, ctx: &ClassEscapeCtx<'_>) -> bool {
        match &expr.kind {
            ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::StringLit(_)
            | ExprKind::BoolLit(_) => false,
            ExprKind::SelfRef | ExprKind::SuperRef => ctx.has_self,
            ExprKind::Ident(id) => match ctx.lookup_inner(id) {
                Some(tainted) => tainted,
                None => ctx.outer_vars.get(id).is_some_and(type_contains_class),
            },
            ExprKind::ListLit(elems) => elems
                .iter()
                .any(|e| self.expr_mentions_outer_class_ref(e, ctx)),
            ExprKind::MapLit(entries) => entries.iter().any(|(k, v)| {
                self.expr_mentions_outer_class_ref(k, ctx)
                    || self.expr_mentions_outer_class_ref(v, ctx)
            }),
            ExprKind::Index { object, index } => {
                self.expr_mentions_outer_class_ref(object, ctx)
                    || self.expr_mentions_outer_class_ref(index, ctx)
            }
            ExprKind::FieldAccess { object, .. } => {
                self.expr_mentions_outer_class_ref(object, ctx)
            }
            ExprKind::Unary { operand, .. } => self.expr_mentions_outer_class_ref(operand, ctx),
            ExprKind::Binary { left, right, .. } => {
                self.expr_mentions_outer_class_ref(left, ctx)
                    || self.expr_mentions_outer_class_ref(right, ctx)
            }
            ExprKind::Call { args, .. } => args
                .iter()
                .any(|a| self.expr_mentions_outer_class_ref(a, ctx)),
            ExprKind::MethodCall { object, args, .. } => {
                self.expr_mentions_outer_class_ref(object, ctx)
                    || args
                        .iter()
                        .any(|a| self.expr_mentions_outer_class_ref(a, ctx))
            }
        }
    }

    fn block_assigns_outer_textorl(&self, block: &Block) -> bool {
        let mut inner_scopes: Vec<HashSet<String>> = vec![HashSet::new()];
        self.block_assigns_outer_textorl_in(block, &mut inner_scopes)
    }

    fn block_assigns_outer_textorl_in(
        &self,
        block: &Block,
        inner_scopes: &mut Vec<HashSet<String>>,
    ) -> bool {
        block
            .stmts
            .iter()
            .any(|stmt| self.stmt_assigns_outer_textorl(stmt, inner_scopes))
    }

    fn stmt_assigns_outer_textorl(
        &self,
        stmt: &Stmt,
        inner_scopes: &mut Vec<HashSet<String>>,
    ) -> bool {
        match &stmt.kind {
            StmtKind::VarDecl { name, .. } => {
                if let Some(scope) = inner_scopes.last_mut() {
                    scope.insert(name.clone());
                }
                false
            }
            StmtKind::Assign { target, .. } => {
                if let AssignTarget::Var { name, .. } = target {
                    let is_inner = inner_scopes.iter().any(|sc| sc.contains(name));
                    if !is_inner
                        && self
                            .lookup_var(name)
                            .is_some_and(|(_, ty)| matches!(ty, Type::Textorl))
                    {
                        return true;
                    }
                }
                false
            }
            StmtKind::If {
                then_block,
                else_branch,
                ..
            } => {
                inner_scopes.push(HashSet::new());
                let then_assigns = self.block_assigns_outer_textorl_in(then_block, inner_scopes);
                inner_scopes.pop();
                if then_assigns {
                    return true;
                }
                else_branch
                    .as_deref()
                    .is_some_and(|b| self.else_branch_assigns_outer_textorl(b, inner_scopes))
            }
            StmtKind::While { body, .. } => {
                inner_scopes.push(HashSet::new());
                let body_assigns = self.block_assigns_outer_textorl_in(body, inner_scopes);
                inner_scopes.pop();
                body_assigns
            }
            StmtKind::ForIn { var_name, body, .. } => {
                inner_scopes.push(HashSet::new());
                if let Some(scope) = inner_scopes.last_mut() {
                    scope.insert(var_name.clone());
                }
                let body_assigns = self.block_assigns_outer_textorl_in(body, inner_scopes);
                inner_scopes.pop();
                body_assigns
            }
            StmtKind::TryCatch {
                try_block,
                err_name,
                catch_block,
            } => {
                inner_scopes.push(HashSet::new());
                let try_assigns = self.block_assigns_outer_textorl_in(try_block, inner_scopes);
                inner_scopes.pop();
                if try_assigns {
                    return true;
                }
                inner_scopes.push(HashSet::new());
                if let Some(scope) = inner_scopes.last_mut() {
                    scope.insert(err_name.clone());
                }
                let catch_assigns = self.block_assigns_outer_textorl_in(catch_block, inner_scopes);
                inner_scopes.pop();
                catch_assigns
            }
            StmtKind::Expr(_)
            | StmtKind::Break
            | StmtKind::Continue
            | StmtKind::Return(_)
            | StmtKind::Throw(_) => false,
        }
    }

    fn else_branch_assigns_outer_textorl(
        &self,
        branch: &ElseBranch,
        inner_scopes: &mut Vec<HashSet<String>>,
    ) -> bool {
        match branch {
            ElseBranch::Block(block) => {
                inner_scopes.push(HashSet::new());
                let assigns = self.block_assigns_outer_textorl_in(block, inner_scopes);
                inner_scopes.pop();
                assigns
            }
            ElseBranch::ElseIf(stmt) => self.stmt_assigns_outer_textorl(stmt, inner_scopes),
        }
    }

    fn choose_loop_arena_mode(
        &mut self,
        body: &Block,
        loop_var: Option<(&str, &Type)>,
    ) -> LoopArenaMode {
        if !self.block_uses_arena(body) {
            return LoopArenaMode::None;
        }
        if self.block_escapes_class_to_outer(body, loop_var) {
            return LoopArenaMode::None;
        }
        if self.block_assigns_outer_textorl(body) {
            if self.block_uses_class(body) {
                return LoopArenaMode::None;
            }
            let id = self.loop_mark_counter;
            self.loop_mark_counter += 1;
            let live_vars = self.live_outer_textorl_vars();
            LoopArenaMode::Compact {
                mark_name: format!("__cqt_compact_mark_{id}"),
                arr_name: format!("__cqt_live_{id}"),
                live_vars,
            }
        } else {
            let id = self.loop_mark_counter;
            self.loop_mark_counter += 1;
            LoopArenaMode::Scratch(format!("__cqt_loop_mark_{id}"))
        }
    }

    fn live_outer_textorl_vars(&self) -> Vec<String> {
        let mut names = Vec::new();
        for scope in &self.scopes {
            for (c_name, ty) in scope.values() {
                if matches!(ty, Type::Textorl) {
                    names.push(c_name.clone());
                }
            }
        }
        names.sort();
        names.dedup();
        names
    }

    fn has_any_fn_frees(&self) -> bool {
        self.scope_frees.iter().any(|f| !f.is_empty())
    }

    fn emit_all_scope_frees(&self, pad: &str, out: &mut String) {
        for frees in self.scope_frees.iter().rev() {
            for free_stmt in frees.iter().rev() {
                let _ = writeln!(out, "{pad}{free_stmt}");
            }
        }
    }

    fn emit_loop_scope_frees(&self, pad: &str, out: &mut String) {
        let start = *self.loop_scope_depths.last().unwrap_or(&self.scope_frees.len());
        if start < self.scope_frees.len() {
            for frees in self.scope_frees[start..].iter().rev() {
                for free_stmt in frees.iter().rev() {
                    let _ = writeln!(out, "{pad}{free_stmt}");
                }
            }
        }
    }

    fn var_escapes_in_stmts(&self, name: &str, stmts: &[Stmt]) -> bool {
        let mut inner_scopes: Vec<HashSet<String>> = vec![HashSet::new()];
        stmts
            .iter()
            .any(|s| stmt_escapes_var(s, name, &mut inner_scopes))
    }

    fn loc_args(&self, span: Span) -> String {
        let line = span.line.max(1);
        let col = span.col.max(1);
        let func_lit = c_string_lit(&self.current_func);
        format!("{}, {line}, {col}, {func_lit}", self.source_name_lit)
    }
}

struct ClassEscapeCtx<'a> {
    outer_vars: &'a HashMap<String, Type>,
    has_self: bool,
    inner_locals: Vec<HashMap<String, bool>>,
}

impl<'a> ClassEscapeCtx<'a> {
    fn lookup_inner(&self, name: &str) -> Option<bool> {
        for scope in self.inner_locals.iter().rev() {
            if let Some(&tainted) = scope.get(name) {
                return Some(tainted);
            }
        }
        None
    }

    fn lookup_inner_mut(&mut self, name: &str) -> Option<&mut bool> {
        for scope in self.inner_locals.iter_mut().rev() {
            if let Some(tainted) = scope.get_mut(name) {
                return Some(tainted);
            }
        }
        None
    }

    fn is_target_outer_or_tainted(&self, expr: &Expr) -> bool {
        match &expr.kind {
            ExprKind::Ident(id) => !matches!(self.lookup_inner(id), Some(false)),
            _ => true,
        }
    }
}

fn type_contains_class(ty: &Type) -> bool {
    match ty {
        Type::Class(_) => true,
        Type::Lista(inner) => type_contains_class(inner),
        Type::Map(k, v) => type_contains_class(k) || type_contains_class(v),
        _ => false,
    }
}

fn is_pure_builtin(callee: &str) -> bool {
    matches!(
        callee,
        "jarl"
            | "largorl"
            | "sacarl"
            | "quitarl"
            | "tiene"
            | "claves"
            | "tienerl"
            | "a_textorl"
            | "a_enterorl"
            | "a_decimarl"
            | "escucharl"
            | "leer_ficherorl"
            | "escribir_ficherorl"
            | "anadir_ficherorl"
            | "existe_ficherorl"
            | "borrar_ficherorl"
            | "traepacarl"
            | "entornorl"
            | "tiempo_ms"
            | "acostarl"
            | "partirl"
            | "reemplazarl"
            | "recortarl"
            | "granderl"
            | "chicorl"
            | "ejecutarl"
            | "leer_mmio"
            | "escribir_mmio"
    )
}

fn emit_compact_call(
    pad: &str,
    mark_name: &str,
    arr_name: &str,
    live_vars: &[String],
    out: &mut String,
) {
    if live_vars.is_empty() {
        let _ = writeln!(
            out,
            "{pad}cqt_arena_maybe_compact_strs({mark_name}, NULL, 0);"
        );
    } else {
        let ptrs = live_vars
            .iter()
            .map(|v| format!("&{v}"))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            out,
            "{pad}{{ CqtStr *{arr_name}[] = {{ {ptrs} }}; cqt_arena_maybe_compact_strs({mark_name}, {arr_name}, {}); }}",
            live_vars.len()
        );
    }
}

fn is_fresh_list_or_map_init(init: &Expr) -> bool {
    match &init.kind {
        ExprKind::ListLit(_) | ExprKind::MapLit(_) => true,
        ExprKind::Call { callee, .. } => {
            matches!(callee.as_str(), "partirl" | "claves" | "traepacarl")
        }
        _ => false,
    }
}

fn free_call_for_local_var(c_name: &str, ty: &Type, init: &Expr) -> Option<String> {
    if !is_fresh_list_or_map_init(init) {
        return None;
    }
    match ty {
        Type::Lista(inner) => {
            if let Some((_, suffix)) = mono_list_info(inner) {
                Some(format!("cqt_list_{suffix}_free({c_name});"))
            } else {
                Some(format!("cqt_list_free({c_name});"))
            }
        }
        Type::Map(_, _) => Some(format!("cqt_map_free({c_name});")),
        _ => None,
    }
}

fn block_always_terminates(block: &Block) -> bool {
    block.stmts.iter().any(stmt_always_terminates)
}

fn stmt_always_terminates(stmt: &Stmt) -> bool {
    match &stmt.kind {
        StmtKind::Return(_) | StmtKind::Break | StmtKind::Continue | StmtKind::Throw(_) => true,
        StmtKind::If {
            then_block,
            else_branch: Some(else_br),
            ..
        } => block_always_terminates(then_block) && else_branch_always_terminates(else_br),
        StmtKind::TryCatch {
            try_block,
            catch_block,
            ..
        } => block_always_terminates(try_block) && block_always_terminates(catch_block),
        _ => false,
    }
}

fn else_branch_always_terminates(branch: &ElseBranch) -> bool {
    match branch {
        ElseBranch::Block(block) => block_always_terminates(block),
        ElseBranch::ElseIf(stmt) => stmt_always_terminates(stmt),
    }
}

fn is_shadowed(name: &str, inner_scopes: &[HashSet<String>]) -> bool {
    inner_scopes.iter().any(|sc| sc.contains(name))
}

fn expr_mentions_var(expr: &Expr, name: &str, inner_scopes: &[HashSet<String>]) -> bool {
    match &expr.kind {
        ExprKind::IntLit(_)
        | ExprKind::FloatLit(_)
        | ExprKind::StringLit(_)
        | ExprKind::BoolLit(_)
        | ExprKind::SelfRef
        | ExprKind::SuperRef => false,
        ExprKind::Ident(id) => id == name && !is_shadowed(name, inner_scopes),
        ExprKind::ListLit(elems) => elems.iter().any(|e| expr_mentions_var(e, name, inner_scopes)),
        ExprKind::MapLit(entries) => entries
            .iter()
            .any(|(k, v)| expr_mentions_var(k, name, inner_scopes) || expr_mentions_var(v, name, inner_scopes)),
        ExprKind::Index { object, index } => {
            expr_mentions_var(object, name, inner_scopes) || expr_mentions_var(index, name, inner_scopes)
        }
        ExprKind::FieldAccess { object, .. } => expr_mentions_var(object, name, inner_scopes),
        ExprKind::Unary { operand, .. } => expr_mentions_var(operand, name, inner_scopes),
        ExprKind::Binary { left, right, .. } => {
            expr_mentions_var(left, name, inner_scopes) || expr_mentions_var(right, name, inner_scopes)
        }
        ExprKind::Call { args, .. } => args.iter().any(|a| expr_mentions_var(a, name, inner_scopes)),
        ExprKind::MethodCall { object, args, .. } => {
            expr_mentions_var(object, name, inner_scopes)
                || args.iter().any(|a| expr_mentions_var(a, name, inner_scopes))
        }
    }
}

fn expr_escapes_var(expr: &Expr, name: &str, inner_scopes: &[HashSet<String>]) -> bool {
    match &expr.kind {
        ExprKind::IntLit(_)
        | ExprKind::FloatLit(_)
        | ExprKind::StringLit(_)
        | ExprKind::BoolLit(_)
        | ExprKind::SelfRef
        | ExprKind::SuperRef => false,
        ExprKind::Ident(id) => id == name && !is_shadowed(name, inner_scopes),
        ExprKind::ListLit(elems) => elems.iter().any(|e| expr_escapes_var(e, name, inner_scopes)),
        ExprKind::MapLit(entries) => entries
            .iter()
            .any(|(k, v)| expr_escapes_var(k, name, inner_scopes) || expr_escapes_var(v, name, inner_scopes)),
        ExprKind::Index { object, index } => {
            let obj_escapes = !matches!(&object.kind, ExprKind::Ident(_))
                && expr_escapes_var(object, name, inner_scopes);
            obj_escapes || expr_escapes_var(index, name, inner_scopes)
        }
        ExprKind::FieldAccess { object, .. } => expr_escapes_var(object, name, inner_scopes),
        ExprKind::Unary { operand, .. } => expr_escapes_var(operand, name, inner_scopes),
        ExprKind::Binary { left, right, .. } => {
            expr_escapes_var(left, name, inner_scopes) || expr_escapes_var(right, name, inner_scopes)
        }
        ExprKind::Call { callee, args, .. } => {
            if matches!(
                callee.as_str(),
                "empujarl" | "sacarl" | "largorl" | "jarl" | "tiene" | "quitarl" | "claves"
            ) {
                let first_escapes = args.first().is_some_and(|a0| {
                    !matches!(&a0.kind, ExprKind::Ident(_))
                        && expr_escapes_var(a0, name, inner_scopes)
                });
                let rest_escapes = args
                    .iter()
                    .skip(1)
                    .any(|a| expr_escapes_var(a, name, inner_scopes));
                first_escapes || rest_escapes
            } else {
                args.iter().any(|a| expr_escapes_var(a, name, inner_scopes))
            }
        }
        ExprKind::MethodCall { object, args, .. } => {
            expr_escapes_var(object, name, inner_scopes)
                || args.iter().any(|a| expr_escapes_var(a, name, inner_scopes))
        }
    }
}

fn block_escapes_var(
    block: &Block,
    name: &str,
    inner_scopes: &mut Vec<HashSet<String>>,
) -> bool {
    block
        .stmts
        .iter()
        .any(|s| stmt_escapes_var(s, name, inner_scopes))
}

fn else_branch_escapes_var(
    branch: &ElseBranch,
    name: &str,
    inner_scopes: &mut Vec<HashSet<String>>,
) -> bool {
    match branch {
        ElseBranch::Block(block) => {
            inner_scopes.push(HashSet::new());
            let esc = block_escapes_var(block, name, inner_scopes);
            inner_scopes.pop();
            esc
        }
        ElseBranch::ElseIf(stmt) => stmt_escapes_var(stmt, name, inner_scopes),
    }
}

fn stmt_escapes_var(
    stmt: &Stmt,
    name: &str,
    inner_scopes: &mut Vec<HashSet<String>>,
) -> bool {
    match &stmt.kind {
        StmtKind::VarDecl {
            name: decl_name,
            init,
            ..
        } => {
            if expr_escapes_var(init, name, inner_scopes) {
                return true;
            }
            if let Some(scope) = inner_scopes.last_mut() {
                scope.insert(decl_name.clone());
            }
            false
        }
        StmtKind::Assign { target, value } => {
            let target_escapes = match target {
                AssignTarget::Var { name: tname, .. } => {
                    tname == name && !is_shadowed(name, inner_scopes)
                }
                AssignTarget::Index { object, index, .. } => {
                    (!matches!(&object.kind, ExprKind::Ident(_))
                        && expr_escapes_var(object, name, inner_scopes))
                        || expr_escapes_var(index, name, inner_scopes)
                }
                AssignTarget::Field { object, .. } => expr_escapes_var(object, name, inner_scopes),
            };
            target_escapes || expr_escapes_var(value, name, inner_scopes)
        }
        StmtKind::Expr(expr) => expr_escapes_var(expr, name, inner_scopes),
        StmtKind::If {
            cond,
            then_block,
            else_branch,
        } => {
            if expr_escapes_var(cond, name, inner_scopes) {
                return true;
            }
            inner_scopes.push(HashSet::new());
            let then_esc = block_escapes_var(then_block, name, inner_scopes);
            inner_scopes.pop();
            if then_esc {
                return true;
            }
            else_branch
                .as_deref()
                .is_some_and(|b| else_branch_escapes_var(b, name, inner_scopes))
        }
        StmtKind::While { cond, body } => {
            if expr_escapes_var(cond, name, inner_scopes) {
                return true;
            }
            inner_scopes.push(HashSet::new());
            let body_esc = block_escapes_var(body, name, inner_scopes);
            inner_scopes.pop();
            body_esc
        }
        StmtKind::ForIn {
            var_name,
            iterable,
            body,
            ..
        } => {
            let iter_esc = !matches!(&iterable.kind, ExprKind::Ident(_))
                && expr_escapes_var(iterable, name, inner_scopes);
            if iter_esc {
                return true;
            }
            inner_scopes.push(HashSet::new());
            if let Some(scope) = inner_scopes.last_mut() {
                scope.insert(var_name.clone());
            }
            let body_esc = block_escapes_var(body, name, inner_scopes);
            inner_scopes.pop();
            body_esc
        }
        StmtKind::Break | StmtKind::Continue => false,
        StmtKind::Return(opt_expr) => opt_expr
            .as_ref()
            .is_some_and(|e| expr_mentions_var(e, name, inner_scopes)),
        StmtKind::Throw(expr) => expr_mentions_var(expr, name, inner_scopes),
        StmtKind::TryCatch {
            try_block,
            err_name,
            catch_block,
        } => {
            inner_scopes.push(HashSet::new());
            let try_esc = block_escapes_var(try_block, name, inner_scopes);
            inner_scopes.pop();
            if try_esc {
                return true;
            }
            inner_scopes.push(HashSet::new());
            if let Some(scope) = inner_scopes.last_mut() {
                scope.insert(err_name.clone());
            }
            let catch_esc = block_escapes_var(catch_block, name, inner_scopes);
            inner_scopes.pop();
            catch_esc
        }
    }
}

fn mono_list_info(elem_ty: &Type) -> Option<(&'static str, &'static str)> {
    match elem_ty {
        Type::Enterorl => Some(("CqtListI64*", "i64")),
        Type::Decimarl => Some(("CqtListF64*", "f64")),
        Type::Booleanorl => Some(("CqtListBool*", "bool")),
        Type::Textorl => Some(("CqtListStr*", "str")),
        _ => None,
    }
}

fn map_key_kind(key_ty: &Type) -> &'static str {
    if matches!(key_ty, Type::Enterorl) {
        "CQT_MAP_KEY_I64"
    } else {
        "CQT_MAP_KEY_STR"
    }
}

fn map_set_fn(key_ty: &Type) -> &'static str {
    if matches!(key_ty, Type::Enterorl) {
        "cqt_map_set_i64"
    } else {
        "cqt_map_set_str"
    }
}

fn map_get_fn(key_ty: &Type) -> &'static str {
    if matches!(key_ty, Type::Enterorl) {
        "cqt_map_get_i64"
    } else {
        "cqt_map_get_str"
    }
}

fn c_type(ty: &Type) -> String {
    match ty {
        Type::Enterorl => "int64_t".to_string(),
        Type::Decimarl => "double".to_string(),
        Type::Textorl => "CqtStr".to_string(),
        Type::Booleanorl => "bool".to_string(),
        Type::Nadarl => "void".to_string(),
        Type::Lista(inner) => mono_list_info(inner)
            .map(|(c_ty, _)| c_ty.to_string())
            .unwrap_or_else(|| "CqtList*".to_string()),
        Type::Map(_, _) => "CqtMap*".to_string(),
        Type::Class(name) => format!("CqtCls_{name}*"),
        Type::Unknown => "int64_t".to_string(),
    }
}

fn type_tag(ty: &Type) -> String {
    match ty {
        Type::Enterorl => "i64".to_string(),
        Type::Decimarl => "f64".to_string(),
        Type::Textorl => "str".to_string(),
        Type::Booleanorl => "bool".to_string(),
        Type::Nadarl => "void".to_string(),
        Type::Lista(inner) => format!("list_{}", type_tag(inner)),
        Type::Map(k, v) => format!("map_{}_{}", type_tag(k), type_tag(v)),
        Type::Class(name) => format!("cls_{name}"),
        Type::Unknown => "i64".to_string(),
    }
}

fn format_i64(v: i64) -> String {
    if v == i64::MIN {
        "INT64_MIN".to_string()
    } else {
        format!("((int64_t){v}LL)")
    }
}

fn format_f64(v: f64) -> String {
    if v.is_nan() {
        "(0.0 / 0.0)".to_string()
    } else if v.is_infinite() {
        if v.is_sign_positive() {
            "(1.0 / 0.0)".to_string()
        } else {
            "(-1.0 / 0.0)".to_string()
        }
    } else {
        let s = format!("{v}");
        if s.contains('.') || s.contains('e') || s.contains('E') {
            s
        } else {
            format!("{s}.0")
        }
    }
}

/// Escapa un string UTF-8 a un literal string válido en C11 usando escapes octales para bytes no ASCII.
fn c_string_lit(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for &b in s.as_bytes() {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(b as char),
            _ => {
                // Secuencia octal de exactamente 3 dígitos: nunca se fusiona con hexadecimales posteriores.
                let _ = write!(out, "\\{:03o}", b);
            }
        }
    }
    out.push('"');
    out
}

fn ffi_c_type(ty: &Type) -> &'static str {
    match ty {
        Type::Enterorl => "int64_t",
        Type::Decimarl => "double",
        Type::Booleanorl => "bool",
        Type::Textorl => "const char *",
        Type::Nadarl => "void",
        _ => "int64_t",
    }
}

fn is_c_keyword(name: &str) -> bool {
    matches!(
        name,
        "auto"
            | "break"
            | "case"
            | "char"
            | "const"
            | "continue"
            | "default"
            | "do"
            | "double"
            | "else"
            | "enum"
            | "extern"
            | "float"
            | "for"
            | "goto"
            | "if"
            | "inline"
            | "int"
            | "long"
            | "register"
            | "restrict"
            | "return"
            | "short"
            | "signed"
            | "sizeof"
            | "static"
            | "struct"
            | "switch"
            | "typedef"
            | "union"
            | "unsigned"
            | "void"
            | "volatile"
            | "while"
            | "_Alignas"
            | "_Alignof"
            | "_Atomic"
            | "_Bool"
            | "_Complex"
            | "_Generic"
            | "_Imaginary"
            | "_Noreturn"
            | "_Static_assert"
            | "_Thread_local"
    )
}

fn sanitize_ffi_param_name(name: &str, idx: usize) -> String {
    let valid_ident = !name.is_empty()
        && !name.as_bytes()[0].is_ascii_digit()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if valid_ident && !is_c_keyword(name) && name != "__res" && !name.starts_with("cqt_") {
        name.to_string()
    } else {
        format!("cqt_ffi_arg_{idx}")
    }
}

fn ffi_param_list(params: &[Param]) -> String {
    if params.is_empty() {
        return "void".to_string();
    }
    params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let ty = ffi_c_type(&p.ty.ty);
            let name = sanitize_ffi_param_name(&p.name, i);
            if ty.ends_with('*') {
                format!("{ty}{name}")
            } else {
                format!("{ty} {name}")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn normalize_header_guard(guard_name: &str) -> String {
    let mut out: String = guard_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.as_bytes()[0].is_ascii_digit() {
        out.insert_str(0, "CQT_");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer;
    use crate::parser;
    use crate::sema;

    fn compile(src: &str) -> String {
        let tokens = lexer::tokenize(src).expect("tokenize");
        let prog = parser::parse(&tokens).expect("parse");
        let ti = sema::check(&prog).expect("sema");
        generate_c(&prog, &ti, "test.cqt")
    }

    #[test]
    fn avoids_c_keyword_collisions_and_uses_strict_c11() {
        let src = r#"
pecador printf(auto: enterorl) -> enterorl {
    fistro double = auto + 1;
    taluegolucas double;
}

pecador principal() -> nadarl {
    fistro exit = printf(41);
    jarl(exit);
}
"#;
        let c = compile(src);
        assert!(c.contains("static int64_t cqt_fn_printf(int64_t cqt_v_auto);"));
        assert!(c.contains("static int64_t cqt_fn_printf(int64_t cqt_v_auto) {"));
        assert!(c.contains("static void cqt_fn_principal(void);"));
        assert!(c.contains("static void cqt_fn_principal(void) {"));
        assert!(c.contains("int64_t cqt_v_double ="));
        assert!(c.contains("cqt_fn_principal();"));
        assert!(c.contains("return 0;"));
        assert!(!c.contains("({"), "no debe emitir statement expressions GNU");
    }

    #[test]
    fn emits_try_pop_before_return_and_loop_control_inside_try() {
        let src = r#"
pecador f(x: enterorl) -> enterorl {
    kandemor (x > 0) {
        alataquerl {
            tedacuen (x == 1) {
                taluegolucas 99;
            }
            tedacuen (x == 2) {
                quietorl;
            }
            siguejarl;
        } cuidadorl (err) {
            jarl(err);
        }
    }
    taluegolucas 0;
}

pecador principal() -> enterorl {
    taluegolucas f(1);
}
"#;
        let c = compile(src);
        let compact: Vec<&str> = c.lines().map(str::trim).collect();
        // return 99 debe hacer cqt_try_pop() antes de return
        assert!(compact.windows(2).any(|w| w[0] == "cqt_try_pop();" && w[1].starts_with("return cqt_tmp_")));
        // break y continue dentro de try en un bucle externo deben hacer cqt_try_pop()
        assert!(compact.windows(2).any(|w| w[0] == "cqt_try_pop();" && w[1] == "break;"));
        assert!(compact.windows(2).any(|w| w[0] == "cqt_try_pop();" && w[1] == "continue;"));
    }

    #[test]
    fn escapes_utf8_without_hex_merging() {
        let lit = c_string_lit("áa\n\"\\");
        assert_eq!(lit, "\"\\303\\241a\\n\\\"\\\\\"");
    }

    #[test]
    fn emits_list_helpers_and_empty_list() {
        let src = r#"
pecador principal() -> enterorl {
    fistro vacia: [textorl] = [];
    fistro nums: [enterorl] = [1, 2, 3];
    fistro decs: [decimarl] = [1.5];
    fistro flags: [booleanorl] = [sirl];
    fistro matriz: [[enterorl]] = [[1, 2], [3]];
    empujarl(nums, 4);
    empujarl(matriz, [4]);
    fistro x = sacarl(nums);
    fistro fila = sacarl(matriz);
    nums[0] = x;
    matriz[0] = fila;
    jarl(largorl(vacia) + nums[0] + largorl(decs) + largorl(flags) + largorl(matriz) + matriz[0][0]);
    taluegolucas 0;
}
"#;
        let c = compile(src);
        assert!(c.contains("CqtListStr* cqt_v_vacia = cqt_list_str_new(4);"));
        assert!(c.contains("CqtListI64* cqt_v_nums = cqt_make_list_i64_3("));
        assert!(c.contains("CqtListF64* cqt_v_decs = cqt_make_list_f64_1("));
        assert!(c.contains("CqtListBool* cqt_v_flags = cqt_make_list_bool_1("));
        assert!(c.contains("CqtList* cqt_v_matriz = cqt_make_list_list_i64_2("));
        assert!(c.contains("cqt_list_i64_push(cqt_v_nums,"));
        assert!(c.contains("cqt_list_i64_pop(cqt_v_nums,"));
        assert!(c.contains("(*cqt_list_i64_at(cqt_v_nums,"));
        assert!(c.contains("cqt_list_str_len(cqt_v_vacia)"));
        assert!(c.contains("cqt_list_f64_len(cqt_v_decs)"));
        assert!(c.contains("cqt_list_bool_len(cqt_v_flags)"));
        assert!(c.contains("cqt_list_len(cqt_v_matriz)"));
        assert!(c.contains("cqt_list_new(sizeof(CqtListI64*), 4)"));
        assert!(c.contains("cqt_push_list_i64("));
        assert!(c.contains("cqt_pop_list_i64("));
        assert!(c.contains("(*(CqtListI64**)cqt_list_at(cqt_v_matriz,"));
        assert!(!c.contains("cqt_push_i64("));
        assert!(!c.contains("cqt_pop_i64("));
        assert!(!c.contains("({"));
    }

    #[test]
    fn emits_fn_arenas_only_when_needed_and_keeps_returned_str() {
        let src = r#"
pecador fib(n: enterorl) -> enterorl {
    tedacuen (n <= 1) {
        taluegolucas n;
    }
    taluegolucas fib(n - 1) + fib(n - 2);
}

pecador saludar(n: enterorl) -> textorl {
    fistro msg = "hola " + a_textorl(n);
    taluegolucas msg;
}

pecador medir(n: enterorl) -> enterorl {
    fistro s = "item=" + a_textorl(n);
    taluegolucas largorl(s);
}

pecador principal() -> nadarl {
    jarl(fib(10));
    jarl(saludar(5));
    jarl(medir(7));
}
"#;
        let c = compile(src);

        let fib_start = c.find("static int64_t cqt_fn_fib(int64_t cqt_v_n) {").unwrap();
        let fib_end = c[fib_start..].find("\n}\n").unwrap() + fib_start;
        let fib_body = &c[fib_start..fib_end];
        assert!(!fib_body.contains("cqt_arena_mark"));
        assert!(!fib_body.contains("cqt_arena_reset"));
        assert!(!fib_body.contains("__cqt_ret"));

        let sal_start = c.find("static CqtStr cqt_fn_saludar(int64_t cqt_v_n) {").unwrap();
        let sal_end = c[sal_start..].find("\n}\n").unwrap() + sal_start;
        let sal_body = &c[sal_start..sal_end];
        assert!(sal_body.contains("CqtArenaMark __cqt_fn_mark = cqt_arena_mark();"));
        assert!(sal_body.contains("CqtStr __cqt_ret = cqt_v_msg;"));
        assert!(sal_body.contains("__cqt_ret = cqt_arena_reset_keep_str(__cqt_fn_mark, __cqt_ret);"));
        assert!(sal_body.contains("return __cqt_ret;"));

        let med_start = c.find("static int64_t cqt_fn_medir(int64_t cqt_v_n) {").unwrap();
        let med_end = c[med_start..].find("\n}\n").unwrap() + med_start;
        let med_body = &c[med_start..med_end];
        assert!(med_body.contains("CqtArenaMark __cqt_fn_mark = cqt_arena_mark();"));
        assert!(med_body.contains("int64_t __cqt_ret = cqt_str_len(cqt_v_s);"));
        assert!(med_body.contains("cqt_arena_reset(__cqt_fn_mark);"));
        assert!(!med_body.contains("cqt_arena_reset_keep_str"));

        let main_start = c.find("static void cqt_fn_principal(void) {").unwrap();
        let main_end = c[main_start..].find("\n}\n").unwrap() + main_start;
        let main_body = &c[main_start..main_end];
        assert!(main_body.contains("CqtArenaMark __cqt_fn_mark = cqt_arena_mark();"));
        assert!(main_body.trim_end().ends_with("cqt_arena_reset(__cqt_fn_mark);"));
    }

    #[test]
    fn emits_loop_scratch_arena_and_heap_dups_list_str_assign() {
        let src = r#"
pecador bucle_local() -> nadarl {
    fistro i = 0;
    fistro lista: [textorl] = ["ini"];
    kandemor (i < 5) {
        fistro tmp = "v=" + a_textorl(i);
        lista[0] = tmp;
        tedacuen (i == 2) {
            i = i + 1;
            siguejarl;
        }
        tedacuen (i == 4) {
            quietorl;
        }
        i = i + 1;
    }
}

pecador bucle_acumula() -> textorl {
    fistro acum = "";
    fistro i = 0;
    kandemor (i < 3) {
        acum = acum + "x";
        i = i + 1;
    }
    taluegolucas acum;
}

pecador principal() -> nadarl {
    bucle_local();
    jarl(bucle_acumula());
}
"#;
        let c = compile(src);

        let local_start = c.find("static void cqt_fn_bucle_local(void) {").unwrap();
        let local_end = c[local_start..].find("\n}\n").unwrap() + local_start;
        let local_body = &c[local_start..local_end];
        assert!(local_body.contains("CqtArenaMark __cqt_loop_mark_0 = cqt_arena_mark();"));
        assert!(local_body.contains("cqt_str_heap_dup(cqt_v_tmp)"));
        let compact: Vec<&str> = local_body.lines().map(str::trim).collect();
        assert!(compact
            .windows(2)
            .any(|w| w[0] == "cqt_arena_reset(__cqt_loop_mark_0);" && w[1] == "continue;"));
        assert!(compact
            .windows(2)
            .any(|w| w[0] == "cqt_arena_reset(__cqt_loop_mark_0);" && w[1] == "break;"));

        let acum_start = c.find("static CqtStr cqt_fn_bucle_acumula(void) {").unwrap();
        let acum_end = c[acum_start..].find("\n}\n").unwrap() + acum_start;
        let acum_body = &c[acum_start..acum_end];
        assert!(acum_body.contains("CqtArenaMark __cqt_fn_mark = cqt_arena_mark();"));
        assert!(!acum_body.contains("__cqt_loop_mark_"));
        assert!(acum_body.contains("__cqt_ret = cqt_arena_reset_keep_str(__cqt_fn_mark, __cqt_ret);"));
    }

    #[test]
    fn emits_stdlib_builtins_and_main_args() {
        let src = r#"
pecador texto_arena() -> textorl {
    fistro s = recortarl(" hola ");
    taluegolucas granderl(s);
}

pecador principal() -> enterorl {
    fistro ruta = "datos.txt";
    escribir_ficherorl(ruta, "uno");
    anadir_ficherorl(ruta, "dos");
    fistro ex = existe_ficherorl(ruta);
    fistro leido = leer_ficherorl(ruta);
    borrar_ficherorl(ruta);

    fistro args = traepacarl();
    fistro env = entornorl("PATH");
    fistro t = tiempo_ms();
    acostarl(1);

    fistro partes = partirl(leido, ",");
    fistro ok = tienerl(leido, "uno");
    fistro r = reemplazarl(leido, "uno", "dos");
    fistro tr = recortarl(r);
    fistro up = granderl(tr);
    fistro lo = chicorl(up);

    jarl(ex);
    jarl(args);
    jarl(env);
    jarl(t);
    jarl(partes);
    jarl(ok);
    jarl(lo);
    jarl(texto_arena());
    taluegolucas 0;
}
"#;
        let c = compile(src);
        assert!(c.contains("int main(int argc, char **argv) {"));
        assert!(c.contains("cqt_rt_init_args(argc, argv);"));
        assert!(c.contains("cqt_file_write(cqt_v_ruta,"));
        assert!(c.contains("cqt_file_append(cqt_v_ruta,"));
        assert!(c.contains("cqt_file_exists(cqt_v_ruta)"));
        assert!(c.contains("cqt_file_read(cqt_v_ruta, \"test.cqt\","));
        assert!(c.contains("cqt_file_delete(cqt_v_ruta, \"test.cqt\","));
        assert!(c.contains("cqt_args_list()"));
        assert!(c.contains("cqt_env_get("));
        assert!(c.contains("cqt_time_ms()"));
        assert!(c.contains("cqt_sleep_ms(((int64_t)1LL))"));
        assert!(c.contains("cqt_print_bool(cqt_v_ex)"));
        assert!(c.contains("cqt_print_list_str(cqt_v_args)"));
        assert!(c.contains("cqt_print_str(cqt_v_env)"));
        assert!(c.contains("cqt_print_i64(cqt_v_t)"));
        assert!(c.contains("cqt_print_list_str(cqt_v_partes)"));
        assert!(c.contains("cqt_print_bool(cqt_v_ok)"));
        assert!(c.contains("cqt_print_str(cqt_v_lo)"));
        assert!(c.contains("cqt_print_str(cqt_fn_texto_arena())"));
        assert!(c.contains("cqt_str_split(cqt_v_leido,"));
        assert!(c.contains("cqt_str_contains(cqt_v_leido,"));
        assert!(c.contains("cqt_str_replace(cqt_v_leido,"));
        assert!(c.contains("cqt_str_trim("));
        assert!(c.contains("cqt_str_upper("));
        assert!(c.contains("cqt_str_lower("));

        let ta_start = c.find("static CqtStr cqt_fn_texto_arena(void) {").unwrap();
        let ta_end = c[ta_start..].find("\n}\n").unwrap() + ta_start;
        let ta_body = &c[ta_start..ta_end];
        assert!(ta_body.contains("CqtArenaMark __cqt_fn_mark = cqt_arena_mark();"));
        assert!(ta_body.contains("cqt_arena_reset_keep_str(__cqt_fn_mark, __cqt_ret);"));
    }

    #[test]
    fn emits_classes_inheritance_constructors_and_polymorphism() {
        use crate::ast::{ConstructorDecl, FieldDecl, MethodDecl, Param, TypeExpr};
        use crate::sema::ClassInfo;

        let sp = Span::default();
        let ty_expr = |ty: Type| TypeExpr { ty, span: sp };
        let expr = |kind: ExprKind| Expr { kind, span: sp };
        let stmt = |kind: StmtKind| Stmt { kind, span: sp };
        let block = |stmts: Vec<Stmt>| Block { stmts, span: sp };

        // condemor Animal {
        //     nombre: textorl;
        //     parirl(nombre: textorl) {
        //         yorl.nombre = nombre;
        //     }
        //     hablar() -> textorl {
        //         taluegolucas yorl.nombre + ": ...";
        //     }
        // }
        let animal_decl = ClassDecl {
            name: "Animal".to_string(),
            name_span: sp,
            parent: None,
            fields: vec![FieldDecl {
                name: "nombre".to_string(),
                ty: ty_expr(Type::Textorl),
                span: sp,
            }],
            constructor: Some(ConstructorDecl {
                params: vec![Param {
                    name: "nombre".to_string(),
                    ty: ty_expr(Type::Textorl),
                    span: sp,
                }],
                body: block(vec![stmt(StmtKind::Assign {
                    target: AssignTarget::Field {
                        object: expr(ExprKind::SelfRef),
                        field: "nombre".to_string(),
                        span: sp,
                    },
                    value: expr(ExprKind::Ident("nombre".to_string())),
                })]),
                span: sp,
            }),
            methods: vec![MethodDecl {
                name: "hablar".to_string(),
                name_span: sp,
                params: vec![],
                return_type: ty_expr(Type::Textorl),
                body: block(vec![stmt(StmtKind::Return(Some(expr(ExprKind::Binary {
                    op: BinOp::Add,
                    left: Box::new(expr(ExprKind::FieldAccess {
                        object: Box::new(expr(ExprKind::SelfRef)),
                        field: "nombre".to_string(),
                        field_span: sp,
                    })),
                    right: Box::new(expr(ExprKind::StringLit(": ...".to_string()))),
                }))))]),
                span: sp,
            }],
            span: sp,
        };

        // condemor Perro paparl Animal {
        //     edad: enterorl;
        //     parirl(nombre: textorl, edad: enterorl) {
        //         paparl.parirl("Perro " + nombre);
        //         yorl.edad = edad;
        //     }
        //     hablar() -> textorl {
        //         taluegolucas paparl.hablar() + " guau";
        //     }
        // }
        let perro_decl = ClassDecl {
            name: "Perro".to_string(),
            name_span: sp,
            parent: Some(("Animal".to_string(), sp)),
            fields: vec![FieldDecl {
                name: "edad".to_string(),
                ty: ty_expr(Type::Enterorl),
                span: sp,
            }],
            constructor: Some(ConstructorDecl {
                params: vec![
                    Param {
                        name: "nombre".to_string(),
                        ty: ty_expr(Type::Textorl),
                        span: sp,
                    },
                    Param {
                        name: "edad".to_string(),
                        ty: ty_expr(Type::Enterorl),
                        span: sp,
                    },
                ],
                body: block(vec![
                    stmt(StmtKind::Expr(expr(ExprKind::MethodCall {
                        object: Box::new(expr(ExprKind::SuperRef)),
                        method: "parirl".to_string(),
                        method_span: sp,
                        args: vec![expr(ExprKind::Binary {
                            op: BinOp::Add,
                            left: Box::new(expr(ExprKind::StringLit("Perro ".to_string()))),
                            right: Box::new(expr(ExprKind::Ident("nombre".to_string()))),
                        })],
                    }))),
                    stmt(StmtKind::Assign {
                        target: AssignTarget::Field {
                            object: expr(ExprKind::SelfRef),
                            field: "edad".to_string(),
                            span: sp,
                        },
                        value: expr(ExprKind::Ident("edad".to_string())),
                    }),
                ]),
                span: sp,
            }),
            methods: vec![MethodDecl {
                name: "hablar".to_string(),
                name_span: sp,
                params: vec![],
                return_type: ty_expr(Type::Textorl),
                body: block(vec![stmt(StmtKind::Return(Some(expr(ExprKind::Binary {
                    op: BinOp::Add,
                    left: Box::new(expr(ExprKind::MethodCall {
                        object: Box::new(expr(ExprKind::SuperRef)),
                        method: "hablar".to_string(),
                        method_span: sp,
                        args: vec![],
                    })),
                    right: Box::new(expr(ExprKind::StringLit(" guau".to_string()))),
                }))))]),
                span: sp,
            }],
            span: sp,
        };

        // condemor Cachorro paparl Perro { ... } (hereda hablar de Perro)
        let cachorro_decl = ClassDecl {
            name: "Cachorro".to_string(),
            name_span: sp,
            parent: Some(("Perro".to_string(), sp)),
            fields: vec![],
            constructor: None,
            methods: vec![],
            span: sp,
        };

        let principal_fn = FuncDecl {
            is_exported: false,
            name: "principal".to_string(),
            name_span: sp,
            params: vec![],
            return_type: ty_expr(Type::Enterorl),
            body: block(vec![
                stmt(StmtKind::VarDecl {
                    name: "a".to_string(),
                    is_const: false,
                    ty: Some(ty_expr(Type::Class("Animal".to_string()))),
                    init: expr(ExprKind::Call {
                        callee: "Perro".to_string(),
                        callee_span: sp,
                        args: vec![
                            expr(ExprKind::StringLit("Rex".to_string())),
                            expr(ExprKind::IntLit(3)),
                        ],
                    }),
                }),
                stmt(StmtKind::VarDecl {
                    name: "manada".to_string(),
                    is_const: false,
                    ty: Some(ty_expr(Type::Lista(Box::new(Type::Class("Animal".to_string()))))),
                    init: expr(ExprKind::ListLit(vec![expr(ExprKind::Ident("a".to_string()))])),
                }),
                stmt(StmtKind::Expr(expr(ExprKind::Call {
                    callee: "jarl".to_string(),
                    callee_span: sp,
                    args: vec![expr(ExprKind::MethodCall {
                        object: Box::new(expr(ExprKind::Ident("a".to_string()))),
                        method: "hablar".to_string(),
                        method_span: sp,
                        args: vec![],
                    })],
                }))),
                stmt(StmtKind::Expr(expr(ExprKind::Call {
                    callee: "jarl".to_string(),
                    callee_span: sp,
                    args: vec![expr(ExprKind::MethodCall {
                        object: Box::new(expr(ExprKind::Index {
                            object: Box::new(expr(ExprKind::Ident("manada".to_string()))),
                            index: Box::new(expr(ExprKind::IntLit(0))),
                        })),
                        method: "hablar".to_string(),
                        method_span: sp,
                        args: vec![],
                    })],
                }))),
                stmt(StmtKind::Return(Some(expr(ExprKind::IntLit(0))))),
            ]),
            span: sp,
        };

        // Declaramos Cachorro y Perro antes que Animal para probar el orden topológico.
        let program = Program {
            imports: vec![],
            externs: vec![],
            classes: vec![cachorro_decl, perro_decl, animal_decl],
            functions: vec![principal_fn],
        };

        let mut type_info = TypeInfo::default();
        let mut animal_methods = HashMap::new();
        animal_methods.insert(
            "hablar".to_string(),
            (vec![], Type::Textorl, "Animal".to_string()),
        );
        type_info.classes.insert(
            "Animal".to_string(),
            ClassInfo {
                name: "Animal".to_string(),
                parent: None,
                all_fields: vec![("nombre".to_string(), Type::Textorl)],
                constructor_params: vec![Type::Textorl],
                methods: animal_methods,
            },
        );

        let mut perro_methods = HashMap::new();
        perro_methods.insert(
            "hablar".to_string(),
            (vec![], Type::Textorl, "Perro".to_string()),
        );
        type_info.classes.insert(
            "Perro".to_string(),
            ClassInfo {
                name: "Perro".to_string(),
                parent: Some("Animal".to_string()),
                all_fields: vec![
                    ("nombre".to_string(), Type::Textorl),
                    ("edad".to_string(), Type::Enterorl),
                ],
                constructor_params: vec![Type::Textorl, Type::Enterorl],
                methods: perro_methods.clone(),
            },
        );

        type_info.classes.insert(
            "Cachorro".to_string(),
            ClassInfo {
                name: "Cachorro".to_string(),
                parent: Some("Perro".to_string()),
                all_fields: vec![
                    ("nombre".to_string(), Type::Textorl),
                    ("edad".to_string(), Type::Enterorl),
                ],
                constructor_params: vec![],
                methods: perro_methods,
            },
        );

        let c = generate_c(&program, &type_info, "test.cqt");

        assert!(c.contains("#include <stdlib.h>"));
        assert!(c.contains("typedef struct CqtCls_Animal CqtCls_Animal;"));
        assert!(c.contains("typedef struct CqtCls_Perro CqtCls_Perro;"));
        assert!(c.contains("typedef struct CqtCls_Cachorro CqtCls_Cachorro;"));

        let animal_struct_pos = c.find("struct CqtCls_Animal {").unwrap();
        let perro_struct_pos = c.find("struct CqtCls_Perro {").unwrap();
        let cachorro_struct_pos = c.find("struct CqtCls_Cachorro {").unwrap();
        assert!(animal_struct_pos < perro_struct_pos);
        assert!(perro_struct_pos < cachorro_struct_pos);

        assert!(c.contains(
            "struct CqtCls_Perro {\n    int32_t _cqt_tid;\n    CqtStr cqt_f_nombre;\n    int64_t cqt_f_edad;\n};"
        ));
        assert!(c.contains("(CqtCls_Perro*)cqt_arena_alloc_zeroed(sizeof(CqtCls_Perro))"));
        assert!(c.contains("self->_cqt_tid = 2;"));
        assert!(c.contains("(cqt_v_yorl)->cqt_f_nombre = cqt_str_heap_dup(cqt_v_nombre);"));
        assert!(c.contains("cqt_ctor_Animal((CqtCls_Animal*)cqt_v_yorl, cqt_str_concat("));
        assert!(c.contains("cqt_impl_Animal_hablar((CqtCls_Animal*)cqt_v_yorl)"));

        // Despachador polimórfico en Animal debe cubrir Perro (tid=2) y Cachorro (tid=3)
        let disp_start = c
            .find("static CqtStr cqt_disp_Animal_hablar(CqtCls_Animal *self) {")
            .unwrap();
        let disp_end = c[disp_start..].find("\n}\n").unwrap() + disp_start;
        let disp_body = &c[disp_start..disp_end];
        assert!(disp_body.contains("if (self->_cqt_tid == 2) { return cqt_impl_Perro_hablar((CqtCls_Perro*)self); }"));
        assert!(disp_body.contains("if (self->_cqt_tid == 3) { return cqt_impl_Perro_hablar((CqtCls_Perro*)self); }"));
        assert!(disp_body.contains("return cqt_impl_Animal_hablar((CqtCls_Animal*)self);"));

        // Arena en constructor de Perro y método hablar de Perro
        let ctor_p_start = c
            .find("static void cqt_ctor_Perro(CqtCls_Perro *cqt_v_yorl, CqtStr cqt_v_nombre, int64_t cqt_v_edad) {")
            .unwrap();
        let ctor_p_end = c[ctor_p_start..].find("\n}\n").unwrap() + ctor_p_start;
        let ctor_p_body = &c[ctor_p_start..ctor_p_end];
        assert!(ctor_p_body.contains("CqtArenaMark __cqt_fn_mark = cqt_arena_mark();"));
        assert!(ctor_p_body.contains("cqt_arena_reset(__cqt_fn_mark);"));

        let impl_p_start = c
            .find("static CqtStr cqt_impl_Perro_hablar(CqtCls_Perro *cqt_v_yorl) {")
            .unwrap();
        let impl_p_end = c[impl_p_start..].find("\n}\n").unwrap() + impl_p_start;
        let impl_p_body = &c[impl_p_start..impl_p_end];
        assert!(impl_p_body.contains("CqtArenaMark __cqt_fn_mark = cqt_arena_mark();"));
        assert!(impl_p_body.contains("cqt_arena_reset_keep_str(__cqt_fn_mark, __cqt_ret);"));

        // Cast de subtipado y lista genérica de clases [Animal]
        assert!(c.contains("CqtCls_Animal* cqt_v_a = ((CqtCls_Animal*)(cqt_new_Perro("));
        assert!(c.contains("CqtList* cqt_v_manada = cqt_make_list_cls_Animal_1(cqt_v_a);"));
        assert!(c.contains("cqt_disp_Animal_hablar(cqt_v_a)"));
        assert!(c.contains("cqt_disp_Animal_hablar((*(CqtCls_Animal**)cqt_list_at(cqt_v_manada,"));
        assert!(!c.contains("({"));
    }

    #[test]
    fn emits_map_c11_helpers_indexing_assignment_and_builtins() {
        use crate::ast::{ConstructorDecl, TypeExpr};
        use crate::sema::ClassInfo;

        let sp = Span::default();
        let mut s_id = 0usize;
        let mut next_sp = || {
            s_id += 1;
            Span::new(s_id * 10, s_id * 10 + 5, 1, s_id)
        };
        let ty_expr = |ty: Type| TypeExpr { ty, span: sp };

        let mut type_info = TypeInfo::default();
        type_info.classes.insert(
            "Animal".to_string(),
            ClassInfo {
                name: "Animal".to_string(),
                parent: None,
                all_fields: vec![],
                constructor_params: vec![],
                methods: HashMap::new(),
            },
        );
        type_info.classes.insert(
            "Perro".to_string(),
            ClassInfo {
                name: "Perro".to_string(),
                parent: Some("Animal".to_string()),
                all_fields: vec![],
                constructor_params: vec![],
                methods: HashMap::new(),
            },
        );

        let animal_cls = ClassDecl {
            name: "Animal".to_string(),
            name_span: sp,
            parent: None,
            fields: vec![],
            constructor: Some(ConstructorDecl {
                params: vec![],
                body: Block { stmts: vec![], span: sp },
                span: sp,
            }),
            methods: vec![],
            span: sp,
        };
        let perro_cls = ClassDecl {
            name: "Perro".to_string(),
            name_span: sp,
            parent: Some(("Animal".to_string(), sp)),
            fields: vec![],
            constructor: Some(ConstructorDecl {
                params: vec![],
                body: Block { stmts: vec![], span: sp },
                span: sp,
            }),
            methods: vec![],
            span: sp,
        };

        let vacio_expr = Expr {
            kind: ExprKind::MapLit(vec![]),
            span: next_sp(),
        };
        let vacio_ty = Type::Map(Box::new(Type::Textorl), Box::new(Type::Enterorl));
        type_info
            .expr_types
            .insert((vacio_expr.span.start, vacio_expr.span.end), vacio_ty.clone());

        let edades_expr = Expr {
            kind: ExprKind::MapLit(vec![
                (
                    Expr {
                        kind: ExprKind::StringLit("ana".to_string()),
                        span: next_sp(),
                    },
                    Expr {
                        kind: ExprKind::IntLit(30),
                        span: next_sp(),
                    },
                ),
                (
                    Expr {
                        kind: ExprKind::StringLit("luis".to_string()),
                        span: next_sp(),
                    },
                    Expr {
                        kind: ExprKind::IntLit(25),
                        span: next_sp(),
                    },
                ),
            ]),
            span: next_sp(),
        };
        type_info
            .expr_types
            .insert((edades_expr.span.start, edades_expr.span.end), vacio_ty.clone());

        let perro_call = Expr {
            kind: ExprKind::Call {
                callee: "Perro".to_string(),
                callee_span: sp,
                args: vec![],
            },
            span: next_sp(),
        };
        type_info.expr_types.insert(
            (perro_call.span.start, perro_call.span.end),
            Type::Class("Perro".to_string()),
        );

        let zoo_expr = Expr {
            kind: ExprKind::MapLit(vec![]),
            span: next_sp(),
        };
        let zoo_ty = Type::Map(
            Box::new(Type::Enterorl),
            Box::new(Type::Class("Animal".to_string())),
        );
        type_info
            .expr_types
            .insert((zoo_expr.span.start, zoo_expr.span.end), zoo_ty.clone());

        let zoo_ident = Expr {
            kind: ExprKind::Ident("zoo".to_string()),
            span: next_sp(),
        };
        type_info
            .expr_types
            .insert((zoo_ident.span.start, zoo_ident.span.end), zoo_ty.clone());

        let edades_ident = || Expr {
            kind: ExprKind::Ident("edades".to_string()),
            span: sp,
        };

        let principal_fn = FuncDecl {
            is_exported: false,
            name: "principal".to_string(),
            name_span: sp,
            params: vec![],
            return_type: ty_expr(Type::Enterorl),
            body: Block {
                stmts: vec![
                    Stmt {
                        kind: StmtKind::VarDecl {
                            name: "vacio".to_string(),
                            is_const: false,
                            ty: Some(ty_expr(vacio_ty.clone())),
                            init: vacio_expr,
                        },
                        span: next_sp(),
                    },
                    Stmt {
                        kind: StmtKind::VarDecl {
                            name: "edades".to_string(),
                            is_const: false,
                            ty: Some(ty_expr(vacio_ty.clone())),
                            init: edades_expr,
                        },
                        span: next_sp(),
                    },
                    Stmt {
                        kind: StmtKind::Assign {
                            target: AssignTarget::Index {
                                object: edades_ident(),
                                index: Expr {
                                    kind: ExprKind::StringLit("eva".to_string()),
                                    span: next_sp(),
                                },
                                span: next_sp(),
                            },
                            value: Expr {
                                kind: ExprKind::IntLit(40),
                                span: next_sp(),
                            },
                        },
                        span: next_sp(),
                    },
                    Stmt {
                        kind: StmtKind::VarDecl {
                            name: "edad_ana".to_string(),
                            is_const: false,
                            ty: None,
                            init: Expr {
                                kind: ExprKind::Index {
                                    object: Box::new(edades_ident()),
                                    index: Box::new(Expr {
                                        kind: ExprKind::StringLit("ana".to_string()),
                                        span: next_sp(),
                                    }),
                                },
                                span: next_sp(),
                            },
                        },
                        span: next_sp(),
                    },
                    Stmt {
                        kind: StmtKind::VarDecl {
                            name: "esta".to_string(),
                            is_const: false,
                            ty: None,
                            init: Expr {
                                kind: ExprKind::Call {
                                    callee: "tiene".to_string(),
                                    callee_span: sp,
                                    args: vec![
                                        edades_ident(),
                                        Expr {
                                            kind: ExprKind::StringLit("ana".to_string()),
                                            span: next_sp(),
                                        },
                                    ],
                                },
                                span: next_sp(),
                            },
                        },
                        span: next_sp(),
                            },
                    Stmt {
                        kind: StmtKind::Expr(Expr {
                            kind: ExprKind::Call {
                                callee: "quitarl".to_string(),
                                callee_span: sp,
                                args: vec![
                                    edades_ident(),
                                    Expr {
                                        kind: ExprKind::StringLit("luis".to_string()),
                                        span: next_sp(),
                                    },
                                ],
                            },
                            span: next_sp(),
                        }),
                        span: next_sp(),
                    },
                    Stmt {
                        kind: StmtKind::VarDecl {
                            name: "ks".to_string(),
                            is_const: false,
                            ty: None,
                            init: Expr {
                                kind: ExprKind::Call {
                                    callee: "claves".to_string(),
                                    callee_span: sp,
                                    args: vec![edades_ident()],
                                },
                                span: next_sp(),
                            },
                        },
                        span: next_sp(),
                    },
                    Stmt {
                        kind: StmtKind::VarDecl {
                            name: "tam".to_string(),
                            is_const: false,
                            ty: None,
                            init: Expr {
                                kind: ExprKind::Call {
                                    callee: "largorl".to_string(),
                                    callee_span: sp,
                                    args: vec![edades_ident()],
                                },
                                span: next_sp(),
                            },
                        },
                        span: next_sp(),
                    },
                    Stmt {
                        kind: StmtKind::VarDecl {
                            name: "zoo".to_string(),
                            is_const: false,
                            ty: Some(ty_expr(zoo_ty)),
                            init: zoo_expr,
                        },
                        span: next_sp(),
                    },
                    Stmt {
                        kind: StmtKind::Assign {
                            target: AssignTarget::Index {
                                object: zoo_ident,
                                index: Expr {
                                    kind: ExprKind::IntLit(1),
                                    span: next_sp(),
                                },
                                span: next_sp(),
                            },
                            value: perro_call,
                        },
                        span: next_sp(),
                    },
                    Stmt {
                        kind: StmtKind::Return(Some(Expr {
                            kind: ExprKind::Ident("tam".to_string()),
                            span: next_sp(),
                        })),
                        span: next_sp(),
                    },
                ],
                span: sp,
            },
            span: sp,
        };

        let program = Program {
            imports: vec![],
            externs: vec![],
            classes: vec![animal_cls, perro_cls],
            functions: vec![principal_fn],
        };

        let c = generate_c(&program, &type_info, "test.cqt");

        assert_eq!(type_tag(&vacio_ty), "map_str_i64");
        assert!(c.contains("CqtMap* cqt_v_vacio = cqt_map_new(CQT_MAP_KEY_STR, sizeof(int64_t), false);"));
        assert!(c.contains("static CqtMap *cqt_make_map_str_i64_2(CqtStr k0, int64_t v0, CqtStr k1, int64_t v1) {"));
        assert!(c.contains("cqt_map_set_str(map, k0, &v0);"));
        assert!(c.contains("cqt_map_set_str(map, k1, &v1);"));
        assert!(c.contains("static inline void cqt_map_put_str_i64(CqtMap *m, CqtStr k, int64_t v) {\n    cqt_map_set_str(m, k, &v);\n}"));
        assert!(c.contains("cqt_map_put_str_i64(cqt_v_edades, cqt_str_from_lit(\"eva\"), ((int64_t)40LL));"));
        assert!(c.contains("(*(int64_t*)cqt_map_get_str(cqt_v_edades, cqt_str_from_lit(\"ana\"),"));
        assert!(c.contains("cqt_map_has_str(cqt_v_edades, cqt_str_from_lit(\"ana\"))"));
        assert!(c.contains("cqt_map_del_str(cqt_v_edades, cqt_str_from_lit(\"luis\"))"));
        assert!(c.contains("CqtListStr* cqt_v_ks = cqt_map_keys_str(cqt_v_edades);"));
        assert!(c.contains("int64_t cqt_v_tam = cqt_map_len(cqt_v_edades);"));
        assert!(c.contains("CqtMap* cqt_v_zoo = cqt_map_new(CQT_MAP_KEY_I64, sizeof(CqtCls_Animal*), false);"));
        assert!(c.contains("static inline void cqt_map_put_i64_cls_Animal(CqtMap *m, int64_t k, CqtCls_Animal* v) {\n    cqt_map_set_i64(m, k, &v);\n}"));
        assert!(c.contains("cqt_map_put_i64_cls_Animal(cqt_v_zoo, ((int64_t)1LL), ((CqtCls_Animal*)(cqt_new_Perro())));"));
        assert!(!c.contains("({"), "no debe emitir statement expressions GNU");
    }

    #[test]
    fn emits_for_in_loops_with_mono_and_generic_lists_and_arena_marks() {
        use crate::ast::{ConstructorDecl, TypeExpr};
        use crate::sema::ClassInfo;

        let sp = Span::default();
        let mut s_id = 0usize;
        let mut next_sp = || {
            s_id += 1;
            Span::new(s_id * 10, s_id * 10 + 5, 1, s_id)
        };
        let ty_expr = |ty: Type| TypeExpr { ty, span: sp };

        let mut type_info = TypeInfo::default();
        type_info.classes.insert(
            "Item".to_string(),
            ClassInfo {
                name: "Item".to_string(),
                parent: None,
                all_fields: vec![],
                constructor_params: vec![],
                methods: HashMap::new(),
            },
        );
        let item_cls = ClassDecl {
            name: "Item".to_string(),
            name_span: sp,
            parent: None,
            fields: vec![],
            constructor: Some(ConstructorDecl {
                params: vec![],
                body: Block { stmts: vec![], span: sp },
                span: sp,
            }),
            methods: vec![],
            span: sp,
        };

        let nums_expr = Expr {
            kind: ExprKind::ListLit(vec![
                Expr { kind: ExprKind::IntLit(1), span: next_sp() },
                Expr { kind: ExprKind::IntLit(2), span: next_sp() },
            ]),
            span: next_sp(),
        };
        type_info.expr_types.insert(
            (nums_expr.span.start, nums_expr.span.end),
            Type::Lista(Box::new(Type::Enterorl)),
        );

        let items_expr = Expr {
            kind: ExprKind::ListLit(vec![Expr {
                kind: ExprKind::Call {
                    callee: "Item".to_string(),
                    callee_span: sp,
                    args: vec![],
                },
                span: next_sp(),
            }]),
            span: next_sp(),
        };
        type_info.expr_types.insert(
            (items_expr.span.start, items_expr.span.end),
            Type::Lista(Box::new(Type::Class("Item".to_string()))),
        );

        let principal_fn = FuncDecl {
            is_exported: false,
            name: "principal".to_string(),
            name_span: sp,
            params: vec![],
            return_type: ty_expr(Type::Enterorl),
            body: Block {
                stmts: vec![
                    Stmt {
                        kind: StmtKind::ForIn {
                            var_name: "n".to_string(),
                            var_span: sp,
                            iterable: nums_expr,
                            body: Block {
                                stmts: vec![
                                    Stmt {
                                        kind: StmtKind::VarDecl {
                                            name: "msg".to_string(),
                                            is_const: false,
                                            ty: None,
                                            init: Expr {
                                                kind: ExprKind::Call {
                                                    callee: "a_textorl".to_string(),
                                                    callee_span: sp,
                                                    args: vec![Expr {
                                                        kind: ExprKind::Ident("n".to_string()),
                                                        span: next_sp(),
                                                    }],
                                                },
                                                span: next_sp(),
                                            },
                                        },
                                        span: next_sp(),
                                    },
                                    Stmt {
                                        kind: StmtKind::If {
                                            cond: Expr {
                                                kind: ExprKind::Binary {
                                                    op: BinOp::Eq,
                                                    left: Box::new(Expr {
                                                        kind: ExprKind::Ident("n".to_string()),
                                                        span: next_sp(),
                                                    }),
                                                    right: Box::new(Expr {
                                                        kind: ExprKind::IntLit(1),
                                                        span: next_sp(),
                                                    }),
                                                },
                                                span: next_sp(),
                                            },
                                            then_block: Block {
                                                stmts: vec![Stmt {
                                                    kind: StmtKind::Continue,
                                                    span: next_sp(),
                                                }],
                                                span: sp,
                                            },
                                            else_branch: None,
                                        },
                                        span: next_sp(),
                                    },
                                    Stmt {
                                        kind: StmtKind::Expr(Expr {
                                            kind: ExprKind::Call {
                                                callee: "jarl".to_string(),
                                                callee_span: sp,
                                                args: vec![Expr {
                                                    kind: ExprKind::Ident("msg".to_string()),
                                                    span: next_sp(),
                                                }],
                                            },
                                            span: next_sp(),
                                        }),
                                        span: next_sp(),
                                    },
                                    Stmt {
                                        kind: StmtKind::Break,
                                        span: next_sp(),
                                    },
                                ],
                                span: sp,
                            },
                        },
                        span: next_sp(),
                    },
                    Stmt {
                        kind: StmtKind::ForIn {
                            var_name: "it".to_string(),
                            var_span: sp,
                            iterable: items_expr,
                            body: Block {
                                stmts: vec![],
                                span: sp,
                            },
                        },
                        span: next_sp(),
                    },
                    Stmt {
                        kind: StmtKind::Return(Some(Expr {
                            kind: ExprKind::IntLit(0),
                            span: next_sp(),
                        })),
                        span: next_sp(),
                    },
                ],
                span: sp,
            },
            span: sp,
        };

        let program = Program {
            imports: vec![],
            externs: vec![],
            classes: vec![item_cls],
            functions: vec![principal_fn],
        };

        let c = generate_c(&program, &type_info, "test.cqt");

        assert!(c.contains("CqtListI64* __cqt_iter_0 = cqt_make_list_i64_2("));
        assert!(c.contains("int64_t __cqt_len_0 = cqt_list_i64_len(__cqt_iter_0);"));
        assert!(c.contains("for (int64_t __cqt_idx_0 = 0; __cqt_idx_0 < __cqt_len_0; __cqt_idx_0++) {"));
        assert!(c.contains("CqtArenaMark __cqt_loop_mark_0 = cqt_arena_mark();"));
        assert!(c.contains("int64_t cqt_v_n = __cqt_iter_0->data[__cqt_idx_0];"));
        let compact: Vec<&str> = c.lines().map(str::trim).collect();
        assert!(compact
            .windows(2)
            .any(|w| w[0] == "cqt_arena_reset(__cqt_loop_mark_0);" && w[1] == "continue;"));
        assert!(compact
            .windows(2)
            .any(|w| w[0] == "cqt_arena_reset(__cqt_loop_mark_0);" && w[1] == "break;"));

        assert!(c.contains("CqtList* __cqt_iter_1 = cqt_make_list_cls_Item_1("));
        assert!(c.contains("int64_t __cqt_len_1 = cqt_list_len(__cqt_iter_1);"));
        assert!(c.contains("CqtCls_Item* cqt_v_it = ((CqtCls_Item**)__cqt_iter_1->data)[__cqt_idx_1];"));
    }

    #[test]
    fn emits_maparl_and_paracada_from_source() {
        let src = r#"
pecador principal() -> enterorl {
    fistro vacio: maparl[textorl, enterorl] = maparl();
    fistro edades: maparl[textorl, enterorl] = maparl("ana": 30, "luis": 25);
    edades["eva"] = 40;
    fistro total = 0;
    grijander (clave en claves(edades)) {
        tedacuen (tiene(edades, clave)) {
            total = total + edades[clave];
        }
    }
    quitarl(edades, "luis");
    jarl(largorl(vacio) + largorl(edades) + total);
    taluegolucas 0;
}
"#;
        let c = compile(src);
        assert!(c.contains("CqtMap* cqt_v_vacio = cqt_map_new(CQT_MAP_KEY_STR, sizeof(int64_t), false);"));
        assert!(c.contains("static CqtMap *cqt_make_map_str_i64_2("));
        assert!(c.contains("cqt_map_put_str_i64(cqt_v_edades, cqt_str_from_lit(\"eva\"), ((int64_t)40LL));"));
        assert!(c.contains("CqtListStr* __cqt_iter_0 = cqt_map_keys_str(cqt_v_edades);"));
        assert!(c.contains("int64_t __cqt_len_0 = cqt_list_str_len(__cqt_iter_0);"));
        assert!(c.contains("CqtStr cqt_v_clave = __cqt_iter_0->data[__cqt_idx_0];"));
        assert!(c.contains("cqt_map_has_str(cqt_v_edades, cqt_v_clave)"));
        assert!(c.contains("(*(int64_t*)cqt_map_get_str(cqt_v_edades, cqt_v_clave,"));
        assert!(c.contains("cqt_map_del_str(cqt_v_edades, cqt_str_from_lit(\"luis\"));"));
        assert!(c.contains("cqt_map_len(cqt_v_vacio)"));
        assert!(c.contains("cqt_map_len(cqt_v_edades)"));
        assert!(!c.contains("({"));
    }

    #[test]
    fn emits_externorl_ejecutarl_library_and_header() {
        let lib_src = r#"
externorl pecador fabs(x: decimarl) -> decimarl;
externorl pecador str_externa(s: textorl) -> textorl;

pecador helper_privado(v: enterorl) -> enterorl {
    taluegolucas v * 2;
}

exportarl pecador suma_doble(a: enterorl, b: enterorl) -> enterorl {
    taluegolucas helper_privado(a + b);
}

exportarl pecador saludar(nombre: textorl, auto: booleanorl) -> textorl {
    tedacuen (auto) {
        taluegolucas "Auto: " + str_externa(nombre);
    }
    taluegolucas "Hola: " + nombre;
}

exportarl pecador log_nada(msg: textorl) -> nadarl {
    jarl(msg);
}
"#;
        let tokens = lexer::tokenize(lib_src).expect("tokenize");
        let prog = parser::parse(&tokens).expect("parse");
        let ti = sema::check_library(&prog).expect("sema library");

        let c_lib = generate_c_library(&prog, &ti, "mi_lib.cqt");
        assert!(!c_lib.contains("int main("), "librería no debe emitir main");
        assert!(c_lib.contains("extern double fabs(double x);"));
        assert!(c_lib.contains("extern const char * str_externa(const char *s);"));
        assert!(c_lib.contains("cqt_str_from_lit(str_externa((cqt_v_nombre).data))"));
        assert!(c_lib.contains("static int64_t cqt_fn_helper_privado(int64_t cqt_v_v)"));
        assert!(c_lib.contains("int64_t suma_doble(int64_t a, int64_t b) {\n    cqt_rt_init();\n    return cqt_fn_suma_doble(a, b);\n}"));
        assert!(c_lib.contains("const char * saludar(const char *nombre, bool cqt_ffi_arg_1) {\n    cqt_rt_init();\n    CqtStr __res = cqt_fn_saludar(cqt_str_from_lit(nombre), cqt_ffi_arg_1);\n    return cqt_str_heap_dup(__res).data;\n}"));
        assert!(c_lib.contains("void log_nada(const char *msg) {\n    cqt_rt_init();\n    cqt_fn_log_nada(cqt_str_from_lit(msg));\n}"));

        let header = generate_c_header(&prog, "mi_lib.h");
        assert!(header.contains("#ifndef MI_LIB_H\n#define MI_LIB_H"));
        assert!(header.contains("#include <stdint.h>\n#include <stdbool.h>"));
        assert!(header.contains("#ifdef __cplusplus\nextern \"C\" {\n#endif"));
        assert!(header.contains("int64_t suma_doble(int64_t a, int64_t b);"));
        assert!(header.contains("const char * saludar(const char *nombre, bool cqt_ffi_arg_1);"));
        assert!(header.contains("void log_nada(const char *msg);"));
        assert!(!header.contains("helper_privado"));
        assert!(header.contains("#endif /* MI_LIB_H */"));

        let exec_src = r#"
externorl pecador sqrt(x: decimarl) -> decimarl;

pecador principal() -> enterorl {
    fistro r = sqrt(81.0);
    fistro rc = ejecutarl("echo hola");
    jarl(r);
    taluegolucas rc;
}
"#;
        let c_exec = compile(exec_src);
        assert!(c_exec.contains("extern double sqrt(double x);"));
        assert!(c_exec.contains("sqrt(81.0)"));
        assert!(c_exec.contains("cqt_exec_cmd(cqt_str_from_lit(\"echo hola\"))"));
        assert!(c_exec.contains("int main(int argc, char **argv)"));
    }

    #[test]
    fn emits_arena_compactor_in_loops_mutating_outer_textorl() {
        let src = r#"
pecador bucle_while() -> textorl {
    fistro a = "";
    fistro b = "ini";
    fistro i = 0;
    kandemor (i < 10) {
        i = i + 1;
        tedacuen (i == 3) {
            siguejarl;
        }
        a = a + a_textorl(i);
        b = b + "x";
    }
    taluegolucas a + b;
}

pecador bucle_paracada(items: [textorl]) -> textorl {
    fistro res = "";
    grijander (it en items) {
        res = res + it;
    }
    taluegolucas res;
}

pecador principal() -> nadarl {
    jarl(bucle_while());
    jarl(bucle_paracada(["uno", "dos"]));
}
"#;
        let c = compile(src);

        let while_start = c.find("static CqtStr cqt_fn_bucle_while(void) {").unwrap();
        let while_end = c[while_start..].find("\n}\n").unwrap() + while_start;
        let while_body = &c[while_start..while_end];
        assert!(while_body.contains("CqtArenaMark __cqt_compact_mark_0 = cqt_arena_mark();"));
        assert!(while_body.contains(
            "{ CqtStr *__cqt_live_0[] = { &cqt_v_a, &cqt_v_b }; cqt_arena_maybe_compact_strs(__cqt_compact_mark_0, __cqt_live_0, 2); }"
        ));
        assert!(!while_body.contains("__cqt_loop_mark_"));
        let compact_lines: Vec<&str> = while_body.lines().map(str::trim).collect();
        assert!(compact_lines.windows(2).any(|w| {
            w[0] == "{ CqtStr *__cqt_live_0[] = { &cqt_v_a, &cqt_v_b }; cqt_arena_maybe_compact_strs(__cqt_compact_mark_0, __cqt_live_0, 2); }"
                && w[1] == "continue;"
        }));

        let for_start = c
            .find("static CqtStr cqt_fn_bucle_paracada(CqtListStr* cqt_v_items) {")
            .unwrap();
        let for_end = c[for_start..].find("\n}\n").unwrap() + for_start;
        let for_body = &c[for_start..for_end];
        assert!(for_body.contains("CqtArenaMark __cqt_compact_mark_0 = cqt_arena_mark();"));
        assert!(for_body.contains(
            "{ CqtStr *__cqt_live_0[] = { &cqt_v_res }; cqt_arena_maybe_compact_strs(__cqt_compact_mark_0, __cqt_live_0, 1); }"
        ));
    }

    #[test]
    fn emits_auto_free_for_non_escaping_lists_and_maps_and_skips_escaping() {
        let src = r#"
pecador consumir(l: [enterorl]) -> enterorl {
    taluegolucas largorl(l);
}

pecador locales_no_escapan() -> enterorl {
    fistro xs: [enterorl] = [1, 2];
    fistro m: maparl[textorl, enterorl] = maparl("a": 10);
    empujarl(xs, 3);
    m["b"] = 20;
    fistro ks = claves(m);
    fistro total = largorl(xs) + largorl(ks) + xs[0];
    tedacuen (tiene(m, "a")) {
        total = total + m["a"];
    }
    taluegolucas total;
}

pecador lista_en_bucle(lim: enterorl) -> nadarl {
    fistro externa: [enterorl] = [9];
    fistro i = 0;
    kandemor (i < lim) {
        fistro tmp: [enterorl] = [i, i + 1];
        i = i + 1;
        tedacuen (i == 2) {
            siguejarl;
        }
        tedacuen (i == 4) {
            quietorl;
        }
        jarl(largorl(tmp) + largorl(externa));
    }
}

pecador retorna_lista() -> [enterorl] {
    fistro xs: [enterorl] = [1, 2, 3];
    empujarl(xs, 4);
    taluegolucas xs;
}

pecador retorna_mapa() -> maparl[textorl, enterorl] {
    fistro m: maparl[textorl, enterorl] = maparl("x": 1);
    m["y"] = 2;
    taluegolucas m;
}

pecador escapa_en_llamada() -> enterorl {
    fistro xs: [enterorl] = [5, 6];
    fistro matriz: [[enterorl]] = [[1]];
    empujarl(matriz, xs);
    fistro res = consumir(xs) + largorl(matriz);
    taluegolucas res;
}

pecador principal() -> enterorl {
    fistro r = locales_no_escapan() + escapa_en_llamada();
    lista_en_bucle(5);
    fistro l = retorna_lista();
    fistro mp = retorna_mapa();
    taluegolucas r + largorl(l) + largorl(mp);
}
"#;
        let c = compile(src);

        let local_start = c.find("static int64_t cqt_fn_locales_no_escapan(void) {").unwrap();
        let local_end = c[local_start..].find("\n}\n").unwrap() + local_start;
        let local_body = &c[local_start..local_end];
        let local_lines: Vec<&str> = local_body.lines().map(str::trim).collect();
        // Reverse order of declaration: ks -> m -> xs before arena reset & return
        assert!(local_lines.windows(5).any(|w| {
            w[0] == "cqt_list_str_free(cqt_v_ks);"
                && w[1] == "cqt_map_free(cqt_v_m);"
                && w[2] == "cqt_list_i64_free(cqt_v_xs);"
                && w[3] == "cqt_arena_reset(__cqt_fn_mark);"
                && w[4].starts_with("return ")
        }));
        assert_eq!(local_body.matches("cqt_list_i64_free(cqt_v_xs);").count(), 1);
        assert_eq!(local_body.matches("cqt_map_free(cqt_v_m);").count(), 1);
        assert_eq!(local_body.matches("cqt_list_str_free(cqt_v_ks);").count(), 1);

        let loop_start = c
            .find("static void cqt_fn_lista_en_bucle(int64_t cqt_v_lim) {")
            .unwrap();
        let loop_end = c[loop_start..].find("\n}\n").unwrap() + loop_start;
        let loop_body = &c[loop_start..loop_end];
        let loop_lines: Vec<&str> = loop_body.lines().map(str::trim).collect();
        assert!(loop_lines
            .windows(2)
            .any(|w| w[0] == "cqt_list_i64_free(cqt_v_tmp);" && w[1] == "continue;"));
        assert!(loop_lines
            .windows(2)
            .any(|w| w[0] == "cqt_list_i64_free(cqt_v_tmp);" && w[1] == "break;"));
        // Outer list must only be freed once at function exit, never on continue/break
        assert_eq!(loop_body.matches("cqt_list_i64_free(cqt_v_externa);").count(), 1);

        let ret_list_start = c.find("static CqtListI64* cqt_fn_retorna_lista(void) {").unwrap();
        let ret_list_end = c[ret_list_start..].find("\n}\n").unwrap() + ret_list_start;
        let ret_list_body = &c[ret_list_start..ret_list_end];
        assert!(!ret_list_body.contains("cqt_list_i64_free"));

        let ret_map_start = c.find("static CqtMap* cqt_fn_retorna_mapa(void) {").unwrap();
        let ret_map_end = c[ret_map_start..].find("\n}\n").unwrap() + ret_map_start;
        let ret_map_body = &c[ret_map_start..ret_map_end];
        assert!(!ret_map_body.contains("cqt_map_free"));

        let esc_start = c.find("static int64_t cqt_fn_escapa_en_llamada(void) {").unwrap();
        let esc_end = c[esc_start..].find("\n}\n").unwrap() + esc_start;
        let esc_body = &c[esc_start..esc_end];
        assert!(!esc_body.contains("cqt_list_i64_free(cqt_v_xs)"));
        assert!(esc_body.contains("cqt_list_free(cqt_v_matriz);"));
    }

    #[test]
    fn emits_object_arenas_for_classes_and_safe_loop_scratch_reset() {
        let src = r#"
condemor Nodo {
    val: enterorl;
    hijos: [Nodo];

    parirl(yorl, v: enterorl, hs: [Nodo]) {
        yorl.val = v;
        yorl.hijos = hs;
    }
}

condemor Contenedor {
    etiqueta: textorl;
    hijo: Nodo;

    parirl(yorl, n: enterorl) {
        yorl.etiqueta = "nodo-" + a_textorl(n);
        yorl.hijo = Nodo(n, []);
    }
}

pecador crear_arbol(d: enterorl) -> Nodo {
    tedacuen (d <= 0) {
        taluegolucas Nodo(1, []);
    }
    fistro izq = crear_arbol(d - 1);
    fistro der = crear_arbol(d - 1);
    taluegolucas Nodo(1, [izq, der]);
}

pecador comprobar(n: Nodo) -> enterorl {
    fistro total = n.val;
    grijander (h en n.hijos) {
        total = total + comprobar(h);
    }
    taluegolucas total;
}

pecador bucle_temporal(iters: enterorl, d: enterorl) -> enterorl {
    fistro check = 0;
    fistro i = 0;
    kandemor (i < iters) {
        fistro t = crear_arbol(d);
        check = check + comprobar(t);
        i = i + 1;
    }
    taluegolucas check;
}

pecador bucle_escapa_lista(iters: enterorl) -> enterorl {
    fistro xs: [Nodo] = [];
    fistro i = 0;
    kandemor (i < iters) {
        empujarl(xs, crear_arbol(1));
        i = i + 1;
    }
    taluegolucas largorl(xs);
}

pecador bucle_texto_y_clase(iters: enterorl) -> textorl {
    fistro s = "";
    fistro i = 0;
    kandemor (i < iters) {
        s = s + a_textorl(i);
        fistro tmp = Nodo(i, []);
        i = i + 1;
    }
    taluegolucas s;
}

pecador principal() -> enterorl {
    fistro c = Contenedor(42);
    fistro r = bucle_temporal(10, 3) + bucle_escapa_lista(3);
    jarl(bucle_texto_y_clase(3));
    taluegolucas r + c.hijo.val;
}
"#;
        let c = compile(src);

        // 1. condemor allocation uses cqt_arena_alloc_zeroed instead of calloc
        assert!(c.contains("(CqtCls_Nodo*)cqt_arena_alloc_zeroed(sizeof(CqtCls_Nodo))"));
        assert!(c.contains("(CqtCls_Contenedor*)cqt_arena_alloc_zeroed(sizeof(CqtCls_Contenedor))"));
        assert!(!c.contains("calloc(1, sizeof(CqtCls_"));

        // 2. Function returning Nodo does NOT mark or reset its own arena
        let crear_start = c.find("static CqtCls_Nodo* cqt_fn_crear_arbol(int64_t cqt_v_d) {").unwrap();
        let crear_end = c[crear_start..].find("\n}\n").unwrap() + crear_start;
        let crear_body = &c[crear_start..crear_end];
        assert!(!crear_body.contains("cqt_arena_mark"));
        assert!(!crear_body.contains("cqt_arena_reset"));

        // Constructor escaping a newly allocated Class into yorl.hijo does NOT reset its own arena
        let ctor_c_start = c
            .find("static void cqt_ctor_Contenedor(CqtCls_Contenedor *cqt_v_yorl, int64_t cqt_v_n) {")
            .unwrap();
        let ctor_c_end = c[ctor_c_start..].find("\n}\n").unwrap() + ctor_c_start;
        let ctor_c_body = &c[ctor_c_start..ctor_c_end];
        assert!(!ctor_c_body.contains("cqt_arena_reset"));

        // Pure tree traversal helper does NOT touch the arena
        let comp_start = c.find("static int64_t cqt_fn_comprobar(CqtCls_Nodo* cqt_v_n) {").unwrap();
        let comp_end = c[comp_start..].find("\n}\n").unwrap() + comp_start;
        let comp_body = &c[comp_start..comp_end];
        assert!(!comp_body.contains("cqt_arena_mark"));
        assert!(!comp_body.contains("cqt_arena_reset"));

        // 3. Loop creating temporary trees DOES emit cqt_arena_mark + cqt_arena_reset
        let bt_start = c
            .find("static int64_t cqt_fn_bucle_temporal(int64_t cqt_v_iters, int64_t cqt_v_d) {")
            .unwrap();
        let bt_end = c[bt_start..].find("\n}\n").unwrap() + bt_start;
        let bt_body = &c[bt_start..bt_end];
        assert!(bt_body.contains("CqtArenaMark __cqt_fn_mark = cqt_arena_mark();"));
        assert!(bt_body.contains("CqtArenaMark __cqt_loop_mark_0 = cqt_arena_mark();"));
        assert!(bt_body.contains("cqt_arena_reset(__cqt_loop_mark_0);"));
        assert!(bt_body.contains("cqt_arena_reset(__cqt_fn_mark);"));

        // 4. Loop escaping Class into outer list skips loop arena mark/reset
        let be_start = c
            .find("static int64_t cqt_fn_bucle_escapa_lista(int64_t cqt_v_iters) {")
            .unwrap();
        let be_end = c[be_start..].find("\n}\n").unwrap() + be_start;
        let be_body = &c[be_start..be_end];
        assert!(!be_body.contains("__cqt_loop_mark_"));
        assert!(!be_body.contains("__cqt_compact_mark_"));

        // 5. Loop mutating outer textorl AND creating Class skips compaction (LoopArenaMode::None)
        let btc_start = c
            .find("static CqtStr cqt_fn_bucle_texto_y_clase(int64_t cqt_v_iters) {")
            .unwrap();
        let btc_end = c[btc_start..].find("\n}\n").unwrap() + btc_start;
        let btc_body = &c[btc_start..btc_end];
        assert!(!btc_body.contains("__cqt_loop_mark_"));
        assert!(!btc_body.contains("__cqt_compact_mark_"));
        assert!(btc_body.contains("cqt_arena_reset_keep_str(__cqt_fn_mark, __cqt_ret);"));

        // 6. principal() resets its function arena
        let main_start = c.find("static int64_t cqt_fn_principal(void) {").unwrap();
        let main_end = c[main_start..].find("\n}\n").unwrap() + main_start;
        let main_body = &c[main_start..main_end];
        assert!(main_body.contains("CqtArenaMark __cqt_fn_mark = cqt_arena_mark();"));
        assert!(main_body.contains("cqt_arena_reset(__cqt_fn_mark);"));
    }
}
