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

## The terminal interface

```powershell
kiln ui
```

`kiln ui` (or `kiln config`) opens a full-screen interface for setting a project up without remembering any commands or settings. In a folder with no `kiln.toml` it walks you through making a new project: what kind, its name, the language and which libraries to start with.

| Tab | What you can do there |
|---|---|
| Overview | See every project at a glance, and pick the profile, features and target that build, run and test use. |
| Project | Name, kind, language, standard, reflection and required features. |
| Dependencies | Add a built-in library (with a version picked from its releases), a git repository or a local folder, mark one private, for tests only, or limited to a feature or platform. |
| Build | Every `[build]` setting, for all platforms, one platform, or while a feature is on or off. |
| Profiles | Add profiles and change what they do. Unset options show the value they inherit. |
| Features | Add features, choose when they are on, and what they define. |
| Toolchains | See every compiler, its version and reflection support, and register or remove your own. |
| Workspace | Add projects to the workspace, and pick its default program, compiler and output folder. |

Every setting shows its current value or what it defaults to, with a line of help underneath. Enter changes it: switches toggle, lists are typed comma-separated, and choices come from a list. Changes are saved to `kiln.toml` straight away, keeping its comments, and a change that would break the project is undone and explained. `b`, `r` and `t` build, run and test, `[` and `]` switch which project of a workspace you are editing, and `?` lists every key.

## Commands

| Command | What it does |
|---|---|
| `kiln new <name>` | Create a project in a new folder. `--lib` for a static library, `--c` for C, `--with raylib,glm` to add libraries, `--std 26` for a standard, `--reflection` for a C++26 reflection starter, `--compiler msvc` to pick a compiler. |
| `kiln init` | Same as `new`, in the current folder. |
| `kiln ui` | Open the terminal interface to set up or change a project. |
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
| `kiln build --profile <name>` | Build with one of your profiles. `--release` is `--profile release`. |
| `kiln build -F name,other=off` | Turn your features on or off for this build. |
| `kiln profile add <name>` | Define or change a profile, such as `kiln profile add profiling --inherits release --debug-info`. Also `list` and `remove`. |
| `kiln feature add <name>` | Define or change a feature, such as `kiln feature add logging -D APP_LOGGING --default debug`. Also `list` and `remove`. |
| `kiln info` | Show the projects, profiles and features, and which features are on for a profile. |
| `kiln fmt` | Format `src/`, `include/` and `tests/` with clang-format. `--check` only reports. |
| `kiln toolchain list` | Show every compiler kiln can use, its version and whether it supports C++26 reflection. |
| `kiln toolchain add <name> <path>` | Register a GCC or clang build, such as a trunk build, by its folder or its `g++`/`clang++`. |
| `kiln update` | Move built-in libraries to their newest release. `kiln update raylib` for one. |
| `kiln list` | Show the built-in libraries. |
| `kiln clean` | Delete `target/`. |

## Built-in libraries

`raylib`, `sdl3`, `glfw`, `vulkan`, `imgui`, `glm`, `fmt`, `spdlog`, `entt`, `json` (nlohmann), `box2d`, `box3d`, `jolt`, and the test frameworks `doctest`, `catch2` and `googletest`.

`vulkan` brings the Khronos Vulkan headers and volk at the same SDK version, so Vulkan works without installing the SDK: call `volkInitialize()` once, then use Vulkan as usual. `kiln update vulkan` moves both together.

Each one knows its git URL, release tag format, CMake target and the options that keep its tests and examples out of your build. Adding a library outside this list takes one `--git` command, and adding one to the list is one entry in `src/registry.rs`.

raylib bundles its own copy of glfw, so use one or the other in a program, not both.

### Components

Some libraries come in parts you choose. Dear ImGui has no build of its own, so kiln supplies one, and its backends are components:

```powershell
kiln add glfw
kiln add vulkan
kiln add imgui --components docking,glfw,vulkan
```

