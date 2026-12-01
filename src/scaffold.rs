use crate::commands::{resolve_registry_version, split_spec};
use crate::manifest::{self, AnyManifest, Kind, Lang, MANIFEST_NAME};
use crate::registry::RegistryEntry;
use crate::ui;
use anyhow::{bail, Context, Result};
use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(clap::Args)]
pub struct NewOptions {
    #[arg(long, help = "Create a static library instead of an executable")]
    pub lib: bool,
    #[arg(long, conflicts_with = "lib", help = "Create a shared library (DLL or .so) with an export macro")]
    pub shared: bool,
    #[arg(long, help = "Use C instead of C++")]
    pub c: bool,
    #[arg(long, value_delimiter = ',', help = "Built-in libraries to add, such as --with raylib,glm")]
    pub with: Vec<String>,
    #[arg(long, help = "Language standard, such as 20 or 26 (defaults to C++23 or C17)")]
    pub std: Option<u32>,
    #[arg(long, conflicts_with = "c", help = "Turn on C++26 reflection and start from a reflection example")]
    pub reflection: bool,
    #[arg(long, help = "Compiler or toolchain to write into [build], such as msvc or gcc-trunk")]
    pub compiler: Option<String>,
    #[arg(
        long,
        conflicts_with_all = ["lib", "shared", "c", "with", "std", "reflection"],
        help = "Create a workspace that holds several projects, add them with `kiln new` inside it"
    )]
    pub workspace: bool,
}

impl NewOptions {
    fn kind(&self) -> Kind {
        match (self.lib, self.shared) {
            (true, _) => Kind::Lib,
            (_, true) => Kind::Shared,
            _ => Kind::Bin,
        }
    }

    fn lang(&self) -> Lang {
        if self.c {
            Lang::C
        } else {
            Lang::Cpp
        }
    }

    fn describe(&self) -> &'static str {
        match (self.lang(), self.kind()) {
            (Lang::Cpp, Kind::Bin) => "C++ program",
            (Lang::Cpp, Kind::Lib) => "C++ library",
            (Lang::Cpp, Kind::Shared) => "C++ shared library",
            (Lang::C, Kind::Bin) => "C program",
            (Lang::C, Kind::Lib) => "C library",
            (Lang::C, Kind::Shared) => "C shared library",
        }
    }
}

const GITIGNORE_LINES: &[&str] = &["/target", "/compile_commands.json", "/.cache"];

const CLANG_FORMAT: &str = "BasedOnStyle: LLVM
BreakBeforeBraces: Allman
IndentWidth: 4
ColumnLimit: 120
AllowShortFunctionsOnASingleLine: Empty
NamespaceIndentation: All
FixNamespaceComments: false
AlwaysBreakTemplateDeclarations: Yes
PointerAlignment: Left
";

const CPP_MAIN: &str = r#"#include <print>

int main()
{
    std::println("Hello from @NAME@!");
}
"#;

const REFLECTION_MAIN: &str = r#"#include <meta>
#include <print>
#include <string_view>

enum class Color
{
    Red,
    Green,
    Blue,
};

struct Player
{
    int health;
    float speed;
    bool alive;
};

template <typename E>
constexpr std::string_view enum_name(E value)
{
    template for (constexpr auto enumerator : std::define_static_array(std::meta::enumerators_of(^^E)))
    {
        if (value == [:enumerator:])
        {
            return std::meta::identifier_of(enumerator);
        }
    }
    return "<unknown>";
}

template <typename T>
void print_fields(const T& object)
{
    constexpr auto context = std::meta::access_context::unchecked();
    template for (constexpr auto member : std::define_static_array(std::meta::nonstatic_data_members_of(^^T, context)))
    {
        std::println("  {} = {}", std::meta::identifier_of(member), object.[:member:]);
    }
}

int main()
{
    std::println("Hello from @NAME@, the favorite color is {}", enum_name(Color::Green));
    std::println("Player fields:");
    print_fields(Player{100, 4.5f, true});
}
"#;

const C_MAIN: &str = r#"#include <stdio.h>

int main(void)
{
    printf("Hello from @NAME@!\n");
    return 0;
}
"#;

const RAYLIB_MAIN: &str = r#"#include "raylib.h"

int main(void)
{
    InitWindow(1280, 720, "@NAME@");
    SetTargetFPS(60);

    while (!WindowShouldClose())
    {
        BeginDrawing();
        ClearBackground(RAYWHITE);
        DrawText("Hello from @NAME@!", 40, 40, 40, DARKGRAY);
        DrawFPS(40, 100);
        EndDrawing();
    }

    CloseWindow();
    return 0;
}
"#;

