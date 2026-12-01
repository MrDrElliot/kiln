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
| `kiln new <name>` | Create a project in a new folder. `--lib` for a static library, `--c` for C, `--with raylib,glm` to add libraries, `--std 26` for a standard, `--reflection` for a C++26 reflection starter, `--compiler msvc` to pick a compiler. |
| `kiln init` | Same as `new`, in the current folder. |
| `kiln new <name> --shared` | Create a shared library (DLL or `.so`) whose header already uses its `<NAME>_API` export macro. |
| `kiln new <name> --workspace` | Create a workspace for several projects, such as a library and the app that uses it. `kiln new` inside it adds members. |
| `kiln add <lib>` | Add a built-in library at its newest release. `kiln add raylib@5` picks the newest 5.x. |
| `kiln add <name> --git <url> --target <cmake target>` | Add any CMake project from git. Also takes `--tag`, `--branch` or `--rev`. |
| `kiln add <name> --path ../engine` | Add a local kiln library or a local CMake project. |
| `kiln add <lib> --dev` | Add a library only for tests, under `[dev-dependencies]`. Test frameworks go there automatically. |
| `kiln remove <lib>` | Remove a dependency (alias `rm`). |
| `kiln build` | Build into `target/debug` (alias `b`). `--release` builds into `target/release`. |
| `kiln run` | Build and run (alias `r`). `kiln run --release -- arg1 arg2` passes arguments. The program runs from the project folder, so relative paths like `assets/player.png` work. |
| `kiln test` | Build and run every test program in `tests/` (alias `t`). `kiln test math` runs only tests with `math` in the file name. |
| `kiln build --compiler <name>` | Build, run or test with another compiler just this once. Its output goes to `target/<name>/`, so switching back costs nothing. |
| `kiln build -p <name>` | In a workspace, build, run or test one member from anywhere in it. |
| `kiln build --profile <name>` | Build with a profile from `[profile.*]`, such as `development` or `shipping`. `--release` is `--profile release`. |
| `kiln build -F tracy=off,editor` | Turn features on or off for this build. |
| `kiln info` | Show the projects, profiles and features, and which features are on for a profile. |
| `kiln fmt` | Format `src/`, `include/` and `tests/` with clang-format. `--check` only reports. |
| `kiln toolchain list` | Show every compiler kiln can use, its version and whether it supports C++26 reflection. |
| `kiln toolchain add <name> <path>` | Register a GCC or clang build, such as a trunk build, by its folder or its `g++`/`clang++`. |
| `kiln update` | Move built-in libraries to their newest release. `kiln update raylib` for one. |
| `kiln list` | Show the built-in libraries. |
| `kiln clean` | Delete `target/`. |

## Built-in libraries

`raylib`, `sdl3`, `glfw`, `glm`, `fmt`, `spdlog`, `entt`, `json` (nlohmann), `box2d`, `jolt`, and the test frameworks `doctest`, `catch2` and `googletest`.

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
reflection = false  # C++26 reflection, needs std = 26

[dependencies]
raylib = "6.2"
engine = { path = "../engine" }
imgui = { git = "https://github.com/example/imgui-cmake", tag = "v1.91", targets = ["imgui"] }
jolt = { version = "5.7.0", options = { DOUBLE_PRECISION = true } }

[dev-dependencies]
doctest = "2.5.3"   # only linked into tests

[build]
compiler = "gcc"    # "gcc", "clang", "msvc", "default" or a name from `kiln toolchain list`
pch = "src/pch.hpp" # precompiled header for the project's own code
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

## Workspaces

A workspace keeps a library and the programs that use it together, built as one.

```powershell
kiln new emu --workspace
cd emu
kiln new chip8 --lib
kiln new chip8-app --with raylib
cd chip8-app
kiln add chip8 --path ../chip8
```

```
emu/
  kiln.toml          [workspace] members = ["chip8", "chip8-app"]
  chip8/             the emulator core, with its own tests/
  chip8-app/         the raylib frontend, links chip8
  target/            one build for every member
```

- `kiln new` inside a workspace adds the new project to `members`, and members share the workspace's git repository, `.gitignore` and `.clang-format`.
- At the workspace root, `kiln build` and `kiln test` cover every member, and `kiln run` runs the program. With several programs, pick one with `-p` or set `default-run = "chip8-app"` under `[workspace]`.
- Inside a member folder the same commands only build and test that member, and `-p <name>` picks a member from anywhere.
- Every member builds into the workspace's `target/`, so a library like raylib is compiled once for all of them, and `compile_commands.json` sits at the root where clangd finds it from any member.
- The compiler comes from `[build] compiler` in the workspace's `kiln.toml` (or `--compiler`), since everything is one build. Other settings such as `std`, `warnings`, `defines` and `pch` stay per member.

## Engine-scale projects

These settings are for large codebases such as a game engine: shared modules, several build configurations, optional features and code generation. [docs/lumina-parity.md](docs/lumina-parity.md) maps them onto LuminaEngine's build tool.

### Shared libraries and monolithic builds

`kind = "shared"` builds a DLL or `.so`. kiln defines `<NAME>_API` for it (`RUNTIME_API` for a project named `runtime`) as `__declspec(dllexport)` inside the library, `__declspec(dllimport)` for its users, and default visibility on Linux, where everything else is hidden. Static libraries get an empty `<NAME>_API`, so the same headers work either way. Set `export-macro = "MY_API"` to rename it or `export-macro = false` for third-party code that brings its own.

A profile with `monolithic = true` builds every shared project as a static library instead, so a shipping build is one executable. When a build has shared libraries, kiln switches to the DLL C runtime on MSVC and copies MinGW's runtime DLLs next to the programs.

