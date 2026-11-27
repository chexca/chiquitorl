use std::env;
use std::path::PathBuf;
use std::process;

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn print_help() {
    println!(
        "chiquito {VERSION} — Compilador nativo de ChiquitoRL (.cqt)
¡Fistro pecador de la pradera! Compila programas .cqt a ejecutables nativos vía C11.

USO:
    chiquito <comando> [opciones]

COMANDOS:
    build <archivo.cqt> [-o <salida>] [--target <c|chpu>] [--lib] [--emit-c] [--cc <compilador>] [--link <lib>]
        Compila <archivo.cqt> a un binario nativo, librería C/Rust o ensamblador ChPU (.chasm).
        -o, --output <salida>   Ruta del ejecutable, librería o archivo .chasm de salida
        --target <c|chpu>       Arquitectura destino: 'c' (nativo C11, por defecto) o 'chpu' (.chasm)
        --lib                   Genera librería nativa (.a / .dll / .so / .dylib) y cabecera .h
        --emit-c                Guarda también el archivo .c generado
        --cc <compilador>       Compilador C a usar (gcc, clang, zig, cc, ...)
        --link <lib>            Enlaza una librería nativa externa (-l<lib>, repetible)

    run <archivo.cqt> [--cc <compilador>] [--link <lib>]
        Compila y ejecuta <archivo.cqt> directamente.
        --cc <compilador>       Compilador C a usar (gcc, clang, zig, cc, ...)
        --link <lib>            Enlaza una librería nativa externa (-l<lib>, repetible)

    check <archivo.cqt>
        Comprueba sintaxis y tipos de <archivo.cqt> sin generar ejecutable.

OPCIONES GLOBALES:
    -h, --help                  Muestra esta ayuda y sale
    -V, --version               Muestra la versión de ChiquitoRL"
    );
}

fn print_version() {
    println!("chiquito {VERSION} (ChiquitoRL)");
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BuildTarget {
    C,
    Chpu,
}

struct BuildArgs {
    input: PathBuf,
    output: Option<PathBuf>,
    target: BuildTarget,
    is_lib: bool,
    emit_c: bool,
    cc: Option<String>,
    link_libs: Vec<String>,
}

fn parse_build(args: &[String]) -> Result<BuildArgs, String> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut target = BuildTarget::C;
    let mut is_lib = false;
    let mut emit_c = false;
    let mut cc: Option<String> = None;
    let mut link_libs: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print_help();
                process::exit(0);
            }
            "-o" | "--output" => {
                i += 1;
                if i >= args.len() {
                    return Err("¡Cobarderl! Falta la ruta de salida después de -o/--output.".to_string());
                }
                output = Some(PathBuf::from(&args[i]));
            }
            "--target" => {
                i += 1;
                if i >= args.len() {
                    return Err("¡Cobarderl! Falta el objetivo después de --target (usa 'c' o 'chpu').".to_string());
                }
                target = match args[i].as_str() {
                    "c" => BuildTarget::C,
                    "chpu" => BuildTarget::Chpu,
                    other => {
                        return Err(format!(
                            "¡Fistro! Objetivo desconocido en --target: '{other}'. Usa 'c' o 'chpu'."
                        ));
                    }
                };
            }
            "--lib" => {
                is_lib = true;
            }
            "--emit-c" => {
                emit_c = true;
            }
            "--cc" => {
                i += 1;
                if i >= args.len() {
                    return Err("¡Cobarderl! Falta el nombre del compilador después de --cc.".to_string());
                }
                cc = Some(args[i].clone());
            }
            "--link" => {
                i += 1;
                if i >= args.len() {
                    return Err("¡Cobarderl! Falta el nombre de la librería después de --link.".to_string());
                }
                link_libs.push(args[i].clone());
            }
            flag if flag.starts_with('-') => {
                return Err(format!("¡Fistro! Opción desconocida en 'build': {flag}"));
            }
            path => {
                if input.is_some() {
                    return Err(format!(
                        "¡No puedor! Solo se admite un archivo .cqt de entrada (sobra '{path}')."
                    ));
                }
                input = Some(PathBuf::from(path));
            }
        }
        i += 1;
    }

    let input = input.ok_or_else(|| {
        "¡No puedor! Debes indicar un archivo <archivo.cqt>. Usa --help para ver el uso."
            .to_string()
    })?;

    if target == BuildTarget::Chpu && is_lib {
        return Err(
            "¡No puedor! La opción --lib no es compatible con --target chpu.".to_string(),
        );
    }

    Ok(BuildArgs {
        input,
        output,
        target,
        is_lib,
        emit_c,
        cc,
        link_libs,
    })
}