```toml
imgui = { version = "1.93.1", components = ["docking", "glfw", "vulkan"] }
```

| imgui component | What it adds |
|---|---|
| `docking` | The docking branch, with dockable windows and multiple viewports. |
| `glfw`, `sdl3`, `win32` | A platform backend. `glfw` and `sdl3` need those libraries in the build too. |
| `opengl3`, `vulkan`, `sdlgpu3`, `sdlrenderer3`, `dx11`, `dx12` | A renderer. `vulkan` goes through kiln's `vulkan`, so it needs no SDK. |
| `raylib` | rlImGui, which draws ImGui with raylib. |

Everything links through the one `imgui::imgui` target, with `imgui_stdlib.h` for `std::string` widgets included. The Windows backends are skipped on other platforms, so one `kiln.toml` works everywhere. When several projects in a build use imgui, they get every component any of them asks for, and `kiln list` shows the components of each library.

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
  src/            every .c/.cpp/.cc/.cxx file in here is compiled, and .S/.s and .asm (NASM) assembly too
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
- `members` can use globs, so `members = ["modules/*", "apps/*"]` picks up every folder there with a `kiln.toml`.
- A member depends on another with `core = { workspace = true }`, and `kiln add core` writes that for you when `core` is a library in the workspace.

### Projects on top of a shared workspace

Big codebases often have one engine or framework and several projects built on it. Rather than copying the engine into each project, or building every project inside the engine's tree, a project's workspace can extend the engine's:

```
engine/
  kiln.toml          [workspace] members = ["modules/*", "apps/*"]
  modules/core/      shared library
  modules/editor/    shared library, required-features = ["editor"]
  apps/launcher/
game/
  kiln.toml          [workspace] extends = "../engine", members = ["game"]
  game/kiln.toml     core = { workspace = true }
```

- The game sees the engine's members as its own, so `{ workspace = true }` works for them, and it inherits the engine's profiles, features, layering rules and compiler. Anything the game defines with the same name wins.
- Everything builds in the engine's `target/`, so the engine is compiled once and shared by every project that extends it. Building a second game only compiles that game's own files.
- Each project keeps its own output folder (`game/target/<profile>/` by default), and kiln copies the engine's DLLs there so the game runs on its own.
- `kiln build` in the game builds the game and what it uses, not every engine member, and `kiln run` runs the game's program. Building in `engine/` still covers the engine alone.
- A build that turns features on or off compared to its profile's defaults gets its own build folder, such as `target/debug+editor`, so switching between an editor and a game build never recompiles the engine.
- `kiln clean` in the game deletes only the game's `target/`. The shared build in the engine stays for the other projects.

Only one level of `extends` is allowed, which keeps the picture simple: a shared base and the projects that use it.

## Profiles, features and larger projects

kiln has no built-in features and only two built-in profiles, `debug` and `release`. Everything else is yours to define, in the `kiln.toml` of a project or of a workspace, by hand or with `kiln profile` and `kiln feature`.

### Profiles

A profile is a named way to build: how much to optimize, whether to keep debug info, extra defines and so on.

```powershell
kiln profile add profiling --inherits release --debug-info -D APP_PROFILING
kiln profile add final --inherits release --lto --monolithic -D APP_FINAL --output-dir "bin/{profile}"
kiln build --profile profiling
```

That writes:

```toml
[profile.profiling]
inherits = "release"
debug-info = true
defines = ["APP_PROFILING"]

[profile.final]
inherits = "release"
lto = true
monolithic = true
output-dir = "bin/{profile}"
defines = ["APP_FINAL"]
```

