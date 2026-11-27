use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;

use crate::ast::{
    AssignTarget, BinOp, Block, ClassDecl, ElseBranch, Expr, ExprKind, Param, Program, Stmt,
    StmtKind, Type, UnaryOp,
};
use crate::sema::TypeInfo;

use super::chpu_rt;

const STATIC_STR_BASE_ADDR: u32 = 0x0000_0100;

/// Genera código ensamblador `.chasm` para la CPU ChPU (32 bits) a partir de un programa ChiquitoRL tipado.
pub fn generate_chpu(
    program: &Program,
    type_info: &TypeInfo,
    source_name: &str,
) -> Result<String, String> {
    let mut gen = ChpuCodegen::new(type_info);
    gen.generate(program, source_name)
}

struct LoopLabels {
    cond: String,
    end: String,
}

enum ArgSource<'a> {
    Expr(&'a Expr),
    SelfSlot,
    Slot(usize),
}

struct ChpuCodegen<'a> {
    type_info: &'a TypeInfo,
    func_param_counts: HashMap<String, usize>,
    class_ids: HashMap<String, i32>,
    class_order: Vec<String>,
    classes_by_name: HashMap<String, &'a ClassDecl>,
    current_class: Option<String>,
    needed_dispatchers: BTreeSet<(String, String)>,
    scopes: Vec<HashMap<String, (usize, Type)>>,
    var_decl_slots: HashMap<(usize, usize), usize>,
    for_in_slots: HashMap<(usize, usize), (usize, usize, usize)>,
    loop_stack: Vec<LoopLabels>,
    current_epilogue: String,
    label_counter: usize,
    string_pool: Vec<String>,
    string_addrs: HashMap<String, u32>,
    next_string_addr: u32,
    out: String,
}

impl<'a> ChpuCodegen<'a> {
    fn new(type_info: &'a TypeInfo) -> Self {
        Self {
            type_info,
            func_param_counts: HashMap::new(),
            class_ids: HashMap::new(),
            class_order: Vec::new(),
            classes_by_name: HashMap::new(),
            current_class: None,
            needed_dispatchers: BTreeSet::new(),
            scopes: Vec::new(),
            var_decl_slots: HashMap::new(),
            for_in_slots: HashMap::new(),
            loop_stack: Vec::new(),
            current_epilogue: String::new(),
            label_counter: 0,
            string_pool: Vec::new(),
            string_addrs: HashMap::new(),
            next_string_addr: STATIC_STR_BASE_ADDR,
            out: String::new(),
        }
    }

    fn next_label(&mut self, prefix: &str) -> String {
        let id = self.label_counter;
        self.label_counter += 1;
        format!("L_{prefix}_{id}")
    }

    fn intern_string(&mut self, s: &str) -> u32 {
        if let Some(&addr) = self.string_addrs.get(s) {
            return addr;
        }
        let addr = self.next_string_addr;
        let byte_len = s.len() as u32;
        self.next_string_addr += 4 + 4 * byte_len;
        self.string_addrs.insert(s.to_string(), addr);
        self.string_pool.push(s.to_string());
        addr
    }

    fn generate(&mut self, program: &'a Program, source_name: &str) -> Result<String, String> {
        self.validate_program(program)?;

        for func in &program.functions {
            self.func_param_counts
                .insert(func.name.clone(), func.params.len());
        }
        for (idx, cls) in program.classes.iter().enumerate() {
            self.class_ids.insert(cls.name.clone(), (idx + 1) as i32);
            self.class_order.push(cls.name.clone());
            self.classes_by_name.insert(cls.name.clone(), cls);
        }

        let _ = writeln!(
            self.out,
            "; Generado por ChiquitoRL (--target chpu) desde {source_name}"
        );
        self.out.push_str("; Arquitectura destino: ChPU v1.0 (32 bits)\n\n");

        // Punto de entrada hardware en 0x0000_0000
        self.out.push_str("_start:\n");
        self.out.push_str("    ALATAQUERL __chpu_init_runtime\n");
        let principal_label = fn_label("principal");
        let _ = writeln!(self.out, "    ALATAQUERL {principal_label}");
        self.out.push_str("    QUIETORL\n");

        for cls in &program.classes {
            self.emit_class(cls)?;
        }

        for func in &program.functions {
            self.out.push('\n');
            let lbl = fn_label(&func.name);
            self.emit_callable(&lbl, false, &func.params, &func.body, &func.name)?;
        }

        let dispatchers: Vec<(String, String)> = self.needed_dispatchers.iter().cloned().collect();
        for (cls_name, method_name) in dispatchers {
            self.emit_method_dispatcher(&cls_name, &method_name);
        }

        self.out.push('\n');
        self.out.push_str(chpu_rt::CHPU_RUNTIME_ASM);
        self.emit_init_runtime();

        Ok(std::mem::take(&mut self.out))
    }

    fn validate_program(&self, program: &Program) -> Result<(), String> {
        if !program.externs.is_empty() {
            return Err(
                "¡No puedor! Las declaraciones FFI 'externorl' no están soportadas en --target chpu."
                    .to_string(),
            );
        }
        if !program.functions.iter().any(|f| f.name == "principal") {
            return Err(
                "¡No puedor! Falta la función 'principal()' requerida para --target chpu."
                    .to_string(),
            );
        }
        for cls in &program.classes {
            for field in &cls.fields {
                ensure_chpu_value_type(
                    &field.ty.ty,
                    &format!("el campo '{}.{}'", cls.name, field.name),
                )?;
            }
            if let Some(ctor) = &cls.constructor {
                for param in &ctor.params {
                    ensure_chpu_value_type(
                        &param.ty.ty,
                        &format!("el parámetro '{}' de '{}.parirl'", param.name, cls.name),
                    )?;
                }
            }
            for method in &cls.methods {
                for param in &method.params {
                    ensure_chpu_value_type(
                        &param.ty.ty,
                        &format!(
                            "el parámetro '{}' de '{}.{}'",
                            param.name, cls.name, method.name
                        ),
                    )?;
                }
                ensure_chpu_return_type(
                    &method.return_type.ty,
                    &format!("{}.{}", cls.name, method.name),
                )?;
            }
        }
        for func in &program.functions {
            for param in &func.params {
                ensure_chpu_value_type(&param.ty.ty, &format!("el parámetro '{}'", param.name))?;
            }
            ensure_chpu_return_type(&func.return_type.ty, &func.name)?;
        }
        Ok(())
    }

    fn emit_class(&mut self, cls: &ClassDecl) -> Result<(), String> {
        self.current_class = Some(cls.name.clone());
        let class_id = self.class_ids[&cls.name];

        if let Some(ctor) = &cls.constructor {
            self.out.push('\n');
            let lbl = method_label(&cls.name, "parirl");
            let display_name = format!("{}.parirl", cls.name);
            self.emit_callable(&lbl, true, &ctor.params, &ctor.body, &display_name)?;
        }

        self.out.push('\n');
        self.emit_class_ctor_wrapper(cls, class_id)?;

        for method in &cls.methods {
            self.out.push('\n');
            let lbl = method_label(&cls.name, &method.name);
            let display_name = format!("{}.{}", cls.name, method.name);
            self.emit_callable(&lbl, true, &method.params, &method.body, &display_name)?;
        }

        self.current_class = None;
        Ok(())
    }

    fn emit_class_ctor_wrapper(&mut self, cls: &ClassDecl, class_id: i32) -> Result<(), String> {
        let ctor_lbl = ctor_label(&cls.name);
        let param_count = cls.constructor.as_ref().map_or(0, |c| c.params.len());
        let self_slot = param_count;
        let total_slots = param_count + 1;
        let frame_size = (8 + 4 * total_slots) as i32;
        if frame_size > 32767 {
            return Err(format!(
                "¡No puedor! El marco de pila del constructor '{}' ({frame_size} bytes) excede el límite de ChPU.",
                cls.name
            ));
        }

        let ra_off = frame_size - 4;
        let fp_off = frame_size - 8;

        let _ = writeln!(self.out, "{ctor_lbl}:");
        let _ = writeln!(self.out, "    SUMARLI $sp, $sp, -{frame_size}");
        let _ = writeln!(self.out, "    GUARDARL $ra, {ra_off}($sp)");
        let _ = writeln!(self.out, "    GUARDARL $fp, {fp_off}($sp)");
        let _ = writeln!(self.out, "    SUMARLI $fp, $sp, {frame_size}");

        for idx in 0..param_count {
            self.emit_store_incoming_arg(idx, param_count, idx);
        }

        let num_fields = self
            .type_info
            .classes
            .get(&cls.name)
            .map_or(cls.fields.len(), |info| info.all_fields.len());
        let obj_size = 4 * (1 + num_fields);

        let _ = writeln!(self.out, "    LI $a0, {obj_size}");
        self.out.push_str("    ALATAQUERL __chpu_alloc\n");
        let self_off = slot_fp_offset(self_slot);
        let _ = writeln!(self.out, "    GUARDARL $v0, {self_off}($fp)");
        let _ = writeln!(self.out, "    LI $t0, {class_id}");
        self.out.push_str("    GUARDARL $t0, 0($v0)\n");

        if cls.constructor.is_some() {
            let mut sources = Vec::with_capacity(1 + param_count);
            sources.push(ArgSource::Slot(self_slot));
            for idx in 0..param_count {
                sources.push(ArgSource::Slot(idx));
            }
            let parirl_lbl = method_label(&cls.name, "parirl");
            self.emit_call_with_sources(&parirl_lbl, &sources)?;
        }

        let _ = writeln!(self.out, "    CARGARL $v0, {self_off}($fp)");
        self.out.push_str("    MOVERL $sp, $fp\n");
        self.out.push_str("    CARGARL $ra, -4($sp)\n");
        self.out.push_str("    CARGARL $fp, -8($sp)\n");
        self.out.push_str("    TALUEGOLUCAS $ra\n");

        Ok(())
    }