### Profiles

```toml
[profile.development]
inherits = "release"
debug-info = true
suffix = "-Development"
defines = ["LE_DEVELOPMENT"]

[profile.shipping]
inherits = "release"
lto = true
monolithic = true
defines = ["LE_SHIPPING"]
```

`debug` and `release` always exist and can be extended the same way. A profile can set `optimize`, `debug-info`, `lto`, `monolithic`, `unity`, `suffix`, `defines` and `flags`. Each profile builds into its own `target/<profile>/`.

### Features

```toml
[features.tracy]
default = ["debug", "development"]
defines = ["LUMINA_WITH_TRACY"]
description = "CPU profiler"

[features.editor]
defines = ["WITH_EDITOR=1"]
suffix = "-Editor"
```

`default` is `true`, `false` or a list of profiles that turn the feature on. `-F tracy=off` or `-F editor` changes it for one build. Features reach the code through `defines`, and they can switch parts of the build:

- `editor = { path = "../Editor", feature = "editor" }` only links Editor when the feature is on.
- `required-features = ["editor"]` under `[package]` leaves a whole project out of the build without the feature.
- `[build.when.devui]` and `[build.without.devui]` hold any `[build]` settings to add while a feature is on or off, such as `exclude = ["Source/Tools/UI"]`.

Profile and feature suffixes join into the output name, so `-F editor --profile development` builds `game-Editor-Development.exe` and `runtime-Editor-Development.dll`. In a workspace, profiles and features live in the workspace's `kiln.toml`.

### Build settings reference

Everything under `[build]`, all optional:

| Setting | What it does |
|---|---|
| `sources` | Globs, folders or exact files to compile, relative to the project (default `["src/**"]`). |
| `exclude` | Globs or folders to leave out. |
| `include`, `private-include` | Header folders for users of the project (default `["include"]`) and for the project alone (default `["src"]`). |
| `defines`, `public-defines` | Defines for the project alone, or for its users too. |
| `flags`, `link-flags` | Extra compiler and linker options. |
| `libs`, `lib-dirs` | Libraries to link and the folders to find them in, for prebuilt SDKs. |
| `runtime-files`, `optional-runtime-files` | Files such as SDK DLLs to copy next to the programs. Optional ones are skipped when missing. |
| `delay-load` | DLLs to delay-load with MSVC. |
| `pch` | A precompiled header. |
| `force-include` | Headers included ahead of every source file. |
| `unity`, `unity-batch` | Unity builds, and how many files go into each batch (default 16). |
| `rtti`, `exceptions` | `false` turns them off. |
| `warnings` | `false` turns off `-Wall -Wextra` and `/W4`. |
| `export-macro` | Rename or turn off the `<NAME>_API` macro. |
| `files."Name.cpp"` | `flags` for one file, or `unity = false` to keep it out of unity batches. The key can be a file name, a path or a glob. |
| `windows`, `linux`, `macos` | Settings that only apply on that platform, such as `[build.windows] sources = ["src/win32_*.c"]`. |
| `when.<feature>`, `without.<feature>` | Settings that apply while a feature is on, or off. |

Dependencies take `private = true` (not passed on to users), `feature = "x"` and `platform = "windows"`.

### Code generation

```toml
[[generate]]
name = "reflection"
tool = "reflector"
args = ["{description}", "{output}"]
```

Before compiling the project, kiln builds the workspace program named by `tool` and runs it with `{description}` pointing to a JSON file describing the project: its name, kind, root, output folder, profile, features, defines, include folders, sources and headers. The tool writes C++ into `{output}`. kiln compiles every source file it finds there into the project and adds the folder to its include path. The step reruns only when the tool, its arguments or the project's sources and headers change, or the files listed in `inputs`. `command = "path/to/tool"` runs a program from outside the workspace instead.

### Layering rules

```toml
[workspace]
forbid = [{ project = "runtime", dependency = "editor", reason = "the runtime is what ships" }]
```

The build stops if `runtime` reaches `editor` through any chain of dependencies, and says which chain.

## Compilers and toolchains

`gcc`, `clang` and `msvc` mean the compilers on PATH (and Visual Studio for `msvc`). Any other GCC or clang build, such as GCC trunk built from source, gets a name of its own:

```powershell
kiln toolchain add gcc-trunk C:\gcc-trunk
kiln toolchain list
```

```
NAME       REFLECTION  VERSION
gcc        yes         g++ (MinGW-W64 x86_64-ucrt-posix-seh, built by Brecht Sanders, r1) 16.1.0
clang      no          clang version 21.0.0git
msvc       no          Visual Studio Community 2026 18.7.2
gcc-trunk  yes         g++ (GCC) 17.0.0 20261130 (experimental)
                       C:/gcc-trunk/bin/g++.exe
```

Use it in a project with `compiler = "gcc-trunk"` under `[build]`, or for one build with `kiln run --compiler gcc-trunk`. Registered toolchains live in `~/.kiln/config.toml`. On Linux, programs built with a registered GCC get an rpath to that GCC's `libstdc++`, so they run without the system one getting in the way.

## C++26 reflection

```powershell
kiln new inspect --reflection
cd inspect
kiln run
```

That sets `std = 26` and `reflection = true`, and starts you with a program that turns enum values into names and prints a struct's fields, all through `^^T`, `template for` and `std::meta`. kiln adds `-freflection` and checks at configure time that the compiler really supports reflection, so an older compiler stops with a clear message instead of pages of template errors. GCC 16 and newer support it.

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
- `kiln new` writes a `.clang-format` (Allman braces, 4-space indent, 120 columns) that kiln's own templates already follow. Edit it to taste, kiln never overwrites it.
