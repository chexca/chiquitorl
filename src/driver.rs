use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::codegen::{RUNTIME_C, RUNTIME_H};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
struct CCompiler {
    program: String,
    extra_args: Vec<String>,
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn create(prefix: &str) -> Result<Self, String> {
        let base = std::env::temp_dir();
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);

        for _ in 0..64 {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = base.join(format!("{prefix}_{pid}_{nanos}_{seq}"));
            match fs::create_dir(&candidate) {
                Ok(()) => return Ok(Self { path: candidate }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(format!(
                        "¡No puedor! No se pudo crear el directorio temporal '{}': {e}",
                        candidate.display()
                    ));
                }
            }
        }

        Err("¡No puedor! No se pudo crear un directorio temporal único.".to_string())
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Añade `.exe` en Windows si la ruta de salida no tiene extensión.
pub fn normalize_output_path(path: &Path) -> PathBuf {
    if cfg!(windows) && path.extension().is_none() {
        let mut os = path.as_os_str().to_os_string();
        os.push(".exe");
        PathBuf::from(os)
    } else {
        path.to_path_buf()
    }
}

/// Añade `.a` si la ruta de salida de librería no tiene extensión.
pub fn normalize_lib_output_path(path: &Path) -> PathBuf {
    if path.extension().is_none() {
        let mut os = path.as_os_str().to_os_string();
        os.push(".a");
        PathBuf::from(os)
    } else {
        path.to_path_buf()
    }
}

fn is_shared_lib_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            e.eq_ignore_ascii_case("dll")
                || e.eq_ignore_ascii_case("so")
                || e.eq_ignore_ascii_case("dylib")
        })
}

fn resolve_abs_output(path: &Path) -> Result<PathBuf, String> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| format!("No se pudo obtener el directorio actual: {e}"))?
            .join(path)
    };
    if let Some(parent) = abs.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "No se pudo crear el directorio de salida '{}': {e}",
                    parent.display()
                )
            })?;
        }
    }
    Ok(abs)
}

fn write_temp_c_sources(temp_dir: &Path, c_source: &str) -> Result<(PathBuf, PathBuf), String> {
    let rt_h_path = temp_dir.join("chiquito_rt.h");
    let rt_c_path = temp_dir.join("chiquito_rt.c");
    let prog_c_path = temp_dir.join("program.c");

    fs::write(&rt_h_path, RUNTIME_H)
        .map_err(|e| format!("Error escribiendo chiquito_rt.h: {e}"))?;
    fs::write(&rt_c_path, RUNTIME_C)
        .map_err(|e| format!("Error escribiendo chiquito_rt.c: {e}"))?;
    fs::write(&prog_c_path, c_source)
        .map_err(|e| format!("Error escribiendo program.c: {e}"))?;

    Ok((prog_c_path, rt_c_path))
}

fn append_link_libs(cmd: &mut Command, link_libs: &[String]) {
    for lib in link_libs {
        let trimmed = lib.trim();
        let lib_name = trimmed.strip_prefix("-l").unwrap_or(trimmed);
        if !lib_name.is_empty() {
            cmd.arg(format!("-l{lib_name}"));
        }
    }
}

fn run_compiler_cmd(compiler: &CCompiler, cmd: &mut Command) -> Result<(), String> {
    let out = cmd.output().map_err(|e| {
        format!(
            "¡No puedor! Fallo al ejecutar el compilador C '{}': {e}",
            compiler.program
        )
    })?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        return Err(format!(
            "¡Fistro de compilación C! '{}' falló con código {:?}:\n{}{}",
            compiler.program,
            out.status.code(),
            stdout,
            stderr
        ));
    }

    Ok(())
}