| Profile setting | What it does |
|---|---|
| `inherits` | The profile to start from, `debug`, `release` or one of yours. Defines, flags and features add up along the chain. |
| `optimize`, `debug-info` | Optimize the code, keep debug information. |
| `lto` | Link-time optimization. |
| `monolithic` | Build every shared library as a static one, so the result is one executable. |
| `unity` | Turn unity builds on or off for every project. |
| `features` | Features this profile turns on. |
| `defines`, `flags` | Defines and compiler flags for every project in the build. |
| `suffix` | Added to program and shared library names, such as `-Profiling` for `game-Profiling.exe`. |
| `output-dir` | Where programs and shared libraries go. See output folders below. |

`debug` and `release` can be extended the same way (`kiln profile add debug -D APP_CHECKS`), and `kiln profile remove debug` puts them back. `kiln profile list` shows every profile, and a profile another one inherits from cannot be removed.

### Features

A feature is a named switch you turn on or off per build. kiln only knows the features you define.

```powershell
kiln feature add logging --default debug -D APP_LOGGING --description "verbose logging"
kiln feature add tools -D APP_TOOLS=1 --suffix -Tools
kiln build -F tools
kiln build -F logging=off
```

```toml
[features.logging]
default = ["debug"]
defines = ["APP_LOGGING"]
description = "verbose logging"

[features.tools]
defines = ["APP_TOOLS=1"]
suffix = "-Tools"
```

`default` is `true`, `false` or the profiles that turn the feature on, and a profile's `features` list turns it on too. `-F name`, `-F name=off` and `-F name=auto` change it for one build. Besides its `defines`, a feature can switch parts of the build:

- `tools = { path = "../tools", feature = "tools" }` only links the dependency while the feature is on.
- `required-features = ["tools"]` under `[package]` leaves a whole project out of the build without it.
- `[build.when.tools]` and `[build.without.tools]` hold any `[build]` settings to add while it is on or off, such as `exclude = ["src/debug_ui"]`.

Feature suffixes come before the profile's, so `-F tools --profile profiling` builds `game-Tools-Profiling.exe`. `kiln info` shows which features are on in a profile, and a feature still used somewhere cannot be removed.

### Output folders

Programs and shared libraries go to `target/<profile>/` unless you choose a folder:

```toml
[output]
dir = "bin/{platform}-{arch}"
```

The folder is relative to the project or workspace and can use `{profile}`, `{platform}` (`windows`, `linux` or `macos`), `{arch}` (`x86_64`, `aarch64`) and `{compiler}`. A profile's `output-dir` overrides it. If two profiles share a folder, give them different suffixes so their files do not overwrite each other. A build with `--compiler` goes into a subfolder named after the compiler unless the template uses `{compiler}`. `kiln clean` only deletes `target/`.

### Shared libraries and monolithic builds

`kind = "shared"` builds a DLL or `.so`. kiln defines `<NAME>_API` for it (`CORE_API` for a project named `core`) as `__declspec(dllexport)` inside the library, `__declspec(dllimport)` for its users, and default visibility on Linux, where everything else is hidden. Static libraries get an empty `<NAME>_API`, so the same headers work either way. Set `export-macro = "MY_API"` to rename it or `export-macro = false` for third-party code that brings its own.

A profile with `monolithic = true` builds every shared project as a static library. When a build has shared libraries, kiln switches to the DLL C runtime on MSVC and copies MinGW's runtime DLLs next to the programs.

### Build settings reference

Everything under `[build]`, all optional:

| Setting | What it does |
|---|---|
| `sources` | Globs, folders or exact files to compile, relative to the project (default `["src/**"]`). `.S` and `.s` assembly files are compiled with the project's compiler and flags. |
| `exclude` | Globs or folders to leave out. |
| `include`, `private-include` | Header folders for users of the project (default `["include"]`) and for the project alone (default `["src"]`). |
| `defines`, `public-defines` | Defines for the project alone, or for its users too. |
| `nasm-flags` | Options for NASM, which assembles `.asm` files. NASM gets only these, never `flags`. The output format defaults to the host's (`elf64`, `win64` or `macho64`), and `["-f", "win64"]` picks another, such as for a UEFI program built on Linux. |
| `flags`, `link-flags` | Extra compiler and linker options. `{root}` is the project's folder, such as `-Wl,-T,{root}/linker.ld`. |
| `libs`, `lib-dirs` | Libraries to link and the folders to find them in, for prebuilt SDKs. |
| `runtime-files`, `optional-runtime-files` | Files such as SDK DLLs to copy next to the programs. Optional ones are skipped when missing. |
| `delay-load` | DLLs to delay-load with MSVC. |
| `pch` | A precompiled header. |
| `force-include` | Headers included ahead of every source file. |
| `unity`, `unity-batch` | Unity builds, and how many files go into each batch (default 16). |
| `rtti`, `exceptions` | `false` turns them off. |
| `warnings` | `false` turns off `-Wall -Wextra` and `/W4`. |
| `warnings-as-errors`, `disabled-warnings` | Warnings by name, translated for each compiler. See below. |
| `msvc`, `gcc`, `clang` | `defines`, `public-defines`, `flags`, `link-flags`, `libs` and the two warning lists for one compiler only, such as `[build.msvc] flags = ["/bigobj"]`. |
| `export-macro` | Rename or turn off the `<NAME>_API` macro. |
| `files."Name.cpp"` | `flags` for one file, or `unity = false` to keep it out of unity batches. The key can be a file name, a path or a glob. |
| `windows`, `linux`, `macos` | Settings that only apply on that platform, such as `[build.windows] sources = ["src/win32_*.c"]`. |
| `when.<feature>`, `without.<feature>` | Settings that apply while a feature is on, or off. |

Dependencies take `private = true` (not passed on to users), `feature = "x"` and `platform = "windows"`.

### Warnings by name

Rather than keeping `/we4456` and `-Werror=shadow` in sync by hand, name the warning once:

```toml
[build]
warnings-as-errors = ["shadow", "return-type"]
disabled-warnings = ["unused-parameter"]
```

kiln turns each name into the right flags for MSVC, GCC and clang, and only for the project that sets it. The names are `shadow`, `unused-variable`, `unused-parameter`, `unused-function`, `return-type`, `format`, `conversion`, `sign-compare`, `uninitialized`, `switch`, `implicit-fallthrough`, `unreachable-code`, `parentheses`, `deprecated`, `missing-field-initializers`, `reorder`, `non-virtual-dtor` and `overloaded-virtual`. `warnings-as-errors = ["all"]` makes every warning an error. Anything else is still possible with `flags` under `[build.msvc]`, `[build.gcc]` or `[build.clang]`.

### Code generation

```toml
[[generate]]
name = "bindings"
tool = "codegen"
args = ["{description}", "{output}"]
```

Before compiling the project, kiln builds the workspace program named by `tool` and runs it with `{description}` pointing to a JSON file describing the project: its name, kind, root, output folder, profile, features, defines, include folders, sources and headers. The tool writes C++ into `{output}`. kiln compiles every source file it finds there into the project and adds the folder to its include path. The step reruns only when the tool, its arguments or the project's sources and headers change, or the files listed in `inputs`. `command = "path/to/tool"` runs a program from outside the workspace instead, and `{root}`, `{name}` and `{profile}` work in `args` too.

### Post-build steps

```toml
[[post-build]]
name = "stage"
command = "cmake"
args = ["-E", "copy", "{output}", "{root}/dist/{name}{suffix}.exe"]
```

A project's `[[post-build]]` steps run after it is built, with `{output}` set to the exact file the build produced. The same table in a workspace's `kiln.toml` runs after the whole build and can name any project's file as `{artifact:<project>}`. `{output_dir}`, `{root}`, `{name}`, `{profile}` and `{suffix}` work in both. `tool = "<program>"` runs a program from the workspace, which kiln builds first. A step runs again only when the files it uses or its arguments change, and it is skipped by `kiln test`.

### Runners