    fn emit_callable(
        &mut self,
        fn_lbl: &str,
        has_self: bool,
        params: &[Param],
        body: &Block,
        display_name: &str,
    ) -> Result<(), String> {
        self.scopes.clear();
        self.var_decl_slots.clear();
        self.for_in_slots.clear();
        self.loop_stack.clear();

        self.current_epilogue = format!("{fn_lbl}_epilogue");

        let self_offset = usize::from(has_self);
        let param_count = self_offset + params.len();
        let mut next_slot = param_count;
        self.collect_locals_in_block(body, &mut next_slot)?;
        let total_slots = next_slot;
        // Marco: [-4($fp)] = $ra, [-8($fp)] = $fp anterior, [-(12 + 4*i)($fp)] = slot i
        let frame_size = (8 + 4 * total_slots) as i32;
        if frame_size > 32767 {
            return Err(format!(
                "¡No puedor! El marco de pila de '{display_name}' ({frame_size} bytes) excede el límite de ChPU."
            ));
        }

        let ra_off = frame_size - 4;
        let fp_off = frame_size - 8;

        let _ = writeln!(self.out, "{fn_lbl}:");
        let _ = writeln!(self.out, "    SUMARLI $sp, $sp, -{frame_size}");
        let _ = writeln!(self.out, "    GUARDARL $ra, {ra_off}($sp)");
        let _ = writeln!(self.out, "    GUARDARL $fp, {fp_off}($sp)");
        let _ = writeln!(self.out, "    SUMARLI $fp, $sp, {frame_size}");

        // Guardar parámetros de entrada en sus slots locales relativos a $fp
        self.scopes.push(HashMap::new());
        if has_self {
            let self_ty = self
                .current_class
                .as_ref()
                .map(|c| Type::Class(c.clone()))
                .unwrap_or(Type::Unknown);
            self.emit_store_incoming_arg(0, param_count, 0);
            self.scopes
                .last_mut()
                .expect("scope raíz")
                .insert("yorl".to_string(), (0, self_ty));
        }
        for (i, param) in params.iter().enumerate() {
            let slot_idx = self_offset + i;
            self.emit_store_incoming_arg(slot_idx, param_count, slot_idx);
            self.scopes
                .last_mut()
                .expect("scope raíz")
                .insert(param.name.clone(), (slot_idx, param.ty.ty.clone()));
        }

        self.emit_block(body)?;
        self.scopes.pop();

        let _ = writeln!(self.out, "{}:", self.current_epilogue);
        self.out.push_str("    MOVERL $sp, $fp\n");
        self.out.push_str("    CARGARL $ra, -4($sp)\n");
        self.out.push_str("    CARGARL $fp, -8($sp)\n");
        self.out.push_str("    TALUEGOLUCAS $ra\n");

        Ok(())
    }

    fn emit_store_incoming_arg(&mut self, arg_idx: usize, param_count: usize, slot_idx: usize) {
        let slot_off = slot_fp_offset(slot_idx);
        if arg_idx < 4 {
            let arg_reg = arg_reg_name(arg_idx);
            let _ = writeln!(self.out, "    GUARDARL {arg_reg}, {slot_off}($fp)");
        } else {
            let caller_off = 4 * (param_count - 1 - arg_idx);
            let _ = writeln!(self.out, "    CARGARL $t0, {caller_off}($fp)");
            let _ = writeln!(self.out, "    GUARDARL $t0, {slot_off}($fp)");
        }
    }

    fn emit_method_dispatcher(&mut self, cls_name: &str, method_name: &str) {
        let Some(cls_info) = self.type_info.classes.get(cls_name) else {
            return;
        };
        let Some((_, _, def_cls)) = cls_info.methods.get(method_name) else {
            return;
        };

        let def_cls = def_cls.clone();
        let mut overrides = Vec::new();
        for sub_name in &self.class_order {
            if sub_name == cls_name || !self.is_subclass(sub_name, cls_name) {
                continue;
            }
            let Some(sub_info) = self.type_info.classes.get(sub_name) else {
                continue;
            };
            let Some((_, _, sub_def_cls)) = sub_info.methods.get(method_name) else {
                continue;
            };
            if sub_def_cls != &def_cls {
                overrides.push((
                    self.class_ids[sub_name],
                    method_label(sub_def_cls, method_name),
                ));
            }
        }

        let disp_lbl = disp_label(cls_name, method_name);
        let _ = writeln!(self.out, "\n{disp_lbl}:");
        self.out.push_str("    CARGARL $t0, 0($a0)\n");

        for (sub_id, target_lbl) in overrides {
            let next_lbl = self.next_label("disp_next");
            let _ = writeln!(self.out, "    LI $t1, {sub_id}");
            let _ = writeln!(self.out, "    SINORL $t0, $t1, {next_lbl}");
            let _ = writeln!(self.out, "    SALTARL {target_lbl}");
            let _ = writeln!(self.out, "{next_lbl}:");
        }

        let fallback_lbl = method_label(&def_cls, method_name);
        let _ = writeln!(self.out, "    SALTARL {fallback_lbl}");
    }

    fn is_subclass(&self, sub: &str, ancestor: &str) -> bool {
        let mut cur = sub;
        let mut depth = 0;
        while let Some(info) = self.type_info.classes.get(cur) {
            if let Some(ref parent) = info.parent {
                if parent == ancestor {
                    return true;
                }
                cur = parent;
            } else {
                return false;
            }
            depth += 1;
            if depth > self.type_info.classes.len() {
                return false;
            }
        }
        false
    }