/// Detecta el compilador C11 a utilizar o configura el indicado por `--cc`.
fn resolve_compiler(cc: Option<&str>) -> Result<CCompiler, String> {
    if let Some(raw) = cc {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("¡Cobarderl! El argumento de --cc no puede estar vacío.".to_string());
        }
        if trimmed == "zig" || trimmed == "zig cc" {
            return Ok(CCompiler {
                program: "zig".to_string(),
                extra_args: vec!["cc".to_string()],
            });
        }
        return Ok(CCompiler {
            program: trimmed.to_string(),
            extra_args: Vec::new(),
        });
    }

    let candidates: &[(&str, &[&str], &[&str])] = &[
        ("gcc", &["--version"], &[]),
        ("clang", &["--version"], &[]),
        ("zig", &["version"], &["cc"]),
        ("cc", &["--version"], &[]),
    ];

    for (prog, probe_args, extra) in candidates {
        let ok = Command::new(prog)
            .args(*probe_args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);

        if ok {
            return Ok(CCompiler {
                program: (*prog).to_string(),
                extra_args: extra.iter().map(|s| (*s).to_string()).collect(),
            });
        }
    }

    Err(
        "¡No puedor! No se encontró ningún compilador C11 en PATH (probados: gcc, clang, zig, cc). \
         Instala uno o indica su ruta con --cc <compilador>."
            .to_string(),
    )
}

/// Compila código C11 generado junto con el runtime embebido a un ejecutable nativo.
pub fn compile_c(
    c_source: &str,
    output: &Path,
    cc: Option<&str>,
    link_libs: &[String],
) -> Result<PathBuf, String> {
    let compiler = resolve_compiler(cc)?;
    let final_output = normalize_output_path(output);
    let abs_output = resolve_abs_output(&final_output)?;

    let temp = TempDirGuard::create("chiquitorl_build")?;
    let (prog_c_path, rt_c_path) = write_temp_c_sources(temp.path(), c_source)?;

    let mut cmd = Command::new(&compiler.program);
    cmd.args(&compiler.extra_args)
        .arg("-std=c11")
        .arg("-O2")
        .arg("-I")
        .arg(temp.path())
        .arg(&prog_c_path)
        .arg(&rt_c_path);

    append_link_libs(&mut cmd, link_libs);
    if cfg!(unix) {
        cmd.arg("-lm");
    }
    cmd.arg("-o").arg(&abs_output);

    run_compiler_cmd(&compiler, &mut cmd)?;
    Ok(final_output)
}

/// Compila código C11 generado junto con el runtime a una librería nativa (`.a` o `.dll`/`.so`/`.dylib`) y escribe su `.h`.
pub fn compile_c_lib(
    c_source: &str,
    header_source: &str,
    output: &Path,
    cc: Option<&str>,
    link_libs: &[String],
) -> Result<(PathBuf, PathBuf), String> {
    let compiler = resolve_compiler(cc)?;
    let final_output = normalize_lib_output_path(output);
    let abs_output = resolve_abs_output(&final_output)?;

    let temp = TempDirGuard::create("chiquitorl_lib")?;
    let (prog_c_path, rt_c_path) = write_temp_c_sources(temp.path(), c_source)?;

    if is_shared_lib_ext(&final_output) {
        let mut cmd = Command::new(&compiler.program);
        cmd.args(&compiler.extra_args)
            .arg("-std=c11")
            .arg("-O2")
            .arg("-shared");
        if cfg!(unix) {
            cmd.arg("-fPIC");
        }
        cmd.arg("-I")
            .arg(temp.path())
            .arg(&prog_c_path)
            .arg(&rt_c_path);
        append_link_libs(&mut cmd, link_libs);
        if cfg!(unix) {
            cmd.arg("-lm");
        }
        cmd.arg("-o").arg(&abs_output);
        run_compiler_cmd(&compiler, &mut cmd)?;
    } else {
        let rt_o_path = temp.path().join("chiquito_rt.o");
        let prog_o_path = temp.path().join("program.o");

        for (src_c, obj_o) in [(&rt_c_path, &rt_o_path), (&prog_c_path, &prog_o_path)] {
            let mut cmd = Command::new(&compiler.program);
            cmd.args(&compiler.extra_args)
                .arg("-std=c11")
                .arg("-O2");
            if cfg!(unix) {
                cmd.arg("-fPIC");
            }
            cmd.arg("-I")
                .arg(temp.path())
                .arg("-c")
                .arg(src_c)
                .arg("-o")
                .arg(obj_o);
            run_compiler_cmd(&compiler, &mut cmd)?;
        }

        if abs_output.exists() {
            let _ = fs::remove_file(&abs_output);
        }

        let ar_out = Command::new("ar")
            .current_dir(temp.path())
            .arg("rcs")
            .arg(&abs_output)
            .arg("chiquito_rt.o")
            .arg("program.o")
            .output()
            .map_err(|e| format!("¡No puedor! Fallo al ejecutar 'ar': {e}"))?;

        if !ar_out.status.success() {
            let stderr = String::from_utf8_lossy(&ar_out.stderr);
            let stdout = String::from_utf8_lossy(&ar_out.stdout);
            return Err(format!(
                "¡Fistro de empaquetado! 'ar rcs' falló con código {:?}:\n{}{}",
                ar_out.status.code(),
                stdout,
                stderr
            ));
        }
    }

    let abs_header = abs_output.with_extension("h");
    fs::write(&abs_header, header_source).map_err(|e| {
        format!(
            "Error escribiendo la cabecera '{}': {e}",
            abs_header.display()
        )
    })?;

    let header_output = final_output.with_extension("h");
    Ok((final_output, header_output))
}

