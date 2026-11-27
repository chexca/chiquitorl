use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::{ClassDecl, ExternDecl, FuncDecl, Program};
use crate::span::SourceFile;
use crate::{diagnostic, lexer, parser};

/// Carga un programa `.cqt` desde `root_path` resolviendo recursivamente sus `importarl`.
///
/// Los externs, clases y funciones de los módulos importados se anteponen a los del módulo raíz.
/// Si un módulo importado define `principal`, se omite para evitar colisiones con el raíz.
pub fn load_program_with_imports(root_path: &Path) -> Result<(Program, SourceFile), String> {
    let mut visited = HashSet::new();
    let mut externs = Vec::new();
    let mut classes = Vec::new();
    let mut functions = Vec::new();

    let root_file = load_module(
        root_path,
        true,
        &mut visited,
        &mut externs,
        &mut classes,
        &mut functions,
    )?;

    let program = Program {
        imports: Vec::new(),
        externs,
        classes,
        functions,
    };

    Ok((program, root_file))
}

fn load_module(
    path: &Path,
    is_root: bool,
    visited: &mut HashSet<PathBuf>,
    externs: &mut Vec<ExternDecl>,
    classes: &mut Vec<ClassDecl>,
    functions: &mut Vec<FuncDecl>,
) -> Result<SourceFile, String> {
    let source = fs::read_to_string(path).map_err(|e| {
        format!(
            "¡No puedor! No se pudo leer el archivo '{}': {e}",
            path.display()
        )
    })?;

    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !visited.insert(canonical) {
        return Ok(SourceFile::new(path.display().to_string(), source));
    }

    let source_file = SourceFile::new(path.display().to_string(), source);
    let tokens = lexer::tokenize(&source_file.source)
        .map_err(|diags| diagnostic::render_all(&diags, &source_file))?;
    let program = parser::parse(&tokens)
        .map_err(|diags| diagnostic::render_all(&diags, &source_file))?;

    let base_dir = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };

    for import in &program.imports {
        let rel = if import.path.ends_with(".cqt") {
            import.path.clone()
        } else {
            format!("{}.cqt", import.path)
        };
        let import_path = base_dir.join(rel);

        if let Ok(canon_import) = fs::canonicalize(&import_path) {
            if visited.contains(&canon_import) {
                continue;
            }
        }

        let _ = load_module(&import_path, false, visited, externs, classes, functions)?;
    }

    for ext in program.externs {
        let already_exists = externs.iter().any(|existing| {
            existing.name == ext.name
                && existing.return_type.ty == ext.return_type.ty
                && existing.params.len() == ext.params.len()
                && existing
                    .params
                    .iter()
                    .zip(ext.params.iter())
                    .all(|(a, b)| a.ty.ty == b.ty.ty)
        });
        if !already_exists {
            externs.push(ext);
        }
    }
    classes.extend(program.classes);
    if is_root {
        functions.extend(program.functions);
    } else {
        functions.extend(
            program
                .functions
                .into_iter()
                .filter(|func| func.name != "principal"),
        );
    }

    Ok(source_file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "chiquitorl_loader_test_{label}_{}_{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn loads_recursive_imports_and_omits_imported_principal() {
        let dir = make_temp_dir("recursive");
        let sub = dir.join("lib");
        fs::create_dir_all(&sub).expect("create sub");

        fs::write(
            sub.join("base.cqt"),
            r#"
pecador ayuda() -> enterorl {
    taluegolucas 40;
}

pecador principal() -> enterorl {
    taluegolucas 999;
}
"#,
        )
        .expect("write base");

        fs::write(
            sub.join("medio.cqt"),
            r#"
importarl "base";

pecador medio() -> enterorl {
    taluegolucas ayuda() + 2;
}
"#,
        )
        .expect("write medio");

        let root_path = dir.join("main.cqt");
        fs::write(
            &root_path,
            r#"
importarl "lib/medio.cqt";
importarl "lib/base.cqt";

pecador principal() -> enterorl {
    taluegolucas medio();
}
"#,
        )
        .expect("write main");

        let (program, root_file) = load_program_with_imports(&root_path).expect("load");
        assert_eq!(root_file.name, root_path.display().to_string());

        let fn_names: Vec<&str> = program.functions.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(fn_names, vec!["ayuda", "medio", "principal"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn handles_cyclic_imports_without_infinite_loop() {
        let dir = make_temp_dir("cycle");
        let a_path = dir.join("a.cqt");
        let b_path = dir.join("b.cqt");

        fs::write(
            &a_path,
            r#"
importarl "b";

pecador fn_a() -> enterorl {
    taluegolucas 1;
}

pecador principal() -> enterorl {
    taluegolucas fn_a();
}
"#,
        )
        .expect("write a");

        fs::write(
            &b_path,
            r#"
importarl "a.cqt";

pecador fn_b() -> enterorl {
    taluegolucas 2;
}
"#,
        )
        .expect("write b");

        let (program, _) = load_program_with_imports(&a_path).expect("load cycle");
        let fn_names: Vec<&str> = program.functions.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(fn_names, vec!["fn_b", "fn_a", "principal"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_diagnostic_with_imported_module_source_file() {
        let dir = make_temp_dir("diag");
        let bad_path = dir.join("malo.cqt");
        let root_path = dir.join("main.cqt");

        fs::write(&bad_path, "pecador roto( -> enterorl {}\n").expect("write bad");
        fs::write(
            &root_path,
            r#"
importarl "malo.cqt";

pecador principal() -> nadarl {}
"#,
        )
        .expect("write root");

        let err = load_program_with_imports(&root_path).expect_err("should fail");
        assert!(
            err.contains("malo.cqt"),
            "el diagnóstico debe mencionar el módulo importado: {err}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn combines_and_deduplicates_externs_across_imports() {
        let dir = make_temp_dir("externs");
        let mod_a = dir.join("a.cqt");
        let root_path = dir.join("main.cqt");

        fs::write(
            &mod_a,
            r#"
externorl pecador sqrt(x: decimarl) -> decimarl;
externorl pecador abs(x: enterorl) -> enterorl;

exportarl pecador doble(x: enterorl) -> enterorl {
    taluegolucas x * 2;
}
"#,
        )
        .expect("write a");

        fs::write(
            &root_path,
            r#"
importarl "a.cqt";

externorl pecador sqrt(x: decimarl) -> decimarl;
externorl pecador exit(code: enterorl);

pecador principal() -> enterorl {
    taluegolucas doble(21);
}
"#,
        )
        .expect("write root");

        let (program, _) = load_program_with_imports(&root_path).expect("load externs");
        let ext_names: Vec<&str> = program.externs.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(ext_names, vec!["sqrt", "abs", "exit"]);
        assert_eq!(program.functions.len(), 2);
        assert!(program.functions[0].is_exported);
        assert!(!program.functions[1].is_exported);

        let _ = fs::remove_dir_all(&dir);
    }
}
