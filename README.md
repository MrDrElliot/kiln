# kiln

Cargo-style project manager for C and C++. Make a project, add libraries by name, build and run, and never write a CMakeLists.txt.

```powershell
kiln new mygame --with raylib
cd mygame
kiln run
```

That gives you a window from raylib, a git repository, a `.gitignore`, and a `compile_commands.json` that clangd picks up, so completion works in your editor right away.

## Install

kiln needs Rust (to build it once), git, CMake 3.25+, Ninja and a C/C++ compiler on PATH.

```powershell
cargo install --path .
```

On Windows kiln uses MinGW GCC when `g++` is on PATH, which needs no Visual Studio prompt.

## Commands

| Command | What it does |
|---|---|
| `kiln new <name>` | Create a project in a new folder. `--lib` for a static library, `--c` for C, `--with raylib,glm` to add libraries. |
| `kiln init` | Same as `new`, in the current folder. |
| `kiln add <lib>` | Add a built-in library at its newest release. `kiln add raylib@5` picks the newest 5.x. |
| `kiln add <name> --git <url> --target <cmake target>` | Add any CMake project from git. Also takes `--tag`, `--branch` or `--rev`. |
| `kiln add <name> --path ../engine` | Add a local kiln library or a local CMake project. |
| `kiln remove <lib>` | Remove a dependency (alias `rm`). |
| `kiln build` | Build into `target/debug` (alias `b`). `--release` builds into `target/release`. |
| `kiln run` | Build and run (alias `r`). `kiln run --release -- arg1 arg2` passes arguments. The program runs from the project folder, so relative paths like `assets/player.png` work. |
| `kiln update` | Move built-in libraries to their newest release. `kiln update raylib` for one. |
| `kiln list` | Show the built-in libraries. |
| `kiln clean` | Delete `target/`. |

## Built-in libraries

`raylib`, `sdl3`, `glfw`, `glm`, `fmt`, `spdlog`, `entt`, `json` (nlohmann), `box2d`, `jolt`.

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

[build]
compiler = "gcc"    # "gcc", "clang" or "default" (let CMake choose)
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
  target/         build output, ignored by git
```

A library's `include/` folder is visible to everything that depends on it, so `#include "engine/engine.hpp"` works in a game that adds `engine` by path.

## How it works

- kiln writes a CMake project to `target/kiln/CMakeLists.txt` from `kiln.toml` and builds it with Ninja. You never edit it, the same way you never write rustc commands with cargo.
- Library sources are downloaded once with git into `~/.kiln/src` (set `KILN_HOME` to move it) and shared by every project. Each project compiles its own copy, so different compilers and settings never mix.
- Everything links statically, and on MinGW the program is linked with `-static`, so the `.exe` only needs Windows' own DLLs and runs on another PC as is.
- Two MinGW GCC problems are handled for you. `std::print` needs `libstdc++exp`, and GCC's 16-byte stack alignment makes AVX code from libraries like Jolt crash at random, which kiln avoids with `-Wa,-muse-unaligned-vector-move`.
- `compile_commands.json` from the last build is copied to the project folder for clangd.