/// Compila a un ejecutable temporal, lo ejecuta heredando E/S y lo elimina al terminar.
pub fn compile_and_run(
    c_source: &str,
    cc: Option<&str>,
    link_libs: &[String],
) -> Result<i32, String> {
    let run_dir = TempDirGuard::create("chiquitorl_run")?;
    let exe_name = if cfg!(windows) {
        "chiquito_prog.exe"
    } else {
        "chiquito_prog"
    };
    let exe_path = run_dir.path().join(exe_name);

    compile_c(c_source, &exe_path, cc, link_libs)?;

    let status = Command::new(&exe_path)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|e| {
            format!(
                "¡No puedor! No se pudo ejecutar el binario compilado '{}': {e}",
                exe_path.display()
            )
        })?;

    Ok(status.code().unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_output_path_adds_exe_only_when_missing_ext_on_windows() {
        let no_ext = normalize_output_path(Path::new("mi_programa"));
        if cfg!(windows) {
            assert_eq!(no_ext, PathBuf::from("mi_programa.exe"));
        } else {
            assert_eq!(no_ext, PathBuf::from("mi_programa"));
        }

        let with_ext = normalize_output_path(Path::new("mi_programa.out"));
        assert_eq!(with_ext, PathBuf::from("mi_programa.out"));
    }

    #[test]
    fn resolve_compiler_handles_zig_and_custom_cc() {
        let z1 = resolve_compiler(Some("zig")).unwrap();
        assert_eq!(z1.program, "zig");
        assert_eq!(z1.extra_args, vec!["cc"]);

        let z2 = resolve_compiler(Some("zig cc")).unwrap();
        assert_eq!(z2.program, "zig");
        assert_eq!(z2.extra_args, vec!["cc"]);

        let custom = resolve_compiler(Some("clang-18")).unwrap();
        assert_eq!(custom.program, "clang-18");
        assert!(custom.extra_args.is_empty());

        assert!(resolve_compiler(Some("   ")).is_err());
    }

    #[test]
    fn normalize_lib_output_path_and_shared_ext() {
        assert_eq!(
            normalize_lib_output_path(Path::new("milib")),
            PathBuf::from("milib.a")
        );
        assert_eq!(
            normalize_lib_output_path(Path::new("libmilib.a")),
            PathBuf::from("libmilib.a")
        );
        assert_eq!(
            normalize_lib_output_path(Path::new("milib.dll")),
            PathBuf::from("milib.dll")
        );
        assert!(is_shared_lib_ext(Path::new("milib.dll")));
        assert!(is_shared_lib_ext(Path::new("libmilib.so")));
        assert!(is_shared_lib_ext(Path::new("libmilib.dylib")));
        assert!(!is_shared_lib_ext(Path::new("libmilib.a")));
    }
}