fn parse_run(args: &[String]) -> Result<(PathBuf, Option<String>, Vec<String>), String> {
    let mut input: Option<PathBuf> = None;
    let mut cc: Option<String> = None;
    let mut link_libs: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                print_help();
                process::exit(0);
            }
            "--cc" => {
                i += 1;
                if i >= args.len() {
                    return Err("¡Cobarderl! Falta el nombre del compilador después de --cc.".to_string());
                }
                cc = Some(args[i].clone());
            }
            "--link" => {
                i += 1;
                if i >= args.len() {
                    return Err("¡Cobarderl! Falta el nombre de la librería después de --link.".to_string());
                }
                link_libs.push(args[i].clone());
            }
            flag if flag.starts_with('-') => {
                return Err(format!("¡Fistro! Opción desconocida en 'run': {flag}"));
            }
            path => {
                if input.is_some() {
                    return Err(format!(
                        "¡No puedor! Solo se admite un archivo .cqt de entrada (sobra '{path}')."
                    ));
                }
                input = Some(PathBuf::from(path));
            }
        }
        i += 1;
    }

    let input = input.ok_or_else(|| {
        "¡No puedor! Debes indicar un archivo <archivo.cqt>. Usa --help para ver el uso."
            .to_string()
    })?;

    Ok((input, cc, link_libs))
}

fn parse_check(args: &[String]) -> Result<PathBuf, String> {
    let mut input: Option<PathBuf> = None;

    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                process::exit(0);
            }
            flag if flag.starts_with('-') => {
                return Err(format!("¡Fistro! Opción desconocida en 'check': {flag}"));
            }
            path => {
                if input.is_some() {
                    return Err(format!(
                        "¡No puedor! Solo se admite un archivo .cqt de entrada (sobra '{path}')."
                    ));
                }
                input = Some(PathBuf::from(path));
            }
        }
    }

    input.ok_or_else(|| {
        "¡No puedor! Debes indicar un archivo <archivo.cqt>. Usa --help para ver el uso."
            .to_string()
    })
}

fn main() {
    let args: Vec<String> = env::args().collect();

    if args.len() <= 1 {
        print_help();
        process::exit(0);
    }

    let cmd = args[1].as_str();
    let rest = &args[2..];

    let exit_code = match cmd {
        "-h" | "--help" | "help" => {
            print_help();
            0
        }
        "-V" | "--version" | "version" => {
            print_version();
            0
        }
        "build" => match parse_build(rest) {
            Ok(b) if b.target == BuildTarget::Chpu => {
                match chiquitorl::build_chpu_file(&b.input, b.output.as_deref()) {
                    Ok(out_path) => {
                        println!(
                            "¡Por la gloria de mi madre! Compilado con éxito: {}",
                            out_path.display()
                        );
                        0
                    }
                    Err(err) => {
                        eprintln!("{err}");
                        1
                    }
                }
            }
            Ok(b) if b.is_lib => match chiquitorl::build_library_file(
                &b.input,
                b.output.as_deref(),
                b.emit_c,
                b.cc.as_deref(),
                &b.link_libs,
            ) {
                Ok((lib_path, header_path)) => {
                    println!(
                        "¡Por la gloria de mi madre! Librería compilada con éxito: {} (cabecera: {})",
                        lib_path.display(),
                        header_path.display()
                    );
                    0
                }
                Err(err) => {
                    eprintln!("{err}");
                    1
                }
            },
            Ok(b) => match chiquitorl::build_file(
                &b.input,
                b.output.as_deref(),
                b.emit_c,
                b.cc.as_deref(),
                &b.link_libs,
            ) {
                Ok(out_path) => {
                    println!(
                        "¡Por la gloria de mi madre! Compilado con éxito: {}",
                        out_path.display()
                    );
                    0
                }
                Err(err) => {
                    eprintln!("{err}");
                    1
                }
            },
            Err(err) => {
                eprintln!("{err}");
                1
            }
        },
        "run" => match parse_run(rest)
            .and_then(|(input, cc, link_libs)| chiquitorl::run_file(&input, cc.as_deref(), &link_libs))
        {
            Ok(code) => code,
            Err(err) => {
                eprintln!("{err}");
                1
            }
        },
        "check" => match parse_check(rest).and_then(|input| {
            chiquitorl::check_file(&input)?;
            Ok(input)
        }) {
            Ok(input) => {
                println!(
                    "¡Hasta luego Lucas! Todo correcto en '{}'.",
                    input.display()
                );
                0
            }
            Err(err) => {
                eprintln!("{err}");
                1
            }
        },
        other => {
            eprintln!("¡Fistro! Comando desconocido: '{other}'. Usa --help para ver los comandos disponibles.");
            1
        }
    };

    process::exit(exit_code);
}
