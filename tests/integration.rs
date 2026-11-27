use std::process::Command;

use chiquitorl::{check_source, compile_to_c};

#[test]
fn test_check_examples() {
    let examples = [
        "examples/hola.cqt",
        "examples/fizzbuzz.cqt",
        "examples/fibonacci.cqt",
        "examples/listas.cqt",
        "examples/arenas.cqt",
        "examples/ficheros.cqt",
        "examples/clases.cqt",
    ];
    for path in examples {
        let src = std::fs::read_to_string(path).expect("no se pudo leer ejemplo");
        if let Err(rendered) = check_source(path, &src) {
            panic!("El ejemplo {} falló en check_source:\n{}", path, rendered);
        }
        if let Err(rendered) = compile_to_c(path, &src) {
            panic!("El ejemplo {} falló en compile_to_c:\n{}", path, rendered);
        }
    }
}

#[test]
fn test_type_error_diagnostic_has_line_col() {
    let src = r#"
pecador principal() -> enterorl {
    fistro x = 5 + "jarl";
    taluegolucas 0;
}
"#;
    let err = check_source("error_test.cqt", src).expect_err("debería fallar por tipos");
    assert!(err.contains("error["), "falta prefijo error[:\n{}", err);
    assert!(err.contains("error_test.cqt:3:"), "falta línea 3:\n{}", err);
}

#[test]
fn test_const_reassignment_fails() {
    let src = r#"
pecador principal() -> enterorl {
    porlagloria x = 10;
    x = 20;
    taluegolucas 0;
}
"#;
    let err = check_source("const_test.cqt", src).expect_err("debería fallar al reasignar constante");
    assert!(err.contains("error["), "faltó diagnóstico:\n{}", err);
}