    fn has_overriding_subclass(&self, cls_name: &str, method_name: &str, def_cls: &str) -> bool {
        for sub_name in &self.class_order {
            if sub_name == cls_name || !self.is_subclass(sub_name, cls_name) {
                continue;
            }
            if let Some(sub_info) = self.type_info.classes.get(sub_name) {
                if let Some((_, _, sub_def_cls)) = sub_info.methods.get(method_name) {
                    if sub_def_cls != def_cls {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn emit_init_runtime(&mut self) {
        self.out.push_str("\n__chpu_init_runtime:\n");
        for s in &self.string_pool {
            let addr = self.string_addrs[s];
            let bytes = s.as_bytes();
            let _ = writeln!(self.out, "    LI $t0, {addr}");
            let _ = writeln!(self.out, "    LI $t1, {}", bytes.len());
            self.out.push_str("    GUARDARL $t1, 0($t0)\n");

            let mut rel_off = 4i32;
            for &b in bytes {
                if rel_off > 32764 {
                    self.out.push_str("    SUMARLI $t0, $t0, 32764\n");
                    rel_off -= 32764;
                }
                let _ = writeln!(self.out, "    LI $t1, {b}");
                let _ = writeln!(self.out, "    GUARDARL $t1, {rel_off}($t0)");
                rel_off += 4;
            }
        }
        let _ = writeln!(self.out, "    LI $t0, {}", self.next_string_addr);
        self.out.push_str("    GUARDARL $t0, 0($r0)\n");
        self.out.push_str("    TALUEGOLUCAS $ra\n");
    }

    fn collect_locals_in_block(&mut self, block: &Block, next_slot: &mut usize) -> Result<(), String> {
        for stmt in &block.stmts {
            self.collect_locals_in_stmt(stmt, next_slot)?;
        }
        Ok(())
    }

    fn collect_locals_in_stmt(&mut self, stmt: &Stmt, next_slot: &mut usize) -> Result<(), String> {
        match &stmt.kind {
            StmtKind::VarDecl { name, ty, .. } => {
                if let Some(t) = ty {
                    ensure_chpu_value_type(&t.ty, &format!("la variable '{name}'"))?;
                }
                let slot = *next_slot;
                *next_slot += 1;
                self.var_decl_slots
                    .insert((stmt.span.start, stmt.span.end), slot);
            }
            StmtKind::If {
                then_block,
                else_branch,
                ..
            } => {
                self.collect_locals_in_block(then_block, next_slot)?;
                if let Some(branch) = else_branch {
                    match branch.as_ref() {
                        ElseBranch::Block(b) => self.collect_locals_in_block(b, next_slot)?,
                        ElseBranch::ElseIf(s) => self.collect_locals_in_stmt(s, next_slot)?,
                    }
                }
            }
            StmtKind::While { body, .. } => {
                self.collect_locals_in_block(body, next_slot)?;
            }
            StmtKind::ForIn { body, .. } => {
                let var_slot = *next_slot;
                let list_slot = var_slot + 1;
                let idx_slot = var_slot + 2;
                *next_slot += 3;
                self.for_in_slots
                    .insert((stmt.span.start, stmt.span.end), (var_slot, list_slot, idx_slot));
                self.collect_locals_in_block(body, next_slot)?;
            }
            StmtKind::Throw(_) => {
                return Err(
                    "¡No puedor! Las excepciones 'nopuedor' no están soportadas en --target chpu."
                        .to_string(),
                );
            }
            StmtKind::TryCatch { .. } => {
                return Err(
                    "¡No puedor! Los bloques 'alataquerl/cuidadorl' no están soportados en --target chpu."
                        .to_string(),
                );
            }
            StmtKind::Assign { .. }
            | StmtKind::Expr(_)
            | StmtKind::Break
            | StmtKind::Continue
            | StmtKind::Return(_) => {}
        }
        Ok(())
    }

    fn lookup_var(&self, name: &str) -> Result<(usize, Type), String> {
        for scope in self.scopes.iter().rev() {
            if let Some((slot, ty)) = scope.get(name) {
                return Ok((*slot, ty.clone()));
            }
        }
        Err(format!(
            "¡No puedor! Variable '{name}' no encontrada en el alcance actual."
        ))
    }

    fn emit_block(&mut self, block: &Block) -> Result<(), String> {
        self.scopes.push(HashMap::new());
        for stmt in &block.stmts {
            self.emit_stmt(stmt)?;
        }
        self.scopes.pop();
        Ok(())
    }

    fn emit_stmt(&mut self, stmt: &Stmt) -> Result<(), String> {
        match &stmt.kind {
            StmtKind::VarDecl { name, ty, init, .. } => {
                let var_ty = if let Some(t) = ty {
                    t.ty.clone()
                } else {
                    let inferred = self.expr_type(init);
                    if inferred != Type::Unknown {
                        inferred
                    } else {
                        self.type_info
                            .var_types
                            .get(&(stmt.span.start, stmt.span.end))
                            .cloned()
                            .unwrap_or(Type::Unknown)
                    }
                };
                ensure_chpu_value_type(&var_ty, &format!("la variable '{name}'"))?;
                self.emit_expr(init)?;
                let slot = *self
                    .var_decl_slots
                    .get(&(stmt.span.start, stmt.span.end))
                    .ok_or_else(|| format!("¡No puedor! Falta slot para la variable '{name}'."))?;
                self.scopes
                    .last_mut()
                    .expect("scope activo")
                    .insert(name.clone(), (slot, var_ty));
                let off = slot_fp_offset(slot);
                let _ = writeln!(self.out, "    GUARDARL $v0, {off}($fp)");
            }
            StmtKind::Assign { target, value } => match target {
                AssignTarget::Var { name, .. } => {
                    let (slot, _) = self.lookup_var(name)?;
                    self.emit_expr(value)?;
                    let off = slot_fp_offset(slot);
                    let _ = writeln!(self.out, "    GUARDARL $v0, {off}($fp)");
                }
                AssignTarget::Index { object, index, .. } => {
                    self.emit_index_assign(object, index, value)?;
                }
                AssignTarget::Field { object, field, .. } => {
                    let off = self.field_offset(object, field)?;
                    self.emit_expr(object)?;
                    self.out.push_str("    SUMARLI $sp, $sp, -4\n");
                    self.out.push_str("    GUARDARL $v0, 0($sp)\n");
                    self.emit_expr(value)?;
                    self.out.push_str("    CARGARL $t0, 0($sp)\n");
                    self.out.push_str("    SUMARLI $sp, $sp, 4\n");
                    let _ = writeln!(self.out, "    GUARDARL $v0, {off}($t0)");
                }
            },
            StmtKind::Expr(expr) => {
                self.emit_expr(expr)?;
            }
            StmtKind::If {
                cond,
                then_block,
                else_branch,
            } => {
                self.emit_expr(cond)?;
                if let Some(branch) = else_branch {
                    let else_lbl = self.next_label("else");
                    let end_lbl = self.next_label("endif");
                    let _ = writeln!(self.out, "    TEDACUEN $v0, $r0, {else_lbl}");
                    self.emit_block(then_block)?;
                    let _ = writeln!(self.out, "    SALTARL {end_lbl}");
                    let _ = writeln!(self.out, "{else_lbl}:");
                    match branch.as_ref() {
                        ElseBranch::Block(b) => self.emit_block(b)?,
                        ElseBranch::ElseIf(s) => self.emit_stmt(s)?,
                    }
                    let _ = writeln!(self.out, "{end_lbl}:");
                } else {
                    let end_lbl = self.next_label("endif");
                    let _ = writeln!(self.out, "    TEDACUEN $v0, $r0, {end_lbl}");
                    self.emit_block(then_block)?;
                    let _ = writeln!(self.out, "{end_lbl}:");
                }
            }
            StmtKind::While { cond, body } => {
                let cond_lbl = self.next_label("while_cond");
                let end_lbl = self.next_label("while_end");
                self.loop_stack.push(LoopLabels {
                    cond: cond_lbl.clone(),
                    end: end_lbl.clone(),
                });

                let _ = writeln!(self.out, "{cond_lbl}:");
                self.emit_expr(cond)?;
                let _ = writeln!(self.out, "    TEDACUEN $v0, $r0, {end_lbl}");
                self.emit_block(body)?;
                let _ = writeln!(self.out, "    SALTARL {cond_lbl}");
                let _ = writeln!(self.out, "{end_lbl}:");

                self.loop_stack.pop();
            }
            StmtKind::ForIn {
                var_name,
                iterable,
                body,
                ..
            } => {
                let (var_slot, list_slot, idx_slot) = *self
                    .for_in_slots
                    .get(&(stmt.span.start, stmt.span.end))
                    .ok_or_else(|| "¡No puedor! Faltan slots para 'grijander'.".to_string())?;
                let var_off = slot_fp_offset(var_slot);
                let list_off = slot_fp_offset(list_slot);
                let idx_off = slot_fp_offset(idx_slot);

                let elem_ty = match self.expr_type(iterable) {
                    Type::Lista(inner) => *inner,
                    _ => Type::Unknown,
                };
                self.emit_expr(iterable)?;
                let _ = writeln!(self.out, "    GUARDARL $v0, {list_off}($fp)");
                let _ = writeln!(self.out, "    GUARDARL $r0, {idx_off}($fp)");

                let cond_lbl = self.next_label("for_cond");
                let cont_lbl = self.next_label("for_cont");
                let end_lbl = self.next_label("for_end");
                self.loop_stack.push(LoopLabels {
                    cond: cont_lbl.clone(),
                    end: end_lbl.clone(),
                });

                let _ = writeln!(self.out, "{cond_lbl}:");
                let _ = writeln!(self.out, "    CARGARL $t0, {idx_off}($fp)");
                let _ = writeln!(self.out, "    CARGARL $t1, {list_off}($fp)");
                self.out.push_str("    CARGARL $t2, 0($t1)\n");
                self.out.push_str("    MENORL $t3, $t0, $t2\n");
                let _ = writeln!(self.out, "    TEDACUEN $t3, $r0, {end_lbl}");
                self.out.push_str("    CARGARL $t1, 8($t1)\n");
                self.out.push_str("    DESPLIZQ $t0, $t0, 2\n");
                self.out.push_str("    SUMARL $t1, $t1, $t0\n");
                self.out.push_str("    CARGARL $t1, 0($t1)\n");
                let _ = writeln!(self.out, "    GUARDARL $t1, {var_off}($fp)");

                self.scopes.push(HashMap::new());
                self.scopes
                    .last_mut()
                    .expect("scope activo")
                    .insert(var_name.clone(), (var_slot, elem_ty));
                for inner_stmt in &body.stmts {
                    self.emit_stmt(inner_stmt)?;
                }
                self.scopes.pop();

                let _ = writeln!(self.out, "{cont_lbl}:");
                let _ = writeln!(self.out, "    CARGARL $t0, {idx_off}($fp)");
                self.out.push_str("    SUMARLI $t0, $t0, 1\n");
                let _ = writeln!(self.out, "    GUARDARL $t0, {idx_off}($fp)");
                let _ = writeln!(self.out, "    SALTARL {cond_lbl}");
                let _ = writeln!(self.out, "{end_lbl}:");

                self.loop_stack.pop();
            }
            StmtKind::Break => {
                let end_lbl = self
                    .loop_stack
                    .last()
                    .map(|l| l.end.clone())
                    .ok_or_else(|| {
                        "¡No puedor! 'quietorl' fuera de un bucle 'kandemor' o 'grijander'."
                            .to_string()
                    })?;
                let _ = writeln!(self.out, "    SALTARL {end_lbl}");
            }
            StmtKind::Continue => {
                let cond_lbl = self
                    .loop_stack
                    .last()
                    .map(|l| l.cond.clone())
                    .ok_or_else(|| {
                        "¡No puedor! 'siguejarl' fuera de un bucle 'kandemor' o 'grijander'."
                            .to_string()
                    })?;
                let _ = writeln!(self.out, "    SALTARL {cond_lbl}");
            }
            StmtKind::Return(opt_expr) => {
                if let Some(expr) = opt_expr {
                    self.emit_expr(expr)?;
                }
                let _ = writeln!(self.out, "    SALTARL {}", self.current_epilogue);
            }
            StmtKind::Throw(_) => {
                return Err(
                    "¡No puedor! Las excepciones 'nopuedor' no están soportadas en --target chpu."
                        .to_string(),
                );
            }
            StmtKind::TryCatch { .. } => {
                return Err(
                    "¡No puedor! Los bloques 'alataquerl/cuidadorl' no están soportados en --target chpu."
                        .to_string(),
                );
            }
        }
        Ok(())
    }

    fn emit_index_assign(
        &mut self,
        object: &Expr,
        index: &Expr,
        value: &Expr,
    ) -> Result<(), String> {
        let obj_ty = self.expr_type(object);
        match obj_ty {
            Type::Lista(_) => {
                self.emit_expr(object)?;
                self.out.push_str("    SUMARLI $sp, $sp, -4\n");
                self.out.push_str("    GUARDARL $v0, 0($sp)\n");
                self.emit_expr(index)?;
                self.out.push_str("    SUMARLI $sp, $sp, -4\n");
                self.out.push_str("    GUARDARL $v0, 0($sp)\n");
                self.emit_expr(value)?;
                self.out.push_str("    CARGARL $t1, 0($sp)\n");
                self.out.push_str("    CARGARL $t0, 4($sp)\n");
                self.out.push_str("    SUMARLI $sp, $sp, 8\n");
                self.out.push_str("    CARGARL $t0, 8($t0)\n");
                self.out.push_str("    DESPLIZQ $t1, $t1, 2\n");
                self.out.push_str("    SUMARL $t0, $t0, $t1\n");
                self.out.push_str("    GUARDARL $v0, 0($t0)\n");
                Ok(())
            }
            Type::Map(k_ty, _) => {
                let is_str_key = i32::from(matches!(*k_ty, Type::Textorl));
                self.emit_expr(object)?;
                self.out.push_str("    SUMARLI $sp, $sp, -4\n");
                self.out.push_str("    GUARDARL $v0, 0($sp)\n");
                self.emit_expr(index)?;
                self.out.push_str("    SUMARLI $sp, $sp, -4\n");
                self.out.push_str("    GUARDARL $v0, 0($sp)\n");
                self.emit_expr(value)?;
                self.out.push_str("    MOVERL $a2, $v0\n");
                self.out.push_str("    CARGARL $a1, 0($sp)\n");
                self.out.push_str("    CARGARL $a0, 4($sp)\n");
                self.out.push_str("    SUMARLI $sp, $sp, 8\n");
                let _ = writeln!(self.out, "    LI $a3, {is_str_key}");
                self.out.push_str("    ALATAQUERL __chpu_map_set\n");
                Ok(())
            }
            other => Err(format!(
                "¡No puedor! La asignación indexada sobre tipo '{}' no está soportada en --target chpu.",
                other.display_name()
            )),
        }
    }

    fn field_offset(&self, object: &Expr, field: &str) -> Result<i32, String> {
        let obj_ty = self.expr_type(object);
        let Type::Class(cls_name) = obj_ty else {
            return Err(format!(
                "¡No puedor! Acceso al campo '{field}' sobre tipo '{}' no soportado en --target chpu.",
                obj_ty.display_name()
            ));
        };
        let cls_info = self.type_info.classes.get(&cls_name).ok_or_else(|| {
            format!("¡No puedor! Clase '{cls_name}' desconocida en --target chpu.")
        })?;
        let idx = cls_info
            .all_fields
            .iter()
            .position(|(name, _)| name == field)
            .ok_or_else(|| {
                format!("¡No puedor! Campo '{field}' no encontrado en la clase '{cls_name}'.")
            })?;
        Ok(4 * (1 + idx as i32))
    }

    fn emit_expr(&mut self, expr: &Expr) -> Result<(), String> {
        match &expr.kind {
            ExprKind::IntLit(val) => {
                if *val < i32::MIN as i64 || *val > u32::MAX as i64 {
                    return Err(format!(
                        "¡No puedor! El literal entero {val} no cabe en 32 bits para --target chpu."
                    ));
                }
                let _ = writeln!(self.out, "    LI $v0, {val}");
            }
            ExprKind::FloatLit(val) => {
                let scaled = (val * 65536.0).round();
                if !scaled.is_finite()
                    || scaled < i32::MIN as f64
                    || scaled > i32::MAX as f64
                {
                    return Err(format!(
                        "¡No puedor! El literal decimal {val} no cabe en Q16.16 para --target chpu."
                    ));
                }
                let fixed = scaled as i64 as i32;
                let _ = writeln!(self.out, "    LI $v0, {fixed}");
            }
            ExprKind::StringLit(s) => {
                let addr = self.intern_string(s);
                let _ = writeln!(self.out, "    LI $v0, {addr}");
            }
            ExprKind::BoolLit(b) => {
                let v = i32::from(*b);
                let _ = writeln!(self.out, "    LI $v0, {v}");
            }
            ExprKind::Ident(name) => {
                let (slot, _) = self.lookup_var(name)?;
                let off = slot_fp_offset(slot);
                let _ = writeln!(self.out, "    CARGARL $v0, {off}($fp)");
            }
            ExprKind::SelfRef => {
                if self.current_class.is_none() {
                    return Err(
                        "¡No puedor! 'yorl' fuera de un método o constructor en --target chpu."
                            .to_string(),
                    );
                }
                let off = slot_fp_offset(0);
                let _ = writeln!(self.out, "    CARGARL $v0, {off}($fp)");
            }
            ExprKind::SuperRef => {
                return Err(
                    "¡No puedor! 'paparl' solo puede usarse como receptor de método o constructor en --target chpu."
                        .to_string(),
                );
            }
            ExprKind::ListLit(elems) => {
                let init_cap = elems.len().max(4);
                let _ = writeln!(self.out, "    LI $a0, {init_cap}");
                self.out.push_str("    ALATAQUERL __chpu_list_new\n");
                self.out.push_str("    SUMARLI $sp, $sp, -4\n");
                self.out.push_str("    GUARDARL $v0, 0($sp)\n");
                for elem in elems {
                    self.emit_expr(elem)?;
                    self.out.push_str("    MOVERL $a1, $v0\n");
                    self.out.push_str("    CARGARL $a0, 0($sp)\n");
                    self.out.push_str("    ALATAQUERL __chpu_list_push\n");
                }
                self.out.push_str("    CARGARL $v0, 0($sp)\n");
                self.out.push_str("    SUMARLI $sp, $sp, 4\n");
            }
            ExprKind::MapLit(pairs) => {
                let is_str_key = match self.expr_type(expr) {
                    Type::Map(k_ty, _) => i32::from(matches!(*k_ty, Type::Textorl)),
                    _ => pairs
                        .first()
                        .map_or(0, |(k, _)| i32::from(matches!(self.expr_type(k), Type::Textorl))),
                };
                let init_cap = pairs.len().max(8);
                let _ = writeln!(self.out, "    LI $a0, {init_cap}");
                self.out.push_str("    ALATAQUERL __chpu_map_new\n");
                self.out.push_str("    SUMARLI $sp, $sp, -4\n");
                self.out.push_str("    GUARDARL $v0, 0($sp)\n");
                for (k_expr, v_expr) in pairs {
                    self.emit_expr(k_expr)?;
                    self.out.push_str("    SUMARLI $sp, $sp, -4\n");
                    self.out.push_str("    GUARDARL $v0, 0($sp)\n");
                    self.emit_expr(v_expr)?;
                    self.out.push_str("    MOVERL $a2, $v0\n");
                    self.out.push_str("    CARGARL $a1, 0($sp)\n");
                    self.out.push_str("    SUMARLI $sp, $sp, 4\n");
                    self.out.push_str("    CARGARL $a0, 0($sp)\n");
                    let _ = writeln!(self.out, "    LI $a3, {is_str_key}");
                    self.out.push_str("    ALATAQUERL __chpu_map_set\n");
                }
                self.out.push_str("    CARGARL $v0, 0($sp)\n");
                self.out.push_str("    SUMARLI $sp, $sp, 4\n");
            }
            ExprKind::Index { object, index } => {
                let obj_ty = self.expr_type(object);
                match obj_ty {
                    Type::Lista(_) => {
                        self.emit_expr(object)?;
                        self.out.push_str("    SUMARLI $sp, $sp, -4\n");
                        self.out.push_str("    GUARDARL $v0, 0($sp)\n");
                        self.emit_expr(index)?;
                        self.out.push_str("    CARGARL $t0, 0($sp)\n");
                        self.out.push_str("    SUMARLI $sp, $sp, 4\n");
                        self.out.push_str("    CARGARL $t0, 8($t0)\n");
                        self.out.push_str("    DESPLIZQ $t1, $v0, 2\n");
                        self.out.push_str("    SUMARL $t0, $t0, $t1\n");
                        self.out.push_str("    CARGARL $v0, 0($t0)\n");
                    }
                    Type::Map(k_ty, _) => {
                        let is_str_key = i32::from(matches!(*k_ty, Type::Textorl));
                        self.emit_expr(object)?;
                        self.out.push_str("    SUMARLI $sp, $sp, -4\n");
                        self.out.push_str("    GUARDARL $v0, 0($sp)\n");
                        self.emit_expr(index)?;
                        self.out.push_str("    MOVERL $a1, $v0\n");
                        self.out.push_str("    CARGARL $a0, 0($sp)\n");
                        self.out.push_str("    SUMARLI $sp, $sp, 4\n");
                        let _ = writeln!(self.out, "    LI $a2, {is_str_key}");
                        self.out.push_str("    ALATAQUERL __chpu_map_get\n");
                    }
                    other => {
                        return Err(format!(
                            "¡No puedor! El acceso por índice sobre tipo '{}' no está soportado en --target chpu.",
                            other.display_name()
                        ));
                    }
                }
            }
            ExprKind::FieldAccess { object, field, .. } => {
                let off = self.field_offset(object, field)?;
                self.emit_expr(object)?;
                let _ = writeln!(self.out, "    CARGARL $v0, {off}($v0)");
            }
            ExprKind::MethodCall {
                object,
                method,
                args,
                ..
            } => {
                self.emit_method_call(object, method, args)?;
            }
            ExprKind::Unary { op, operand } => {
                self.emit_expr(operand)?;
                match op {
                    UnaryOp::Neg => {
                        self.out.push_str("    NEGARL $v0, $v0\n");
                    }
                    UnaryOp::Not => {
                        let true_lbl = self.next_label("not_true");
                        let end_lbl = self.next_label("not_end");
                        let _ = writeln!(self.out, "    TEDACUEN $v0, $r0, {true_lbl}");
                        self.out.push_str("    LI $v0, 0\n");
                        let _ = writeln!(self.out, "    SALTARL {end_lbl}");
                        let _ = writeln!(self.out, "{true_lbl}:");
                        self.out.push_str("    LI $v0, 1\n");
                        let _ = writeln!(self.out, "{end_lbl}:");
                    }
                }
            }
            ExprKind::Binary { op, left, right } => {
                self.emit_binary_expr(*op, left, right)?;
            }
            ExprKind::Call { callee, args, .. } => {
                self.emit_call_expr(callee, args)?;
            }
        }
        Ok(())
    }

    fn emit_binary_expr(&mut self, op: BinOp, left: &Expr, right: &Expr) -> Result<(), String> {
        match op {
            BinOp::And => {
                let false_lbl = self.next_label("and_false");
                let end_lbl = self.next_label("and_end");
                self.emit_expr(left)?;
                let _ = writeln!(self.out, "    TEDACUEN $v0, $r0, {false_lbl}");
                self.emit_expr(right)?;
                let _ = writeln!(self.out, "    TEDACUEN $v0, $r0, {false_lbl}");
                self.out.push_str("    LI $v0, 1\n");
                let _ = writeln!(self.out, "    SALTARL {end_lbl}");
                let _ = writeln!(self.out, "{false_lbl}:");
                self.out.push_str("    LI $v0, 0\n");
                let _ = writeln!(self.out, "{end_lbl}:");
                return Ok(());
            }
            BinOp::Or => {
                let true_lbl = self.next_label("or_true");
                let end_lbl = self.next_label("or_end");
                self.emit_expr(left)?;
                let _ = writeln!(self.out, "    SINORL $v0, $r0, {true_lbl}");
                self.emit_expr(right)?;
                let _ = writeln!(self.out, "    SINORL $v0, $r0, {true_lbl}");
                self.out.push_str("    LI $v0, 0\n");
                let _ = writeln!(self.out, "    SALTARL {end_lbl}");
                let _ = writeln!(self.out, "{true_lbl}:");
                self.out.push_str("    LI $v0, 1\n");
                let _ = writeln!(self.out, "{end_lbl}:");
                return Ok(());
            }
            _ => {}
        }

        let left_ty = self.expr_type(left);
        let right_ty = self.expr_type(right);

        if matches!(left_ty, Type::Textorl) || matches!(right_ty, Type::Textorl) {
            self.emit_expr(left)?;
            self.out.push_str("    SUMARLI $sp, $sp, -4\n");
            self.out.push_str("    GUARDARL $v0, 0($sp)\n");
            self.emit_expr(right)?;
            self.out.push_str("    MOVERL $a1, $v0\n");
            self.out.push_str("    CARGARL $a0, 0($sp)\n");
            self.out.push_str("    SUMARLI $sp, $sp, 4\n");

            match op {
                BinOp::Add => self.out.push_str("    ALATAQUERL __chpu_str_concat\n"),
                BinOp::Eq => self.out.push_str("    ALATAQUERL __chpu_str_eq\n"),
                BinOp::Neq => {
                    self.out.push_str("    ALATAQUERL __chpu_str_eq\n");
                    self.out.push_str("    LI $t0, 1\n");
                    self.out.push_str("    RESTARL $v0, $t0, $v0\n");
                }
                _ => {
                    return Err(
                        "¡No puedor! Operador binario no soportado sobre 'textorl' en --target chpu."
                            .to_string(),
                    );
                }
            }
            return Ok(());
        }

        if matches!(left_ty, Type::Decimarl) || matches!(right_ty, Type::Decimarl) {
            self.emit_expr(left)?;
            self.out.push_str("    SUMARLI $sp, $sp, -4\n");
            self.out.push_str("    GUARDARL $v0, 0($sp)\n");
            self.emit_expr(right)?;
            match op {
                BinOp::Mul => {
                    self.out.push_str("    MOVERL $a1, $v0\n");
                    self.out.push_str("    CARGARL $a0, 0($sp)\n");
                    self.out.push_str("    SUMARLI $sp, $sp, 4\n");
                    self.out.push_str("    ALATAQUERL __chpu_fp_mul\n");
                    return Ok(());
                }
                BinOp::Div => {
                    self.out.push_str("    MOVERL $a1, $v0\n");
                    self.out.push_str("    CARGARL $a0, 0($sp)\n");
                    self.out.push_str("    SUMARLI $sp, $sp, 4\n");
                    self.out.push_str("    ALATAQUERL __chpu_fp_div\n");
                    return Ok(());
                }
                BinOp::Mod => {
                    self.out.push_str("    SUMARLI $sp, $sp, 4\n");
                    return Err(
                        "¡No puedor! El operador '%' sobre 'decimarl' no está soportado en --target chpu."
                            .to_string(),
                    );
                }
                _ => {
                    self.out.push_str("    MOVERL $t1, $v0\n");
                    self.out.push_str("    CARGARL $t0, 0($sp)\n");
                    self.out.push_str("    SUMARLI $sp, $sp, 4\n");
                    self.emit_int_binop_from_t0_t1(op);
                    return Ok(());
                }
            }
        }

        if !matches!(
            left_ty,
            Type::Enterorl | Type::Booleanorl | Type::Unknown
        ) {
            return Err(format!(
                "¡No puedor! Operación binaria sobre tipo '{}' no soportada en --target chpu.",
                left_ty.display_name()
            ));
        }

        // Evaluar left -> push -> evaluar right -> pop left a $t0, right en $t1
        self.emit_expr(left)?;
        self.out.push_str("    SUMARLI $sp, $sp, -4\n");
        self.out.push_str("    GUARDARL $v0, 0($sp)\n");
        self.emit_expr(right)?;
        self.out.push_str("    MOVERL $t1, $v0\n");
        self.out.push_str("    CARGARL $t0, 0($sp)\n");
        self.out.push_str("    SUMARLI $sp, $sp, 4\n");
        self.emit_int_binop_from_t0_t1(op);
        Ok(())
    }

    fn emit_int_binop_from_t0_t1(&mut self, op: BinOp) {
        match op {
            BinOp::Add => self.out.push_str("    SUMARL $v0, $t0, $t1\n"),
            BinOp::Sub => self.out.push_str("    RESTARL $v0, $t0, $t1\n"),
            BinOp::Mul => self.out.push_str("    MULTIRL $v0, $t0, $t1\n"),
            BinOp::Div => self.out.push_str("    DIVIRL $v0, $t0, $t1\n"),
            BinOp::Mod => self.out.push_str("    MODURL $v0, $t0, $t1\n"),
            BinOp::Lt => self.out.push_str("    MENORL $v0, $t0, $t1\n"),
            BinOp::Gt => self.out.push_str("    MENORL $v0, $t1, $t0\n"),
            BinOp::Lte => {
                self.out.push_str("    MENORL $t2, $t1, $t0\n");
                self.out.push_str("    LI $t3, 1\n");
                self.out.push_str("    RESTARL $v0, $t3, $t2\n");
            }
            BinOp::Gte => {
                self.out.push_str("    MENORL $t2, $t0, $t1\n");
                self.out.push_str("    LI $t3, 1\n");
                self.out.push_str("    RESTARL $v0, $t3, $t2\n");
            }
            BinOp::Eq => {
                let true_lbl = self.next_label("eq_true");
                let end_lbl = self.next_label("eq_end");
                let _ = writeln!(self.out, "    TEDACUEN $t0, $t1, {true_lbl}");
                self.out.push_str("    LI $v0, 0\n");
                let _ = writeln!(self.out, "    SALTARL {end_lbl}");
                let _ = writeln!(self.out, "{true_lbl}:");
                self.out.push_str("    LI $v0, 1\n");
                let _ = writeln!(self.out, "{end_lbl}:");
            }
            BinOp::Neq => {
                let true_lbl = self.next_label("neq_true");
                let end_lbl = self.next_label("neq_end");
                let _ = writeln!(self.out, "    SINORL $t0, $t1, {true_lbl}");
                self.out.push_str("    LI $v0, 0\n");
                let _ = writeln!(self.out, "    SALTARL {end_lbl}");
                let _ = writeln!(self.out, "{true_lbl}:");
                self.out.push_str("    LI $v0, 1\n");
                let _ = writeln!(self.out, "{end_lbl}:");
            }
            BinOp::And | BinOp::Or => unreachable!(),
        }
    }

    fn emit_call_expr(&mut self, callee: &str, args: &[Expr]) -> Result<(), String> {
        match callee {
            "jarl" => self.emit_jarl(args),
            "leer_mmio" => self.emit_leer_mmio(args),
            "escribir_mmio" => self.emit_escribir_mmio(args),
            "a_decimarl" => self.emit_a_decimarl(args),
            "a_enterorl" => self.emit_a_enterorl(args),
            "a_textorl" => self.emit_a_textorl(args),
            "largorl" => self.emit_largorl(args),
            "empujarl" => self.emit_empujarl(args),
            "sacarl" => self.emit_sacarl(args),
            "tiene" | "tienerl" => self.emit_tiene_or_tienerl(callee, args),
            "quitarl" => self.emit_quitarl(args),
            "claves" => self.emit_claves(args),
            _ if self.class_ids.contains_key(callee) => {
                let lbl = ctor_label(callee);
                let sources: Vec<ArgSource> = args.iter().map(ArgSource::Expr).collect();
                self.emit_call_with_sources(&lbl, &sources)
            }
            _ if self.func_param_counts.contains_key(callee) => {
                let lbl = fn_label(callee);
                let sources: Vec<ArgSource> = args.iter().map(ArgSource::Expr).collect();
                self.emit_call_with_sources(&lbl, &sources)
            }
            _ => Err(format!(
                "¡No puedor! La función '{callee}' no está soportada en --target chpu."
            )),
        }
    }

    fn emit_method_call(
        &mut self,
        object: &Expr,
        method: &str,
        args: &[Expr],
    ) -> Result<(), String> {
        if matches!(object.kind, ExprKind::SuperRef) {
            let cur_cls = self.current_class.clone().ok_or_else(|| {
                "¡No puedor! 'paparl' fuera de una clase en --target chpu.".to_string()
            })?;
            let parent_name = self
                .type_info
                .classes
                .get(&cur_cls)
                .and_then(|c| c.parent.clone())
                .ok_or_else(|| {
                    format!("¡No puedor! La clase '{cur_cls}' no tiene padre 'paparl'.")
                })?;

            if method == "parirl" {
                let has_ctor = self
                    .classes_by_name
                    .get(&parent_name)
                    .is_some_and(|c| c.constructor.is_some());
                if !has_ctor {
                    return Ok(());
                }
                let lbl = method_label(&parent_name, "parirl");
                let mut sources = Vec::with_capacity(1 + args.len());
                sources.push(ArgSource::SelfSlot);
                sources.extend(args.iter().map(ArgSource::Expr));
                return self.emit_call_with_sources(&lbl, &sources);
            }

            let def_cls = self
                .type_info
                .classes
                .get(&parent_name)
                .and_then(|p| p.methods.get(method))
                .map(|(_, _, d)| d.clone())
                .ok_or_else(|| {
                    format!(
                        "¡No puedor! Método '{method}' no encontrado en la clase padre '{parent_name}'."
                    )
                })?;
            let lbl = method_label(&def_cls, method);
            let mut sources = Vec::with_capacity(1 + args.len());
            sources.push(ArgSource::SelfSlot);
            sources.extend(args.iter().map(ArgSource::Expr));
            return self.emit_call_with_sources(&lbl, &sources);
        }

        let obj_ty = self.expr_type(object);
        let Type::Class(cls_name) = obj_ty else {
            return Err(format!(
                "¡No puedor! Llamada al método '{method}' sobre tipo '{}' no soportada en --target chpu.",
                obj_ty.display_name()
            ));
        };
        let def_cls = self
            .type_info
            .classes
            .get(&cls_name)
            .and_then(|c| c.methods.get(method))
            .map(|(_, _, d)| d.clone())
            .ok_or_else(|| {
                format!("¡No puedor! Método '{method}' no encontrado en '{cls_name}'.")
            })?;

        let target_lbl = if self.has_overriding_subclass(&cls_name, method, &def_cls) {
            self.needed_dispatchers
                .insert((cls_name.clone(), method.to_string()));
            disp_label(&cls_name, method)
        } else {
            method_label(&def_cls, method)
        };

        let mut sources = Vec::with_capacity(1 + args.len());
        sources.push(ArgSource::Expr(object));
        sources.extend(args.iter().map(ArgSource::Expr));
        self.emit_call_with_sources(&target_lbl, &sources)
    }

    fn emit_jarl(&mut self, args: &[Expr]) -> Result<(), String> {
        if args.len() != 1 {
            return Err("¡No puedor! 'jarl' requiere exactamente 1 argumento.".to_string());
        }
        let arg = &args[0];
        if let Some(const_str) = try_eval_const_string(arg) {
            for &byte in const_str.as_bytes() {
                let _ = writeln!(self.out, "    LI $t0, {byte}");
                self.out.push_str("    JARLC $t0\n");
            }
            self.out.push_str("    LI $t0, 10\n");
            self.out.push_str("    JARLC $t0\n");
            return Ok(());
        }

        let arg_ty = self.expr_type(arg);
        match arg_ty {
            Type::Enterorl | Type::Booleanorl => {
                self.emit_expr(arg)?;
                self.out.push_str("    JARL $v0\n");
                Ok(())
            }
            Type::Decimarl => {
                self.emit_expr(arg)?;
                self.emit_q16_to_int_in_v0();
                self.out.push_str("    JARL $v0\n");
                Ok(())
            }
            Type::Textorl => {
                self.emit_expr(arg)?;
                self.out.push_str("    MOVERL $a0, $v0\n");
                self.out.push_str("    ALATAQUERL __chpu_print_str\n");
                Ok(())
            }
            other => Err(format!(
                "¡No puedor! 'jarl' con expresiones de tipo '{}' no está soportado en --target chpu.",
                other.display_name()
            )),
        }
    }

    fn emit_a_decimarl(&mut self, args: &[Expr]) -> Result<(), String> {
        if args.len() != 1 {
            return Err("¡No puedor! 'a_decimarl' requiere exactamente 1 argumento.".to_string());
        }
        let arg_ty = self.expr_type(&args[0]);
        self.emit_expr(&args[0])?;
        match arg_ty {
            Type::Enterorl => {
                self.out.push_str("    DESPLIZQ $v0, $v0, 16\n");
                Ok(())
            }
            Type::Decimarl => Ok(()),
            other => Err(format!(
                "¡No puedor! 'a_decimarl' sobre tipo '{}' no está soportado en --target chpu.",
                other.display_name()
            )),
        }
    }

    fn emit_a_enterorl(&mut self, args: &[Expr]) -> Result<(), String> {
        if args.len() != 1 {
            return Err("¡No puedor! 'a_enterorl' requiere exactamente 1 argumento.".to_string());
        }
        let arg_ty = self.expr_type(&args[0]);
        self.emit_expr(&args[0])?;
        match arg_ty {
            Type::Decimarl => {
                self.emit_q16_to_int_in_v0();
                Ok(())
            }
            Type::Enterorl => Ok(()),
            other => Err(format!(
                "¡No puedor! 'a_enterorl' sobre tipo '{}' no está soportado en --target chpu.",
                other.display_name()
            )),
        }
    }

    fn emit_q16_to_int_in_v0(&mut self) {
        let neg_lbl = self.next_label("fp2i_neg");
        let end_lbl = self.next_label("fp2i_end");
        self.out.push_str("    MENORL $t0, $v0, $r0\n");
        let _ = writeln!(self.out, "    SINORL $t0, $r0, {neg_lbl}");
        self.out.push_str("    DESPLDER $v0, $v0, 16\n");
        let _ = writeln!(self.out, "    SALTARL {end_lbl}");
        let _ = writeln!(self.out, "{neg_lbl}:");
        self.out.push_str("    NEGARL $v0, $v0\n");
        self.out.push_str("    DESPLDER $v0, $v0, 16\n");
        self.out.push_str("    NEGARL $v0, $v0\n");
        let _ = writeln!(self.out, "{end_lbl}:");
    }

    fn emit_a_textorl(&mut self, args: &[Expr]) -> Result<(), String> {
        if args.len() != 1 {
            return Err("¡No puedor! 'a_textorl' requiere exactamente 1 argumento.".to_string());
        }
        let arg_ty = self.expr_type(&args[0]);
        self.emit_expr(&args[0])?;
        match arg_ty {
            Type::Enterorl => {
                self.out.push_str("    MOVERL $a0, $v0\n");
                self.out.push_str("    ALATAQUERL __chpu_int_to_str\n");
                Ok(())
            }
            Type::Decimarl => {
                self.out.push_str("    MOVERL $a0, $v0\n");
                self.out.push_str("    ALATAQUERL __chpu_fp_to_str\n");
                Ok(())
            }
            Type::Booleanorl => {
                let sirl_addr = self.intern_string("sirl");
                let norl_addr = self.intern_string("norl");
                let false_lbl = self.next_label("bool_str_false");
                let end_lbl = self.next_label("bool_str_end");
                let _ = writeln!(self.out, "    TEDACUEN $v0, $r0, {false_lbl}");
                let _ = writeln!(self.out, "    LI $v0, {sirl_addr}");
                let _ = writeln!(self.out, "    SALTARL {end_lbl}");
                let _ = writeln!(self.out, "{false_lbl}:");
                let _ = writeln!(self.out, "    LI $v0, {norl_addr}");
                let _ = writeln!(self.out, "{end_lbl}:");
                Ok(())
            }
            Type::Textorl => Ok(()),
            other => Err(format!(
                "¡No puedor! 'a_textorl' sobre tipo '{}' no está soportado en --target chpu.",
                other.display_name()
            )),
        }
    }

    fn emit_largorl(&mut self, args: &[Expr]) -> Result<(), String> {
        if args.len() != 1 {
            return Err("¡No puedor! 'largorl' requiere exactamente 1 argumento.".to_string());
        }
        let arg_ty = self.expr_type(&args[0]);
        match arg_ty {
            Type::Lista(_) | Type::Map(_, _) | Type::Textorl => {
                self.emit_expr(&args[0])?;
                self.out.push_str("    CARGARL $v0, 0($v0)\n");
                Ok(())
            }
            other => Err(format!(
                "¡No puedor! 'largorl' sobre tipo '{}' no está soportado en --target chpu.",
                other.display_name()
            )),
        }
    }

    fn emit_empujarl(&mut self, args: &[Expr]) -> Result<(), String> {
        if args.len() != 2 {
            return Err("¡No puedor! 'empujarl' requiere exactamente 2 argumentos.".to_string());
        }
        self.emit_expr(&args[0])?;
        self.out.push_str("    SUMARLI $sp, $sp, -4\n");
        self.out.push_str("    GUARDARL $v0, 0($sp)\n");
        self.emit_expr(&args[1])?;
        self.out.push_str("    MOVERL $a1, $v0\n");
        self.out.push_str("    CARGARL $a0, 0($sp)\n");
        self.out.push_str("    SUMARLI $sp, $sp, 4\n");
        self.out.push_str("    ALATAQUERL __chpu_list_push\n");
        Ok(())
    }

    fn emit_sacarl(&mut self, args: &[Expr]) -> Result<(), String> {
        if args.len() != 1 {
            return Err("¡No puedor! 'sacarl' requiere exactamente 1 argumento.".to_string());
        }
        self.emit_expr(&args[0])?;
        self.out.push_str("    MOVERL $a0, $v0\n");
        self.out.push_str("    ALATAQUERL __chpu_list_pop\n");
        Ok(())
    }

    fn emit_tiene_or_tienerl(&mut self, callee: &str, args: &[Expr]) -> Result<(), String> {
        if args.len() != 2 {
            return Err(format!(
                "¡No puedor! '{callee}' requiere exactamente 2 argumentos."
            ));
        }
        let first_ty = self.expr_type(&args[0]);
        match first_ty {
            Type::Map(k_ty, _) => {
                let is_str_key = i32::from(matches!(*k_ty, Type::Textorl));
                self.emit_expr(&args[0])?;
                self.out.push_str("    SUMARLI $sp, $sp, -4\n");
                self.out.push_str("    GUARDARL $v0, 0($sp)\n");
                self.emit_expr(&args[1])?;
                self.out.push_str("    MOVERL $a1, $v0\n");
                self.out.push_str("    CARGARL $a0, 0($sp)\n");
                self.out.push_str("    SUMARLI $sp, $sp, 4\n");
                let _ = writeln!(self.out, "    LI $a2, {is_str_key}");
                self.out.push_str("    ALATAQUERL __chpu_map_has\n");
                Ok(())
            }
            Type::Textorl if callee == "tienerl" => {
                self.emit_expr(&args[0])?;
                self.out.push_str("    SUMARLI $sp, $sp, -4\n");
                self.out.push_str("    GUARDARL $v0, 0($sp)\n");
                self.emit_expr(&args[1])?;
                self.out.push_str("    MOVERL $a1, $v0\n");
                self.out.push_str("    CARGARL $a0, 0($sp)\n");
                self.out.push_str("    SUMARLI $sp, $sp, 4\n");
                self.out.push_str("    ALATAQUERL __chpu_str_contains\n");
                Ok(())
            }
            other => Err(format!(
                "¡No puedor! '{callee}' sobre tipo '{}' no está soportado en --target chpu.",
                other.display_name()
            )),
        }
    }

    fn emit_quitarl(&mut self, args: &[Expr]) -> Result<(), String> {
        if args.len() != 2 {
            return Err("¡No puedor! 'quitarl' requiere exactamente 2 argumentos.".to_string());
        }
        let Type::Map(k_ty, _) = self.expr_type(&args[0]) else {
            return Err(
                "¡No puedor! 'quitarl' requiere un diccionario 'maparl' en --target chpu."
                    .to_string(),
            );
        };
        let is_str_key = i32::from(matches!(*k_ty, Type::Textorl));
        self.emit_expr(&args[0])?;
        self.out.push_str("    SUMARLI $sp, $sp, -4\n");
        self.out.push_str("    GUARDARL $v0, 0($sp)\n");
        self.emit_expr(&args[1])?;
        self.out.push_str("    MOVERL $a1, $v0\n");
        self.out.push_str("    CARGARL $a0, 0($sp)\n");
        self.out.push_str("    SUMARLI $sp, $sp, 4\n");
        let _ = writeln!(self.out, "    LI $a2, {is_str_key}");
        self.out.push_str("    ALATAQUERL __chpu_map_remove\n");
        Ok(())
    }

    fn emit_claves(&mut self, args: &[Expr]) -> Result<(), String> {
        if args.len() != 1 {
            return Err("¡No puedor! 'claves' requiere exactamente 1 argumento.".to_string());
        }
        self.emit_expr(&args[0])?;
        self.out.push_str("    MOVERL $a0, $v0\n");
        self.out.push_str("    ALATAQUERL __chpu_map_keys\n");
        Ok(())
    }

    fn emit_leer_mmio(&mut self, args: &[Expr]) -> Result<(), String> {
        if args.len() != 1 {
            return Err("¡No puedor! 'leer_mmio' requiere exactamente 1 argumento.".to_string());
        }
        self.emit_expr(&args[0])?;
        self.out.push_str("    CARGARL $v0, 0($v0)\n");
        Ok(())
    }

    fn emit_escribir_mmio(&mut self, args: &[Expr]) -> Result<(), String> {
        if args.len() != 2 {
            return Err(
                "¡No puedor! 'escribir_mmio' requiere exactamente 2 argumentos.".to_string(),
            );
        }
        self.emit_expr(&args[0])?;
        self.out.push_str("    SUMARLI $sp, $sp, -4\n");
        self.out.push_str("    GUARDARL $v0, 0($sp)\n");
        self.emit_expr(&args[1])?;
        self.out.push_str("    CARGARL $t0, 0($sp)\n");
        self.out.push_str("    SUMARLI $sp, $sp, 4\n");
        self.out.push_str("    GUARDARL $v0, 0($t0)\n");
        Ok(())
    }

    fn emit_call_with_sources(
        &mut self,
        target_lbl: &str,
        sources: &[ArgSource<'_>],
    ) -> Result<(), String> {
        let n = sources.len();
        // 1. Evaluar cada argumento de izquierda a derecha y hacer push en la pila
        for src in sources {
            match src {
                ArgSource::Expr(expr) => self.emit_expr(expr)?,
                ArgSource::SelfSlot => {
                    let off = slot_fp_offset(0);
                    let _ = writeln!(self.out, "    CARGARL $v0, {off}($fp)");
                }
                ArgSource::Slot(slot_idx) => {
                    let off = slot_fp_offset(*slot_idx);
                    let _ = writeln!(self.out, "    CARGARL $v0, {off}($fp)");
                }
            }
            self.out.push_str("    SUMARLI $sp, $sp, -4\n");
            self.out.push_str("    GUARDARL $v0, 0($sp)\n");
        }

        // 2. Pasar hasta 4 argumentos en $a0..$a3 y dejar cualquier argumento extra en pila
        if n > 0 && n <= 4 {
            for i in 0..n {
                let off = 4 * (n - 1 - i);
                let arg_reg = arg_reg_name(i);
                let _ = writeln!(self.out, "    CARGARL {arg_reg}, {off}($sp)");
            }
            let pop_bytes = 4 * n;
            let _ = writeln!(self.out, "    SUMARLI $sp, $sp, {pop_bytes}");
        } else if n > 4 {
            for i in 0..4 {
                let off = 4 * (n - 1 - i);
                let arg_reg = arg_reg_name(i);
                let _ = writeln!(self.out, "    CARGARL {arg_reg}, {off}($sp)");
            }
            // Desplazar los argumentos 4..n hacia arriba 16 bytes para liberar los huecos de $a0..$a3
            for k in 4..n {
                let src_off = 4 * (n - 1 - k);
                let dst_off = src_off + 16;
                let _ = writeln!(self.out, "    CARGARL $t0, {src_off}($sp)");
                let _ = writeln!(self.out, "    GUARDARL $t0, {dst_off}($sp)");
            }
            self.out.push_str("    SUMARLI $sp, $sp, 16\n");
        }

        let _ = writeln!(self.out, "    ALATAQUERL {target_lbl}");

        if n > 4 {
            let extra_bytes = 4 * (n - 4);
            let _ = writeln!(self.out, "    SUMARLI $sp, $sp, {extra_bytes}");
        }

        Ok(())
    }

    fn expr_type(&self, expr: &Expr) -> Type {
        let structural = match &expr.kind {
            ExprKind::IntLit(_) => Type::Enterorl,
            ExprKind::FloatLit(_) => Type::Decimarl,
            ExprKind::StringLit(_) => Type::Textorl,
            ExprKind::BoolLit(_) => Type::Booleanorl,
            ExprKind::SelfRef => self
                .current_class
                .as_ref()
                .map(|c| Type::Class(c.clone()))
                .unwrap_or(Type::Unknown),
            ExprKind::SuperRef => self
                .current_class
                .as_ref()
                .and_then(|c| self.type_info.classes.get(c))
                .and_then(|info| info.parent.as_ref())
                .map(|p| Type::Class(p.clone()))
                .unwrap_or(Type::Unknown),
            ExprKind::Ident(name) => self
                .lookup_var(name)
                .map(|(_, ty)| ty)
                .unwrap_or(Type::Unknown),
            ExprKind::FieldAccess { object, field, .. } => match self.expr_type(object) {
                Type::Class(cls_name) => self
                    .type_info
                    .classes
                    .get(&cls_name)
                    .and_then(|info| {
                        info.all_fields
                            .iter()
                            .find(|(fname, _)| fname == field)
                            .map(|(_, ty)| ty.clone())
                    })
                    .unwrap_or(Type::Unknown),
                _ => Type::Unknown,
            },
            ExprKind::MethodCall { object, method, .. } => {
                if matches!(object.kind, ExprKind::SuperRef) {
                    if method == "parirl" {
                        Type::Nadarl
                    } else {
                        self.current_class
                            .as_ref()
                            .and_then(|c| self.type_info.classes.get(c))
                            .and_then(|info| info.parent.as_ref())
                            .and_then(|p| self.type_info.classes.get(p))
                            .and_then(|pinfo| pinfo.methods.get(method))
                            .map(|(_, ret_ty, _)| ret_ty.clone())
                            .unwrap_or(Type::Unknown)
                    }
                } else {
                    match self.expr_type(object) {
                        Type::Class(cls_name) => self
                            .type_info
                            .classes
                            .get(&cls_name)
                            .and_then(|info| info.methods.get(method))
                            .map(|(_, ret_ty, _)| ret_ty.clone())
                            .unwrap_or(Type::Unknown),
                        _ => Type::Unknown,
                    }
                }
            }
            ExprKind::Call { callee, args, .. } => match callee.as_str() {
                "jarl" | "escribir_mmio" | "empujarl" | "quitarl" => Type::Nadarl,
                "leer_mmio" | "a_enterorl" | "largorl" | "tiempo_ms" => Type::Enterorl,
                "a_decimarl" => Type::Decimarl,
                "a_textorl" | "escucharl" | "leer_ficherorl" | "entornorl" | "reemplazarl"
                | "recortarl" | "granderl" | "chicorl" => Type::Textorl,
                "tiene" | "tienerl" | "existe_ficherorl" => Type::Booleanorl,
                "sacarl" => args
                    .first()
                    .and_then(|a| match self.expr_type(a) {
                        Type::Lista(inner) => Some(*inner),
                        _ => None,
                    })
                    .unwrap_or(Type::Unknown),
                "claves" => args
                    .first()
                    .and_then(|a| match self.expr_type(a) {
                        Type::Map(k, _) => Some(Type::Lista(k)),
                        _ => None,
                    })
                    .unwrap_or(Type::Unknown),
                "traepacarl" | "partirl" => Type::Lista(Box::new(Type::Textorl)),
                _ if self.type_info.classes.contains_key(callee) => Type::Class(callee.clone()),
                _ => self
                    .type_info
                    .functions
                    .get(callee)
                    .map(|sig| sig.return_type.clone())
                    .unwrap_or(Type::Unknown),
            },
            ExprKind::Index { object, .. } => match self.expr_type(object) {
                Type::Lista(inner) => *inner,
                Type::Map(_, val) => *val,
                _ => Type::Unknown,
            },
            ExprKind::Unary { op, operand } => match op {
                UnaryOp::Not => Type::Booleanorl,
                UnaryOp::Neg => self.expr_type(operand),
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
                    if lt != Type::Unknown {
                        lt
                    } else {
                        self.expr_type(right)
                    }
                }
            },
            ExprKind::ListLit(elems) => {
                let mut elem_ty = Type::Unknown;
                for elem in elems {
                    let t = self.expr_type(elem);
                    elem_ty = self.common_type(&elem_ty, &t);
                }
                if elem_ty != Type::Unknown {
                    Type::Lista(Box::new(elem_ty))
                } else {
                    Type::Unknown
                }
            }
            ExprKind::MapLit(pairs) => {
                let mut k_ty = Type::Unknown;
                let mut v_ty = Type::Unknown;
                for (k, v) in pairs {
                    let kt = self.expr_type(k);
                    let vt = self.expr_type(v);
                    k_ty = self.common_type(&k_ty, &kt);
                    v_ty = self.common_type(&v_ty, &vt);
                }
                if k_ty != Type::Unknown && v_ty != Type::Unknown {
                    Type::Map(Box::new(k_ty), Box::new(v_ty))
                } else {
                    Type::Unknown
                }
            }
        };

        if structural != Type::Unknown {
            structural
        } else {
            self.type_info
                .expr_types
                .get(&(expr.span.start, expr.span.end))
                .cloned()
                .unwrap_or(Type::Unknown)
        }
    }

    fn common_type(&self, a: &Type, b: &Type) -> Type {
        if a == b {
            return a.clone();
        }
        if *a == Type::Unknown {
            return b.clone();
        }
        if *b == Type::Unknown {
            return a.clone();
        }
        match (a, b) {
            (Type::Class(ca), Type::Class(cb)) => {
                let mut ancestors_a = Vec::new();
                let mut cur = Some(ca.as_str());
                let mut depth = 0;
                while let Some(name) = cur {
                    ancestors_a.push(name);
                    cur = self
                        .type_info
                        .classes
                        .get(name)
                        .and_then(|c| c.parent.as_deref());
                    depth += 1;
                    if depth > self.type_info.classes.len() {
                        break;
                    }
                }
                let mut cur_b = Some(cb.as_str());
                let mut depth_b = 0;
                while let Some(name) = cur_b {
                    if ancestors_a.contains(&name) {
                        return Type::Class(name.to_string());
                    }
                    cur_b = self
                        .type_info
                        .classes
                        .get(name)
                        .and_then(|c| c.parent.as_deref());
                    depth_b += 1;
                    if depth_b > self.type_info.classes.len() {
                        break;
                    }
                }
                Type::Unknown
            }
            _ => Type::Unknown,
        }
    }
}

fn try_eval_const_string(expr: &Expr) -> Option<String> {
    match &expr.kind {
        ExprKind::StringLit(s) => Some(s.clone()),
        ExprKind::Binary {
            op: BinOp::Add,
            left,
            right,
        } => {
            let mut l = try_eval_const_string(left)?;
            let r = try_eval_const_string(right)?;
            l.push_str(&r);
            Some(l)
        }
        _ => None,
    }
}

fn ensure_chpu_value_type(ty: &Type, context: &str) -> Result<(), String> {
    match ty {
        Type::Enterorl | Type::Decimarl | Type::Booleanorl | Type::Textorl | Type::Class(_) => {
            Ok(())
        }
        Type::Lista(inner) => ensure_chpu_value_type(inner, context),
        Type::Map(k, v) => {
            ensure_chpu_value_type(k, context)?;
            ensure_chpu_value_type(v, context)
        }
        other => Err(format!(
            "¡No puedor! El tipo '{}' en {context} no está soportado en --target chpu.",
            other.display_name()
        )),
    }
}

fn ensure_chpu_return_type(ty: &Type, fn_name: &str) -> Result<(), String> {
    match ty {
        Type::Nadarl => Ok(()),
        other => ensure_chpu_value_type(other, &format!("el retorno de '{fn_name}'")),
    }
}

fn slot_fp_offset(slot_idx: usize) -> i32 {
    -(12 + 4 * slot_idx as i32)
}

fn arg_reg_name(idx: usize) -> &'static str {
    match idx {
        0 => "$a0",
        1 => "$a1",
        2 => "$a2",
        3 => "$a3",
        _ => unreachable!("solo $a0..$a3"),
    }
}

fn sanitize_ident(name: &str) -> String {
    if name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        name.to_string()
    } else {
        let mut out = String::with_capacity(name.len());
        for ch in name.chars() {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                out.push(ch);
            } else {
                let _ = write!(out, "_u{:x}_", ch as u32);
            }
        }
        out
    }
}

fn fn_label(name: &str) -> String {
    format!("fn_{}", sanitize_ident(name))
}

fn ctor_label(cls: &str) -> String {
    format!("ctor_{}", sanitize_ident(cls))
}

fn method_label(cls: &str, method: &str) -> String {
    format!("cls_{}__{}", sanitize_ident(cls), sanitize_ident(method))
}

fn disp_label(cls: &str, method: &str) -> String {
    format!("disp_{}__{}", sanitize_ident(cls), sanitize_ident(method))
}

#[cfg(test)]
mod tests {
    use crate::compile_to_chpu;

    #[test]
    fn compiles_recursive_fibonacci_to_chpu() {
        let src = r#"
pecador fibonacci(n: enterorl) -> enterorl {
    tedacuen (n <= 1) {
        taluegolucas n;
    }
    taluegolucas fibonacci(n - 1) + fibonacci(n - 2);
}

pecador principal() -> enterorl {
    jarl(fibonacci(10));
    taluegolucas 0;
}
"#;
        let asm = compile_to_chpu("fib.cqt", src).expect("fibonacci debe compilar a ChPU");
        assert!(asm.contains("_start:\n    ALATAQUERL __chpu_init_runtime\n    ALATAQUERL fn_principal\n    QUIETORL"));
        assert!(asm.contains("fn_fibonacci:"));
        assert!(asm.contains("ALATAQUERL fn_fibonacci"));
        assert!(asm.contains("TALUEGOLUCAS $ra"));
        assert!(asm.contains("JARL $v0"));
        assert!(asm.contains("QUIETORL"));
    }

    #[test]
    fn compiles_fizzbuzz_example_to_chpu() {
        let src = include_str!("../../examples/fizzbuzz.cqt");
        let asm = compile_to_chpu("examples/fizzbuzz.cqt", src)
            .expect("examples/fizzbuzz.cqt debe compilar a ChPU");
        assert!(asm.contains("_start:\n    ALATAQUERL __chpu_init_runtime\n    ALATAQUERL fn_principal\n    QUIETORL"));
        assert!(asm.contains("fn_fizzbuzz:"));
        assert!(asm.contains("MODURL"));
        assert!(asm.contains("JARLC $t0"));
        assert!(asm.contains("JARL $v0"));
        assert!(asm.contains("QUIETORL"));
    }

    #[test]
    fn compiles_hola_example_to_chpu() {
        let src = include_str!("../../examples/hola.cqt");
        let asm = compile_to_chpu("examples/hola.cqt", src)
            .expect("examples/hola.cqt debe compilar a ChPU");
        assert!(asm.contains("JARLC $t0"));
        assert!(asm.contains("LI $t0, 10"));
        assert!(asm.contains("QUIETORL"));
    }

    #[test]
    fn supports_operators_loops_shadowing_and_many_params() {
        let src = r#"
pecador suma6(a: enterorl, b: enterorl, c: enterorl, d: enterorl, e: enterorl, f: enterorl) -> enterorl {
    taluegolucas a + b + c + d + e + f;
}

pecador principal() -> enterorl {
    fistro x = 10;
    fistro flag = !(x < 5) && (x >= 10 || x == 0);
    tedacuen (flag) {
        fistro x = -3;
        fistro i = 0;
        kandemor (i < 5) {
            i = i + 1;
            tedacuen (i == 2) {
                siguejarl;
            }
            tedacuen (i == 4) {
                quietorl;
            }
            x = x + i;
        }
        jarl(x);
    }
    jarl(suma6(1, 2, 3, 4, 5, 6));
    taluegolucas 0;
}
"#;
        let asm = compile_to_chpu("ops.cqt", src).expect("debe compilar operadores y >4 params");
        assert!(asm.contains("NEGARL $v0, $v0"));
        assert!(asm.contains("ALATAQUERL fn_suma6"));
        assert!(asm.contains("SUMARLI $sp, $sp, 8"));
        assert!(asm.contains("CARGARL $t0, 4($fp)"));
        assert!(asm.contains("CARGARL $t0, 0($fp)"));
    }

    #[test]
    fn rejects_unsupported_features_with_clear_error() {
        let extern_src = r#"
externorl pecador puts(s: textorl) -> enterorl;

pecador principal() -> enterorl {
    taluegolucas 0;
}
"#;
        let err = compile_to_chpu("extern.cqt", extern_src).expect_err("externorl debe fallar");
        assert!(err.contains("--target chpu"));

        let throw_src = r#"
pecador principal() -> enterorl {
    nopuedor("fallo");
    taluegolucas 0;
}
"#;
        let err = compile_to_chpu("throw.cqt", throw_src).expect_err("nopuedor debe fallar");
        assert!(err.contains("--target chpu"));

        let try_src = r#"
pecador principal() -> enterorl {
    alataquerl {
        jarl(1);
    } cuidadorl (e) {
        jarl(2);
    }
    taluegolucas 0;
}
"#;
        let err = compile_to_chpu("try.cqt", try_src).expect_err("alataquerl debe fallar");
        assert!(err.contains("--target chpu"));
    }

    #[test]
    fn compiles_mmio_primitives_to_chpu() {
        let src = r#"
pecador principal() -> enterorl {
    fistro base = 536870912;
    fistro estado = leer_mmio(base + 4);
    escribir_mmio(base + 8, estado + 1);
    taluegolucas 0;
}
"#;
        let asm = compile_to_chpu("mmio.cqt", src).expect("MMIO debe compilar a ChPU");
        assert!(asm.contains("CARGARL $v0, 0($v0)"));
        assert!(asm.contains("SUMARLI $sp, $sp, -4"));
        assert!(asm.contains("GUARDARL $v0, 0($sp)"));
        assert!(asm.contains("CARGARL $t0, 0($sp)"));
        assert!(asm.contains("SUMARLI $sp, $sp, 4"));
        assert!(asm.contains("GUARDARL $v0, 0($t0)"));
    }

    #[test]
    fn compiles_decimarl_q16_16_operations_and_conversions() {
        let src = r#"
pecador principal() -> enterorl {
    fistro a: decimarl = 1.5;
    fistro b: decimarl = a_decimarl(2);
    fistro suma = a + b;
    fistro resta = b - a;
    fistro prod = a * b;
    fistro divi = b / a;
    fistro neg = -prod;
    tedacuen (suma < divi) {
        jarl(a_enterorl(neg));
    } sinorl {
        jarl(a_enterorl(resta));
    }
    taluegolucas 0;
}
"#;
        let asm = compile_to_chpu("fp.cqt", src).expect("decimarl Q16.16 debe compilar a ChPU");
        assert!(asm.contains("LI $v0, 98304"));
        assert!(asm.contains("DESPLIZQ $v0, $v0, 16"));
        assert!(asm.contains("ALATAQUERL __chpu_fp_mul"));
        assert!(asm.contains("ALATAQUERL __chpu_fp_div"));
        assert!(asm.contains("DESPLDER $v0, $v0, 16"));
        assert!(asm.contains("__chpu_fp_mul:"));
        assert!(asm.contains("__chpu_fp_div:"));
    }

    #[test]
    fn compiles_classes_inheritance_and_polymorphism_to_chpu() {
        let src = r#"
condemor Entidad {
    x: enterorl;
    y: enterorl;

    parirl(yorl, x: enterorl, y: enterorl) {
        yorl.x = x;
        yorl.y = y;
    }

    pecador mover(yorl, dx: enterorl) -> enterorl {
        yorl.x = yorl.x + dx;
        taluegolucas yorl.x;
    }
}

condemor Jugador paparl Entidad {
    vida: enterorl;

    parirl(yorl, x: enterorl, y: enterorl, vida: enterorl) {
        paparl.parirl(x, y);
        yorl.vida = vida;
    }

    pecador mover(yorl, dx: enterorl) -> enterorl {
        fistro nx = paparl.mover(dx * 2);
        taluegolucas nx + yorl.vida;
    }
}

pecador avanzar(e: Entidad) -> enterorl {
    taluegolucas e.mover(3);
}

pecador principal() -> enterorl {
    fistro j = Jugador(10, 20, 5);
    j.y = 30;
    jarl(avanzar(j));
    taluegolucas 0;
}
"#;
        let asm = compile_to_chpu("oop.cqt", src).expect("clases POO deben compilar a ChPU");
        assert!(asm.contains("cls_Entidad__parirl:"));
        assert!(asm.contains("ctor_Entidad:"));
        assert!(asm.contains("cls_Entidad__mover:"));
        assert!(asm.contains("cls_Jugador__parirl:"));
        assert!(asm.contains("ctor_Jugador:"));
        assert!(asm.contains("cls_Jugador__mover:"));
        assert!(asm.contains("disp_Entidad__mover:"));
        assert!(asm.contains("ALATAQUERL ctor_Jugador"));
        assert!(asm.contains("ALATAQUERL cls_Entidad__parirl"));
        assert!(asm.contains("ALATAQUERL cls_Entidad__mover"));
        assert!(asm.contains("ALATAQUERL disp_Entidad__mover"));
        assert!(asm.contains("GUARDARL $v0, 8($t0)"));

        let clases_src = include_str!("../../examples/clases.cqt");
        let clases_asm =
            compile_to_chpu("examples/clases.cqt", clases_src).expect("examples/clases.cqt debe compilar a ChPU");
        assert!(clases_asm.contains("disp_Animal__hablar:"));
    }

    #[test]
    fn compiles_lists_and_grijander_with_break_continue_to_chpu() {
        let src = r#"
pecador principal() -> enterorl {
    fistro xs: [enterorl] = [];
    empujarl(xs, 10);
    empujarl(xs, 20);
    empujarl(xs, 30);
    xs[1] = 25;
    fistro suma = 0;
    grijander (v en xs) {
        tedacuen (v == 25) {
            siguejarl;
        }
        tedacuen (v == 30) {
            quietorl;
        }
        suma = suma + v;
    }
    fistro ultimo = sacarl(xs);
    jarl(largorl(xs) + suma + ultimo + xs[0]);
    taluegolucas 0;
}
"#;
        let asm = compile_to_chpu("lists.cqt", src).expect("listas y grijander deben compilar");
        assert!(asm.contains("ALATAQUERL __chpu_list_new"));
        assert!(asm.contains("ALATAQUERL __chpu_list_push"));
        assert!(asm.contains("ALATAQUERL __chpu_list_pop"));
        assert!(asm.contains("CARGARL $v0, 0($v0)"));
        assert!(asm.contains("L_for_cond_"));
        assert!(asm.contains("L_for_cont_"));
        assert!(asm.contains("L_for_end_"));
    }

    #[test]
    fn compiles_maps_with_textorl_and_enterorl_keys_to_chpu() {
        let src = r#"
pecador principal() -> enterorl {
    fistro m_str: maparl[textorl, enterorl] = maparl("uno": 1, "dos": 2);
    m_str["tres"] = 3;
    fistro m_int: maparl[enterorl, enterorl] = maparl(10: 100);
    m_int[20] = 200;
    tedacuen (tiene(m_str, "dos") && tiene(m_int, 10)) {
        jarl(m_str["tres"] + m_int[20]);
    }
    taluegolucas 0;
}
"#;
        let asm = compile_to_chpu("maps.cqt", src).expect("mapas deben compilar a ChPU");
        assert!(asm.contains("ALATAQUERL __chpu_map_new"));
        assert!(asm.contains("ALATAQUERL __chpu_map_set"));
        assert!(asm.contains("ALATAQUERL __chpu_map_get"));
        assert!(asm.contains("ALATAQUERL __chpu_map_has"));
        assert!(asm.contains("LI $a3, 1"));
        assert!(asm.contains("LI $a3, 0"));
        assert!(asm.contains("LI $a2, 1"));
        assert!(asm.contains("LI $a2, 0"));
    }

    #[test]
    fn compiles_textorl_literals_concat_eq_a_textorl_and_dynamic_jarl() {
        let src = r#"
exportarl pecador saludar(n: enterorl, ok: booleanorl) -> textorl {
    fistro s = "n=" + a_textorl(n) + ",ok=" + a_textorl(ok);
    taluegolucas s;
}

pecador principal() -> enterorl {
    fistro msg = saludar(42, sirl);
    tedacuen (msg == "n=42,ok=sirl") {
        jarl(msg);
    }
    jarl(largorl(msg));
    taluegolucas 0;
}
"#;
        let asm = compile_to_chpu("text.cqt", src).expect("textorl y exportarl deben compilar");
        assert!(asm.contains("fn_saludar:"));
        assert!(asm.contains("ALATAQUERL __chpu_int_to_str"));
        assert!(asm.contains("ALATAQUERL __chpu_str_concat"));
        assert!(asm.contains("ALATAQUERL __chpu_str_eq"));
        assert!(asm.contains("ALATAQUERL __chpu_print_str"));
        assert!(asm.contains("__chpu_init_runtime:"));
        assert!(asm.contains("LI $t0, 256"));
    }

    #[test]
    fn compiles_multifile_imports_without_span_collisions() {
        let tmp = std::env::temp_dir().join(format!("cqt_chpu_span_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let entidad_cqt = tmp.join("entidad.cqt");
        std::fs::write(
            &entidad_cqt,
            r#"
condemor Entidad {
    flash_t: enterorl;
    parirl(yorl, t: enterorl) {
        yorl.flash_t = t;
    }
    pecador leer_flash(yorl) -> enterorl {
        taluegolucas yorl.flash_t;
    }
}
"#,
        )
        .unwrap();

        let flags_cqt = tmp.join("flags.cqt");
        std::fs::write(
            &flags_cqt,
            r#"
pecador siempre_sirl() -> booleanorl {
    fistro ok = sirl;
    fistro tmp = ok && norl;
    taluegolucas !tmp && ok;
}
"#,
        )
        .unwrap();

        let main_cqt = tmp.join("main.cqt");
        std::fs::write(
            &main_cqt,
            r#"
importarl "entidad.cqt";
importarl "flags.cqt";

pecador principal() -> enterorl {
    fistro e = Entidad(7);
    fistro v = e.leer_flash();
    tedacuen (siempre_sirl()) {
        jarl(v);
    }
    taluegolucas 0;
}
"#,
        )
        .unwrap();

        let out_chasm = tmp.join("main.chasm");
        crate::build_chpu_file(&main_cqt, Some(&out_chasm))
            .expect("multi-archivo con spans solapados debe compilar a ChPU");
        let asm = std::fs::read_to_string(&out_chasm).unwrap();
        assert!(asm.contains("cls_Entidad__parirl:"));
        assert!(asm.contains("cls_Entidad__leer_flash:"));
        assert!(asm.contains("fn_siempre_sirl:"));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
