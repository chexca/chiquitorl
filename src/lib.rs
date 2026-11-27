pub mod ast;
pub mod codegen;
pub mod diagnostic;
pub mod driver;
pub mod lexer;
pub mod loader;
pub mod parser;
pub mod sema;
pub mod span;

use std::fs;
use std::path::{Path, PathBuf};

use crate::ast::Program;
use crate::sema::TypeInfo;
use crate::span::SourceFile;

/// Ejecuta lexing, parsing y análisis semántico sobre código fuente ChiquitoRL.
pub fn check_source(source_name: &str, source: &str) -> Result<(Program, TypeInfo), String> {
    let file = SourceFile::new(source_name, source);

    let tokens = lexer::tokenize(source).map_err(|diags| diagnostic::render_all(&diags, &file))?;
    let program = parser::parse(&tokens).map_err(|diags| diagnostic::render_all(&diags, &file))?;
    let type_info =
        sema::check(&program).map_err(|diags| diagnostic::render_all(&diags, &file))?;

    Ok((program, type_info))
}

/// Compila código fuente ChiquitoRL a código C11.
pub fn compile_to_c(source_name: &str, source: &str) -> Result<String, String> {
    let (program, type_info) = check_source(source_name, source)?;
    Ok(codegen::generate_c(&program, &type_info, source_name))
}

/// Compila código fuente ChiquitoRL a ensamblador `.chasm` para la CPU ChPU (32 bits).
pub fn compile_to_chpu(source_name: &str, source: &str) -> Result<String, String> {
    let (program, type_info) = check_source(source_name, source)?;
    codegen::generate_chpu(&program, &type_info, source_name)
}

/// Comprueba un archivo `.cqt` (y sus módulos importados) sin generar binario.
pub fn check_file(input: &Path) -> Result<(), String> {
    let (program, file) = loader::load_program_with_imports(input)?;
    let _ = sema::check(&program).map_err(|diags| diagnostic::render_all(&diags, &file))?;
    Ok(())
}

/// Compila un archivo `.cqt` (y sus módulos importados) a un binario nativo (y opcionalmente emite el `.c`).
pub fn build_file(
    input: &Path,
    output: Option<&Path>,
    emit_c: bool,
    cc: Option<&str>,
    link_libs: &[String],
) -> Result<PathBuf, String> {
    let c_code = compile_file_to_c(input)?;

    let raw_output = match output {
        Some(p) => p.to_path_buf(),
        None => input.with_extension(""),
    };

    if emit_c {
        let c_path = match output {
            Some(p) => p.with_extension("c"),
            None => input.with_extension("c"),
        };
        write_output_file(&c_path, &c_code)?;
    }

    driver::compile_c(&c_code, &raw_output, cc, link_libs)
}

/// Compila un archivo `.cqt` (y sus módulos importados) a ensamblador `.chasm` de la CPU ChPU.
pub fn build_chpu_file(input: &Path, output: Option<&Path>) -> Result<PathBuf, String> {
    let (program, file) = loader::load_program_with_imports(input)?;
    let type_info = sema::check(&program).map_err(|diags| diagnostic::render_all(&diags, &file))?;
    let chasm_code = codegen::generate_chpu(&program, &type_info, &file.name)?;

    let out_path = match output {
        Some(p) => p.to_path_buf(),
        None => input.with_extension("chasm"),
    };

    write_output_file(&out_path, &chasm_code)?;
    Ok(out_path)
}

/// Compila un archivo `.cqt` (y sus módulos importados) a una librería nativa (`.a` o compartida) y su cabecera `.h`.
pub fn build_library_file(
    input: &Path,
    output: Option<&Path>,
    emit_c: bool,
    cc: Option<&str>,
    link_libs: &[String],
) -> Result<(PathBuf, PathBuf), String> {
    let (program, file) = loader::load_program_with_imports(input)?;
    let type_info =
        sema::check_library(&program).map_err(|diags| diagnostic::render_all(&diags, &file))?;
    let c_code = codegen::generate_c_library(&program, &type_info, &file.name);

    let raw_output = match output {
        Some(p) => p.to_path_buf(),
        None => input.with_extension("a"),
    };

    let guard_base = raw_output
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("chiquito_lib");
    let guard_name = format!("{guard_base}_H");
    let header_code = codegen::generate_c_header(&program, &guard_name);

    if emit_c {
        let c_path = match output {
            Some(p) => p.with_extension("c"),
            None => input.with_extension("c"),
        };
        write_output_file(&c_path, &c_code)?;
    }

    driver::compile_c_lib(&c_code, &header_code, &raw_output, cc, link_libs)
}

/// Compila y ejecuta un archivo `.cqt` (y sus módulos importados), devolviendo su código de salida.
pub fn run_file(input: &Path, cc: Option<&str>, link_libs: &[String]) -> Result<i32, String> {
    let c_code = compile_file_to_c(input)?;
    driver::compile_and_run(&c_code, cc, link_libs)
}

fn write_output_file(out_path: &Path, contents: &str) -> Result<(), String> {
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "No se pudo crear el directorio para '{}': {e}",
                    out_path.display()
                )
            })?;
        }
    }
    fs::write(out_path, contents)
        .map_err(|e| format!("No se pudo escribir '{}': {e}", out_path.display()))
}

fn compile_file_to_c(input: &Path) -> Result<String, String> {
    let (program, file) = loader::load_program_with_imports(input)?;
    let type_info = sema::check(&program).map_err(|diags| diagnostic::render_all(&diags, &file))?;
    Ok(codegen::generate_c(&program, &type_info, &file.name))
}