#[test]
fn test_e2e_build_and_run_fizzbuzz_and_fibonacci() {
    let bin = env!("CARGO_BIN_EXE_chiquito");

    // 1. Hola
    let out = Command::new(bin)
        .args(["run", "examples/hola.cqt"])
        .output()
        .expect("falló al ejecutar chiquito run hola.cqt");
    assert!(
        out.status.success(),
        "hola.cqt falló:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("fistro pecador"), "stdout inesperado: {}", stdout);

    // 2. FizzBuzz
    let out = Command::new(bin)
        .args(["run", "examples/fizzbuzz.cqt"])
        .output()
        .expect("falló al ejecutar chiquito run fizzbuzz.cqt");
    assert!(
        out.status.success(),
        "fizzbuzz.cqt falló:\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<&str> = std::str::from_utf8(&out.stdout)
        .unwrap()
        .lines()
        .collect();
    assert_eq!(lines.len(), 30);
    assert_eq!(lines[0], "1");
    assert_eq!(lines[2], "Fistro");
    assert_eq!(lines[4], "Pecador");
    assert_eq!(lines[14], "FistroBuzzz!");
    assert_eq!(lines[29], "FistroBuzzz!");

    // 3. Fibonacci + nopuedor/alataquerl/cuidadorl
    let out = Command::new(bin)
        .args(["run", "examples/fibonacci.cqt"])
        .output()
        .expect("falló al ejecutar chiquito run fibonacci.cqt");
    assert!(
        out.status.success(),
        "fibonacci.cqt falló:\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("fib(10) = 55"), "stdout: {}", stdout);
    assert!(
        stdout.contains("Atrapado a tiempo, cobarderl:"),
        "stdout: {}",
        stdout
    );

    // 4. Listas + división por cero capturada
    let out = Command::new(bin)
        .args(["run", "examples/listas.cqt"])
        .output()
        .expect("falló al ejecutar chiquito run listas.cqt");
    assert!(
        out.status.success(),
        "listas.cqt falló:\nstderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("[10, 20, 30, 40]"), "stdout: {}", stdout);
    assert!(stdout.contains("Suma total: 100"), "stdout: {}", stdout);
    assert!(stdout.contains("División controlada:"), "stdout: {}", stdout);
}

#[test]
fn test_e2e_uncaught_nopuedor() {
    let bin = env!("CARGO_BIN_EXE_chiquito");
    let tmp = std::env::temp_dir().join("chiquito_uncaught_test.cqt");
    std::fs::write(
        &tmp,
        r#"
pecador principal() -> enterorl {
    nopuedor("¡Error sin capturar, fistro!");
    taluegolucas 0;
}
"#,
    )
    .unwrap();

    let out = Command::new(bin)
        .args(["run", tmp.to_str().unwrap()])
        .output()
        .expect("falló al ejecutar chiquito run");
    let _ = std::fs::remove_file(&tmp);

    assert!(!out.status.success(), "debería salir con código de error");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("NO PUEDOR"), "stderr: {}", stderr);
    assert!(
        stderr.contains("¡Error sin capturar, fistro!"),
        "stderr: {}",
        stderr
    );
}

#[test]
fn test_e2e_stdlib_files_and_strings() {
    let bin = env!("CARGO_BIN_EXE_chiquito");
    let out = Command::new(bin)
        .args(["run", "examples/ficheros.cqt"])
        .output()
        .expect("falló al ejecutar chiquito run ficheros.cqt");
    assert!(
        out.status.success(),
        "ficheros.cqt falló:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Líneas leídas: 2"), "stdout: {}", stdout);
    assert!(
        stdout.contains("Primera línea en mayúsculas: FISTRO,PECADOR,COBARDERL"),
        "stdout: {}",
        stdout
    );
    assert!(stdout.contains("Palabras en línea 1: 3"), "stdout: {}", stdout);
    assert!(stdout.contains("¿Contiene 'pecador'?: sirl"), "stdout: {}", stdout);
    assert!(
        stdout.contains("Reemplazado: fistro,pecador,valienterl"),
        "stdout: {}",
        stdout
    );
    assert!(
        stdout.contains("¿Sigue existiendo tras borrar?: norl"),
        "stdout: {}",
        stdout
    );
}

#[test]
fn test_e2e_classes_inheritance_and_polymorphism() {
    let bin = env!("CARGO_BIN_EXE_chiquito");
    let out = Command::new(bin)
        .args(["run", "examples/clases.cqt"])
        .output()
        .expect("falló al ejecutar chiquito run clases.cqt");
    assert!(
        out.status.success(),
        "clases.cqt falló:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Presentando a Toby"), "stdout: {}", stdout);
    assert!(stdout.contains("Soy Toby (4 años)"), "stdout: {}", stdout);
    assert!(
        stdout.contains("¡Guau, fistro! Soy un Podenco"),
        "stdout: {}",
        stdout
    );
    assert!(
        stdout.contains("¡Miaurl! Me llamo Michi y me quedan 7 vidas"),
        "stdout: {}",
        stdout
    );
    assert!(stdout.contains("Toby ahora tiene: 5"), "stdout: {}", stdout);
}

#[test]
fn test_e2e_modules_maps_and_for_in() {
    let bin = env!("CARGO_BIN_EXE_chiquito");
    let out = Command::new(bin)
        .args(["run", "examples/modulos/app.cqt"])
        .output()
        .expect("falló al ejecutar chiquito run examples/modulos/app.cqt");
    assert!(
        out.status.success(),
        "examples/modulos/app.cqt falló:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Suma importada: 9"), "stdout: {}", stdout);
    assert!(stdout.contains("Cuadrado de 7: 49"), "stdout: {}", stdout);
    assert!(stdout.contains("Total jugadores: 3"), "stdout: {}", stdout);
    assert!(stdout.contains("¿Está lucas?: sirl"), "stdout: {}", stdout);
    assert!(stdout.contains("Suma de puntuaciones: 280"), "stdout: {}", stdout);
    assert!(stdout.contains("Tras quitar a lucas, quedan: 2"), "stdout: {}", stdout);
}

