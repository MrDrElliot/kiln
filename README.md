# kiln

Cargo-style project manager for C and C++. Make a project, add libraries by name, build and run, and never write a CMakeLists.txt.

```powershell
kiln new mygame --with raylib
cd mygame
kiln run
```

That gives you a window from raylib, a git repository, a `.gitignore`, and a `compile_commands.json` that clangd picks up, so completion works in your editor right away.

## Install

kiln needs Rust (to build it once), git, CMake 3.25+, Ninja and a C/C++ compiler.

```powershell
cargo install --path .
```

On Windows kiln uses MinGW GCC when `g++` is on PATH. Set `compiler = "msvc"` or `compiler = "clang"` in `[build]` to use Visual Studio's compiler or clang instead. kiln finds Visual Studio itself and sets up its environment, so there is no Developer Prompt to open.

## Commands

| Command | What it does |
|---|---|
| `kiln new <name>` | Create a project in a new folder. `--lib` for a static library, `--c` for C, `--with raylib,glm` to add libraries. |
| `kiln init` | Same as `new`, in the current folder. |
| `kiln add <lib>` | Add a built-in library at its newest release. `kiln add raylib@5` picks the newest 5.x. |
| `kiln add <name> --git <url> --target <cmake target>` | Add any CMake project from git. Also takes `--tag`, `--branch` or `--rev`. |
| `kiln add <name> --path ../engine` | Add a local kiln library or a local CMake project. |
| `kiln add <lib> --dev` | Add a library only for tests, under `[dev-dependencies]`. Test frameworks go there automatically. |
| `kiln remove <lib>` | Remove a dependency (alias `rm`). |
| `kiln build` | Build into `target/debug` (alias `b`). `--release` builds into `target/release`. |
| `kiln run` | Build and run (alias `r`). `kiln run --release -- arg1 arg2` passes arguments. The program runs from the project folder, so relative paths like `assets/player.png` work. |
| `kiln test` | Build and run every test program in `tests/` (alias `t`). `kiln test math` runs only tests with `math` in the file name. |
| `kiln update` | Move built-in libraries to their newest release. `kiln update raylib` for one. |
| `kiln list` | Show the built-in libraries. |
| `kiln clean` | Delete `target/`. |

## Built-in libraries

`raylib`, `sdl3`, `glfw`, `glm`, `fmt`, `spdlog`, `entt`, `json` (nlohmann), `box2d`, `jolt`, and the test frameworks `doctest` and `catch2`.

Each one knows its git URL, release tag format, CMake target and the options that keep its tests and examples out of your build. Adding a library outside this list takes one `--git` command, and adding one to the list is one entry in `src/registry.rs`.

raylib bundles its own copy of glfw, so use one or the other in a program, not both.

## kiln.toml

```toml
[package]
name = "mygame"
version = "0.1.0"
kind = "bin"        # or "lib"
lang = "cpp"        # or "c"
std = 23            # C++ 11 to 26, or C 99, 11, 17, 23

[dependencies]
raylib = "6.2"
engine = { path = "../engine" }
imgui = { git = "https://github.com/example/imgui-cmake", tag = "v1.91", targets = ["imgui"] }
jolt = { version = "5.7.0", options = { DOUBLE_PRECISION = true } }

[dev-dependencies]
doctest = "2.5.3"   # only linked into tests

[build]
compiler = "gcc"    # "gcc", "clang", "msvc" or "default" (let CMake choose)
warnings = true     # -Wall -Wextra, or /W4 on MSVC
defines = ["GAME_DEBUG=1"]
flags = ["-march=native"]
libs = ["opengl32"]
```

Only `[package] name` is required.

## Project layout

```
mygame/
  kiln.toml
  src/            every .c/.cpp/.cc/.cxx file in here is compiled
  include/        headers, public for libraries
  tests/          each file is its own test program, subfolders hold shared helpers
  target/         build output, ignored by git
```

A library's `include/` folder is visible to everything that depends on it, so `#include "engine/engine.hpp"` works in a game that adds `engine` by path.

## Tests

Every file directly in `tests/` becomes a separate test program, and it passes when it exits with 0. Sources in subfolders of `tests/` are compiled into every test. Tests see the project's `src/` folder and link everything in it except `main.cpp`, so they can call your game's code directly.

```powershell
kiln add doctest
```

```cpp
// tests/math_test.cpp
#include <doctest/doctest.h>
#include "math.hpp"

TEST_CASE("add works")
{
    CHECK(add(2, 3) == 5);
}
```

doctest and Catch2 bring their own `main()`, so a test file only holds test cases. A plain `int main()` that returns non-zero on failure works too.

## How it works

- kiln writes a CMake project to `target/kiln/CMakeLists.txt` from `kiln.toml` and builds it with Ninja. You never edit it, the same way you never write rustc commands with cargo.
- Library sources are downloaded once with git into `~/.kiln/src` (set `KILN_HOME` to move it) and shared by every project. Each project compiles its own copy, so different compilers and settings never mix.
- Everything links statically. MinGW programs are linked with `-static` and MSVC programs use the static C runtime, so the `.exe` only needs Windows' own DLLs and runs on another PC as is, with no Visual C++ redistributable.
- For MSVC, kiln runs Visual Studio's `vcvars64.bat` once per build folder and caches the environment it sets up. For clang targeting MSVC it does the same, and links with Visual Studio's `link.exe` when LLVM's `lld-link` is not installed.
- Two MinGW GCC problems are handled for you. `std::print` needs `libstdc++exp`, and GCC's 16-byte stack alignment makes AVX code from libraries like Jolt crash at random, which kiln avoids with `-Wa,-muse-unaligned-vector-move`.
- `compile_commands.json` from the last build is copied to the project folder for clangd.