const CPP_LIB_HEADER: &str = r#"#pragma once

namespace @IDENT@
{
    @API@int add(int a, int b);
}
"#;

const CPP_LIB_SOURCE: &str = r#"#include "@NAME@/@NAME@.hpp"

namespace @IDENT@
{
    int add(int a, int b)
    {
        return a + b;
    }
}
"#;

const C_LIB_HEADER: &str = r#"#pragma once

@API@int @IDENT@_add(int a, int b);
"#;

const C_LIB_SOURCE: &str = r#"#include "@NAME@/@NAME@.h"

int @IDENT@_add(int a, int b)
{
    return a + b;
}
"#;

pub fn new_project(cwd: &Path, name: &str, options: &NewOptions) -> Result<()> {
    manifest::validate_name(name)?;
    let root = cwd.join(name);
    if root.exists() {
        bail!("{} already exists", root.display());
    }
    if options.workspace {
        fs::create_dir_all(&root).with_context(|| format!("could not create {}", root.display()))?;
        return create_workspace(&root, name, options);
    }
    let dependencies = resolve_with(options)?;
    let in_workspace = is_workspace_root(cwd);
    fs::create_dir_all(&root).with_context(|| format!("could not create {}", root.display()))?;
    write_project(&root, name, options, &dependencies, in_workspace)?;
    ui::status("Created", &format!("{} `{name}`", options.describe()));
    let verb = if options.kind().is_library() { "build" } else { "run" };
    if in_workspace {
        if manifest::add_workspace_member(cwd, name)? {
            ui::status("Added", &format!("`{name}` to the workspace members"));
        }
        eprintln!("\nNext:\n    kiln {verb} -p {name}");
    } else {
        eprintln!("\nNext:\n    cd {name}\n    kiln {verb}");
    }
    Ok(())
}

fn is_workspace_root(dir: &Path) -> bool {
    dir.join(MANIFEST_NAME).is_file() && matches!(manifest::load_any(dir), Ok(AnyManifest::Workspace(_)))
}

fn create_workspace(root: &Path, name: &str, options: &NewOptions) -> Result<()> {
    let mut text = String::from("[workspace]\nmembers = []\n");
    if let Some(compiler) = &options.compiler {
        let _ = write!(text, "\n[build]\ncompiler = \"{compiler}\"\n");
    }
    write_new(&root.join(MANIFEST_NAME), &text)?;
    write_new(&root.join(".clang-format"), CLANG_FORMAT)?;
    update_gitignore(root)?;
    init_git(root);
    ui::status("Created", &format!("workspace `{name}`"));
    eprintln!("\nNext:\n    cd {name}\n    kiln new <library> --lib\n    kiln new <program>");
    Ok(())
}

pub fn init_project(cwd: &Path, name: Option<&str>, options: &NewOptions) -> Result<()> {
    let name = match name {
        Some(name) => name.to_owned(),
        None => cwd
            .file_name()
            .and_then(|folder| folder.to_str())
            .context("could not use this folder's name as the project name, pass --name")?
            .to_owned(),
    };
    manifest::validate_name(&name)?;
    if cwd.join(MANIFEST_NAME).exists() {
        bail!("{MANIFEST_NAME} already exists here");
    }
    if options.workspace {
        return create_workspace(cwd, &name, options);
    }
    let dependencies = resolve_with(options)?;
    let parent_workspace = cwd.parent().filter(|parent| is_workspace_root(parent));
    write_project(cwd, &name, options, &dependencies, parent_workspace.is_some())?;
    if let Some(workspace) = parent_workspace {
        let folder = cwd.file_name().and_then(|folder| folder.to_str()).unwrap_or(&name);
        if manifest::add_workspace_member(workspace, folder)? {
            ui::status("Added", &format!("`{name}` to the workspace members"));
        }
    }
    ui::status("Created", &format!("{} `{name}`", options.describe()));
    Ok(())
}

fn resolve_with(options: &NewOptions) -> Result<Vec<(&'static RegistryEntry, String)>> {
    options
        .with
        .iter()
        .map(|spec| spec.trim())
        .filter(|spec| !spec.is_empty())
        .map(|spec| {
            let (name, requested) = split_spec(spec);
            resolve_registry_version(name, requested)
        })
        .collect()
}

fn fill(template: &str, name: &str, kind: Kind) -> String {
    let api = if kind == Kind::Shared { format!("{}_API ", name.to_ascii_uppercase().replace('-', "_")) } else { String::new() };
    template.replace("@NAME@", name).replace("@IDENT@", &name.replace('-', "_")).replace("@API@", &api)
}