#[test]
fn test_e2e_ffi_c_and_export_lib_to_c_and_rust() {
    let bin = env!("CARGO_BIN_EXE_chiquito");

    // 1. Llamar funciones de C (sqrt, fabs) desde ChiquitoRL
    let out = Command::new(bin)
        .args(["run", "examples/ffi_c.cqt"])
        .output()
        .expect("falló chiquito run examples/ffi_c.cqt");
    assert!(
        out.status.success(),
        "ffi_c.cqt falló:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("sqrt(81.0) desde C = 9"), "stdout: {}", stdout);
    assert!(stdout.contains("fabs(-42.5) desde C = 42.5"), "stdout: {}", stdout);

    // 2. Compilar módulo ChiquitoRL como librería estática + header .h
    let tmp = std::env::temp_dir().join(format!("cqt_ffi_lib_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let lib_path = tmp.join("libchiquito_lib.a");

    let build_lib = Command::new(bin)
        .args([
            "build",
            "--lib",
            "examples/chiquito_lib.cqt",
            "-o",
            lib_path.to_str().unwrap(),
        ])
        .output()
        .expect("falló chiquito build --lib");
    assert!(
        build_lib.status.success(),
        "build --lib falló:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build_lib.stdout),
        String::from_utf8_lossy(&build_lib.stderr)
    );
    let header_path = tmp.join("libchiquito_lib.h");
    assert!(lib_path.exists(), "no se generó la librería .a");
    assert!(header_path.exists(), "no se generó el header .h");

    // 3. Importar y llamar el módulo ChiquitoRL desde un programa C real
    let c_caller = tmp.join("caller.c");
    std::fs::write(
        &c_caller,
        r#"#include <stdio.h>
#include "libchiquito_lib.h"
int main(void) {
    printf("C_SUMA=%lld\n", (long long)suma_fistra(20, 22));
    printf("C_MSG=%s\n", saludar_fistro("C"));
    return 0;
}
"#,
    )
    .unwrap();
    let c_exe = tmp.join(if cfg!(windows) { "caller_c.exe" } else { "caller_c" });
    let gcc_out = Command::new("gcc")
        .args([
            "-std=c11",
            "-I",
            tmp.to_str().unwrap(),
            c_caller.to_str().unwrap(),
            lib_path.to_str().unwrap(),
            "-o",
            c_exe.to_str().unwrap(),
        ])
        .output()
        .expect("falló gcc al enlazar libchiquito_lib.a");
    assert!(
        gcc_out.status.success(),
        "gcc falló:\n{}",
        String::from_utf8_lossy(&gcc_out.stderr)
    );
    let run_c = Command::new(&c_exe).output().expect("falló caller_c");
    assert!(run_c.status.success());
    let c_stdout = String::from_utf8_lossy(&run_c.stdout);
    assert!(c_stdout.contains("C_SUMA=42"), "c_stdout: {}", c_stdout);
    assert!(
        c_stdout.contains("C_MSG=¡Jarl, C desde ChiquitoRL!"),
        "c_stdout: {}",
        c_stdout
    );

    // 4. Importar y llamar el módulo ChiquitoRL desde un programa Rust real (extern "C")
    let rs_caller = tmp.join("caller.rs");
    std::fs::write(
        &rs_caller,
        r#"use std::ffi::{CStr, CString};
use std::os::raw::c_char;

extern "C" {
    fn suma_fistra(a: i64, b: i64) -> i64;
    fn saludar_fistro(nombre: *const c_char) -> *const c_char;
}

fn main() {
    unsafe {
        let s = suma_fistra(30, 12);
        let name = CString::new("Rust").unwrap();
        let msg = CStr::from_ptr(saludar_fistro(name.as_ptr())).to_string_lossy();
        println!("RS_SUMA={}", s);
        println!("RS_MSG={}", msg);
    }
}
"#,
    )
    .unwrap();
    let rs_exe = tmp.join(if cfg!(windows) { "caller_rs.exe" } else { "caller_rs" });
    let rustc_out = Command::new("rustc")
        .args([
            rs_caller.to_str().unwrap(),
            "-L",
            &format!("native={}", tmp.to_str().unwrap()),
            "-l",
            "static=chiquito_lib",
            "-o",
            rs_exe.to_str().unwrap(),
        ])
        .output()
        .expect("falló rustc al enlazar libchiquito_lib.a");
    assert!(
        rustc_out.status.success(),
        "rustc falló:\n{}",
        String::from_utf8_lossy(&rustc_out.stderr)
    );
    let run_rs = Command::new(&rs_exe).output().expect("falló caller_rs");
    assert!(run_rs.status.success());
    let rs_stdout = String::from_utf8_lossy(&run_rs.stdout);
    assert!(rs_stdout.contains("RS_SUMA=42"), "rs_stdout: {}", rs_stdout);
    assert!(
        rs_stdout.contains("RS_MSG=¡Jarl, Rust desde ChiquitoRL!"),
        "rs_stdout: {}",
        rs_stdout
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn test_e2e_24x7_arena_compaction_and_local_free() {
    let bin = env!("CARGO_BIN_EXE_chiquito");
    let tmp = std::env::temp_dir().join(format!("cqt_mem24x7_{}.cqt", std::process::id()));
    std::fs::write(
        &tmp,
        r#"
pecador principal() -> enterorl {
    // Bucle mutando un textorl externo 100.000 veces -> dispara compactación por umbral
    fistro ultimo = "inicio";
    fistro i = 0;
    kandemor (i < 100000) {
        ultimo = "iteracion-fistra-" + a_textorl(i);
        i = i + 1;
    }
    jarl("ULTIMO=" + ultimo);

    // Listas y mapas locales dentro de bucle -> liberados automáticamente
    fistro suma = 0;
    fistro j = 0;
    kandemor (j < 5000) {
        fistro tmp_list: [enterorl] = [1, 2, 3];
        fistro tmp_map: maparl[textorl, enterorl] = maparl("k": 4);
        suma = suma + tmp_list[2] + tmp_map["k"];
        j = j + 1;
    }
    jarl("SUMA=" + a_textorl(suma));
    taluegolucas 0;
}
"#,
    )
    .unwrap();

    let out = Command::new(bin)
        .args(["run", tmp.to_str().unwrap()])
        .output()
        .expect("falló chiquito run mem24x7");
    let _ = std::fs::remove_file(&tmp);

    assert!(
        out.status.success(),
        "mem24x7 falló:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("ULTIMO=iteracion-fistra-99999"),
        "stdout: {}",
        stdout
    );
    assert!(stdout.contains("SUMA=35000"), "stdout: {}", stdout);
}

#[test]
fn test_e2e_build_target_chpu_cli() {
    let bin = env!("CARGO_BIN_EXE_chiquito");
    let tmp = std::env::temp_dir().join(format!("cqt_chpu_cli_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    // 1. Entrada con salida por defecto (<input>.chasm)
    let input_cqt = tmp.join("fib_chpu.cqt");
    std::fs::write(
        &input_cqt,
        r#"
pecador fibonacci(n: enterorl) -> enterorl {
    tedacuen (n <= 1) {
        taluegolucas n;
    }
    taluegolucas fibonacci(n - 1) + fibonacci(n - 2);
}

pecador principal() -> enterorl {
    jarl(fibonacci(8));
    taluegolucas 0;
}
"#,
    )
    .unwrap();

    let out = Command::new(bin)
        .args(["build", "--target", "chpu", input_cqt.to_str().unwrap()])
        .output()
        .expect("falló chiquito build --target chpu");
    assert!(
        out.status.success(),
        "build --target chpu falló:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let default_chasm = tmp.join("fib_chpu.chasm");
    assert!(default_chasm.exists(), "no se creó {}", default_chasm.display());
    let asm = std::fs::read_to_string(&default_chasm).unwrap();
    assert!(asm.contains("ALATAQUERL fn_fibonacci"));
    assert!(asm.contains("TALUEGOLUCAS $ra"));
    assert!(asm.contains("JARL $v0"));
    assert!(asm.contains("QUIETORL"));

    // 2. examples/fizzbuzz.cqt con -o explícito
    let custom_chasm = tmp.join("out_dir").join("fb.chasm");
    let fb_out = Command::new(bin)
        .args([
            "build",
            "examples/fizzbuzz.cqt",
            "--target",
            "chpu",
            "-o",
            custom_chasm.to_str().unwrap(),
        ])
        .output()
        .expect("falló chiquito build fizzbuzz --target chpu");
    assert!(
        fb_out.status.success(),
        "fizzbuzz --target chpu falló:\nstderr: {}",
        String::from_utf8_lossy(&fb_out.stderr)
    );
    let fb_asm = std::fs::read_to_string(&custom_chasm).unwrap();
    assert!(fb_asm.contains("MODURL"));
    assert!(fb_asm.contains("JARLC $t0"));
    assert!(fb_asm.contains("JARL $v0"));
    assert!(fb_asm.contains("QUIETORL"));

    // 3. --lib con --target chpu debe devolver error claro
    let lib_err = Command::new(bin)
        .args([
            "build",
            "--target",
            "chpu",
            "--lib",
            input_cqt.to_str().unwrap(),
        ])
        .output()
        .expect("falló chiquito build --target chpu --lib");
    assert!(!lib_err.status.success(), "--lib con --target chpu debe fallar");
    let stderr = String::from_utf8_lossy(&lib_err.stderr);
    assert!(stderr.contains("--lib") && stderr.contains("--target chpu"), "stderr: {}", stderr);

    let _ = std::fs::remove_dir_all(&tmp);
}