```toml
[workspace]
members = ["boot", "kernel"]
runner = ["qemu-system-x86_64", "-drive", "format=raw,file=fat:rw:{output_dir}/esp"]
```

With a `runner`, `kiln run` builds every member of the workspace, runs the post-build steps, then starts the runner from the workspace folder instead of a program. This is the way to run what the host cannot run itself, such as an OS image in an emulator. The first entry is a program on PATH or a file relative to the workspace, the rest are its arguments, with the same `{output_dir}`, `{root}`, `{profile}`, `{suffix}` and `{artifact:<project>}` as workspace post-build steps. `kiln run -- -s -S` adds arguments after them, and `kiln run -p <name>` still runs that program directly.

```toml
[workspace.windows]
runner = ["qemu-system-x86_64", "-accel", "whpx", "-accel", "tcg", "-drive", "format=raw,file=fat:rw:{output_dir}/esp"]
```

`[workspace.windows]`, `[workspace.linux]` and `[workspace.macos]` replace the runner on that platform, for an emulator that needs other paths or accelerators there. A `[[post-build]]` step with `platform = "linux"` runs only on that platform, the same way.

### Freestanding builds

```toml
[build]
freestanding = true
```

A freestanding build is for code that runs with no operating system under it, such as a kernel or a UEFI bootloader. kiln configures CMake for a generic system, so it adds nothing of the host's own to compiling and linking: no Windows libraries, manifests or subsystem, no MSVC environment, and programs have no `.exe` suffix. The target, linker and startup code come from your `flags` and `link-flags`, such as `--target=x86_64-unknown-none-elf` and `-fuse-ld=lld`, so the same `kiln.toml` builds the same files on every host. It needs gcc or clang, and in a workspace it goes in the workspace's `kiln.toml` and covers every member.

### Layering rules

```toml
[workspace]
forbid = [{ project = "core", dependency = "tools", reason = "core ships without the tools" }]
```

The build stops if `core` reaches `tools` through any chain of dependencies, and says which chain.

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

## Editors

`kiln info --json` and `kiln list --json` print the project and the built-in libraries as JSON, so editor plugins and scripts read real data instead of parsing text. `kiln info --json` takes the same `--profile`, `-F` and `--compiler` options as a build and reports the projects, profiles, features with their state, and registered toolchains.

A Neovim plugin built on them lives in the nvim-config repository as `kiln.nvim`. It puts kiln under `<leader>k`: `kiln ui` in a floating window that keeps its state when hidden, build, run and test with compiler errors from GCC, clang and MSVC in the quickfix list, and pickers for the profile, features, compiler and new dependencies.

## How it works

- kiln writes a CMake project to `target/kiln/CMakeLists.txt` from `kiln.toml` and builds it with Ninja. You never edit it, the same way you never write rustc commands with cargo.
- Library sources are downloaded once with git into `~/.kiln/src` (set `KILN_HOME` to move it) and shared by every project. Each project compiles its own copy, so different compilers and settings never mix.
- Everything links statically. MinGW programs are linked with `-static` and MSVC programs use the static C runtime, so the `.exe` only needs Windows' own DLLs and runs on another PC as is, with no Visual C++ redistributable.
- For MSVC, kiln runs Visual Studio's `vcvars64.bat` once per build folder and caches the environment it sets up. For clang targeting MSVC it does the same, and links with Visual Studio's `link.exe` when LLVM's `lld-link` is not installed.
- Two MinGW GCC problems are handled for you. `std::print` needs `libstdc++exp`, and GCC's 16-byte stack alignment makes AVX code from libraries like Jolt crash at random, which kiln avoids with `-Wa,-muse-unaligned-vector-move`.
- `compile_commands.json` from the last build is copied to the project folder for clangd.
- `kiln new` writes a `.clang-format` (Allman braces, 4-space indent, 120 columns) that kiln's own templates already follow. Edit it to taste, kiln never overwrites it.
