use crate::commands::{resolve_registry_version, split_spec};
use crate::manifest::{self, Kind, Lang, MANIFEST_NAME};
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
}

impl NewOptions {
    fn kind(&self) -> Kind {
        if self.lib {
            Kind::Lib
        } else {
            Kind::Bin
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
            (Lang::C, Kind::Bin) => "C program",
            (Lang::C, Kind::Lib) => "C library",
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
    int add(int a, int b);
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

int @IDENT@_add(int a, int b);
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
    let dependencies = resolve_with(options)?;
    fs::create_dir_all(&root).with_context(|| format!("could not create {}", root.display()))?;
    write_project(&root, name, options, &dependencies)?;
    ui::status("Created", &format!("{} `{name}`", options.describe()));
    let next = if options.lib { "kiln build" } else { "kiln run" };
    eprintln!("\nNext:\n    cd {name}\n    {next}");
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
    let dependencies = resolve_with(options)?;
    write_project(cwd, &name, options, &dependencies)?;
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

fn fill(template: &str, name: &str) -> String {
    template.replace("@NAME@", name).replace("@IDENT@", &name.replace('-', "_"))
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
    if options.kind() == Kind::Lib {
        text.push_str("kind = \"lib\"\n");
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

fn write_project(root: &Path, name: &str, options: &NewOptions, dependencies: &[(&RegistryEntry, String)]) -> Result<()> {
    let manifest = manifest_text(name, options, dependencies);
    manifest::parse(&manifest).context("kiln generated an invalid kiln.toml")?;
    write_new(&root.join(MANIFEST_NAME), &manifest)?;

    let uses_raylib = dependencies.iter().any(|(entry, _)| entry.name == "raylib");
    let src = root.join("src");
    let include = root.join("include").join(name);
    match (options.kind(), options.lang()) {
        (Kind::Bin, lang) => {
            let template = match (uses_raylib, lang) {
                (true, _) => RAYLIB_MAIN,
                (false, Lang::Cpp) if options.reflection => REFLECTION_MAIN,
                (false, Lang::Cpp) => CPP_MAIN,
                (false, Lang::C) => C_MAIN,
            };
            let file = if lang == Lang::Cpp { "main.cpp" } else { "main.c" };
            write_new(&src.join(file), &fill(template, name))?;
        }
        (Kind::Lib, Lang::Cpp) => {
            write_new(&include.join(format!("{name}.hpp")), &fill(CPP_LIB_HEADER, name))?;
            write_new(&src.join(format!("{name}.cpp")), &fill(CPP_LIB_SOURCE, name))?;
        }
        (Kind::Lib, Lang::C) => {
            write_new(&include.join(format!("{name}.h")), &fill(C_LIB_HEADER, name))?;
            write_new(&src.join(format!("{name}.c")), &fill(C_LIB_SOURCE, name))?;
        }
    }

    write_new(&root.join(".clang-format"), CLANG_FORMAT)?;
    update_gitignore(root)?;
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