fn write_new(path: &Path, contents: &str) -> Result<()> {
    if path.exists() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("could not create {}", parent.display()))?;
    }
    fs::write(path, contents).with_context(|| format!("could not write {}", path.display()))
}

fn manifest_text(name: &str, options: &NewOptions, dependencies: &[(&RegistryEntry, String)]) -> String {
    let mut text = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n");
    match options.kind() {
        Kind::Lib => text.push_str("kind = \"lib\"\n"),
        Kind::Shared => text.push_str("kind = \"shared\"\n"),
        Kind::Bin => {}
    }
    let default_standard = match options.lang() {
        Lang::Cpp if options.reflection => 26,
        Lang::Cpp => 23,
        Lang::C => {
            text.push_str("lang = \"c\"\n");
            17
        }
    };
    let _ = writeln!(text, "std = {}", options.std.unwrap_or(default_standard));
    if options.reflection {
        text.push_str("reflection = true\n");
    }
    text.push_str("\n[dependencies]\n");
    let lines = |dev: bool| -> String {
        let mut section = String::new();
        for (entry, version) in dependencies.iter().filter(|(entry, _)| entry.dev == dev) {
            let _ = writeln!(section, "{} = \"{version}\"", entry.name);
        }
        section
    };
    text.push_str(&lines(false));
    let dev_lines = lines(true);
    if !dev_lines.is_empty() {
        text.push_str(&format!("\n[dev-dependencies]\n{dev_lines}"));
    }
    if let Some(compiler) = &options.compiler {
        let _ = write!(text, "\n[build]\ncompiler = \"{compiler}\"\n");
    }
    text
}

fn write_project(
    root: &Path,
    name: &str,
    options: &NewOptions,
    dependencies: &[(&RegistryEntry, String)],
    in_workspace: bool,
) -> Result<()> {
    let manifest = manifest_text(name, options, dependencies);
    manifest::parse(&manifest).context("kiln generated an invalid kiln.toml")?;
    write_new(&root.join(MANIFEST_NAME), &manifest)?;

    let uses_raylib = dependencies.iter().any(|(entry, _)| entry.name == "raylib");
    let src = root.join("src");
    let include = root.join("include").join(name);
    let kind = options.kind();
    match (kind, options.lang()) {
        (Kind::Bin, lang) => {
            let template = match (uses_raylib, lang) {
                (true, _) => RAYLIB_MAIN,
                (false, Lang::Cpp) if options.reflection => REFLECTION_MAIN,
                (false, Lang::Cpp) => CPP_MAIN,
                (false, Lang::C) => C_MAIN,
            };
            let file = if lang == Lang::Cpp { "main.cpp" } else { "main.c" };
            write_new(&src.join(file), &fill(template, name, kind))?;
        }
        (Kind::Lib | Kind::Shared, Lang::Cpp) => {
            write_new(&include.join(format!("{name}.hpp")), &fill(CPP_LIB_HEADER, name, kind))?;
            write_new(&src.join(format!("{name}.cpp")), &fill(CPP_LIB_SOURCE, name, kind))?;
        }
        (Kind::Lib | Kind::Shared, Lang::C) => {
            write_new(&include.join(format!("{name}.h")), &fill(C_LIB_HEADER, name, kind))?;
            write_new(&src.join(format!("{name}.c")), &fill(C_LIB_SOURCE, name, kind))?;
        }
    }

    if !in_workspace {
        write_new(&root.join(".clang-format"), CLANG_FORMAT)?;
        update_gitignore(root)?;
    }
    init_git(root);
    Ok(())
}

fn update_gitignore(root: &Path) -> Result<()> {
    let path = root.join(".gitignore");
    let mut text = fs::read_to_string(&path).unwrap_or_default();
    let missing: Vec<&str> = GITIGNORE_LINES.iter().copied().filter(|line| !text.lines().any(|existing| existing.trim() == *line)).collect();
    if missing.is_empty() {
        return Ok(());
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for line in missing {
        text.push_str(line);
        text.push('\n');
    }
    fs::write(&path, text).with_context(|| format!("could not write {}", path.display()))
}

fn init_git(root: &Path) {
    let inside_repo = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .is_ok_and(|output| output.status.success());
    if inside_repo {
        return;
    }
    let initialized = Command::new("git")
        .args(["init", "--quiet", "--initial-branch=main"])
        .arg(root)
        .status()
        .is_ok_and(|status| status.success());
    if !initialized {
        ui::warn("could not run `git init`, the project was created without a git repository");
    }
}
