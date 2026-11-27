# ChiquitoRL (`.cqt`)

**ChiquitoRL** es un lenguaje de programación **compilado nativo**, multiplataforma (Windows, Linux y macOS), divertido pero técnicamente serio, inspirado en la jerga y el humor de Chiquito de la Calzada.

Compila código `.cqt` mediante un pipeline completo (**Lexer → Parser descendente recursivo + Pratt → AST → Análisis semántico y de tipos → Generación de C11 estándar**) junto con un pequeño runtime en C11 embebido, e invoca a `gcc`, `clang` o `zig cc` para producir ejecutables nativos reales (`.exe`, ELF, Mach-O) sin dependencias en ejecución.

## Uso rápido de la CLI

```bash
# Compilar y ejecutar directamente
chiquito run examples/hola.cqt
chiquito run examples/fizzbuzz.cqt
chiquito run examples/fibonacci.cqt

# Compilar a ejecutable nativo (con librerías C opcionales vía --link)
chiquito build examples/fizzbuzz.cqt -o fizzbuzz
chiquito run examples/ffi_c.cqt --link m

# Compilar un módulo ChiquitoRL como librería nativa (.a + .h) para C y Rust
chiquito build --lib examples/chiquito_lib.cqt -o libchiquito_lib.a

# Inspeccionar el código C11 generado
chiquito build examples/fibonacci.cqt --emit-c

# Comprobar sintaxis y tipos sin compilar binario
chiquito check examples/listas.cqt
```

## Tabla de palabras reservadas

Todas las palabras reservadas están centralizadas en `src/lexer/keywords.rs`:

| Concepto | Palabra en ChiquitoRL |
| :--- | :--- |
| Variable mutable | `fistro` |
| Constante | `porlagloria` |
| Función | `pecador` |
| Retorno (`return`) | `taluegolucas` |
| Lanzar excepción (`throw`) | `nopuedor` |
| Bloque `try` | `alataquerl` |
| Bloque `catch` | `cuidadorl` |
| Condicional `if` / `else` | `tedacuen` / `sinorl` |
| Bucle `while` | `kandemor` |
| `break` / `continue` | `quietorl` / `siguejarl` |
| Booleanos `true` / `false` | `sirl` / `norl` |
| Tipos primitivos | `enterorl`, `decimarl`, `textorl`, `booleanorl`, `nadarl` |
| Listas dinámicas | `[enterorl]`, `[textorl]`, ... |
| Clases / POO | `condemor` (`class`), `paparl` (`extends`/`super`), `parirl` (constructor), `yorl` (`self`) |
| Módulos, mapas y `for-in` | `importarl "ruta.cqt";`, `maparl[K, V]` / `maparl(...)`, `grijander (x en lista)` |
| FFI bidireccional C / Rust | `externorl pecador ...;`, `exportarl pecador ...` (`chiquito build --lib`) |

### Funciones integradas (built-ins)
- **E/S consola:** `jarl(valor)`, `escucharl()`.
- **Conversiones:** `a_textorl(x)`, `a_enterorl(x)`, `a_decimarl(x)`.
- **Listas y mapas:** `largorl(x)`, `empujarl(lista, elem)`, `sacarl(lista)`, `tiene(mapa, clave)`, `quitarl(mapa, clave)`, `claves(mapa)`.
- **Ficheros:** `leer_ficherorl(ruta)`, `escribir_ficherorl(ruta, contenido)`, `anadir_ficherorl(ruta, contenido)`, `existe_ficherorl(ruta)`, `borrar_ficherorl(ruta)`.
- **Sistema y tiempo:** `traepacarl()`, `entornorl(nombre)`, `tiempo_ms()`, `acostarl(ms)`, `ejecutarl(cmd)`.
- **Texto (con arenas automáticas):** `partirl(texto, sep)`, `tienerl(texto, sub)`, `reemplazarl(texto, viejo, nuevo)`, `recortarl(texto)`, `granderl(texto)`, `chicorl(texto)`.

## Compilar desde el código fuente

Requisitos:
- Rust (`cargo` / `rustc`)
- Un compilador C11 en el `PATH` (`gcc`, `clang` o `zig cc`)

```bash
cargo build --release
cargo test
```

## Ecosistema Chiquito (2 repositorios)

- **Este repositorio (`chiquitorl`):** lenguaje de programación compilado nativo (C11 + arenas automáticas + FFI C/Rust + backend `--target chpu`).
- **[ChiquitoBoy](https://github.com/chexca/chiquitoboy):** la videoconsola portátil retro de 32 bits que reúne la CPU **ChPU** en Verilog sintetizable, el ensamblador `chasm`, el emulador en Rust y el cartucho jugable **ChiquitoVania** (con el Conde Brácula) a 60 FPS reales.
