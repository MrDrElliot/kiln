use crate::manifest::{current_platform, Kind, Lang, Manifest, Package};
use crate::profile::Profile;
use crate::project::Project;
use crate::resolve::{Graph, Link};
use crate::sources;
use anyhow::{bail, Result};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

const DEFAULT_UNITY_BATCH: u32 = 16;

const MINGW_AVX_WORKAROUND: &str = r#"
# MinGW GCC only aligns the stack to 16 bytes, so aligned AVX stores to the stack crash at random.
if(MINGW AND CMAKE_CXX_COMPILER_ID STREQUAL "GNU")
  include(CheckCXXCompilerFlag)
  check_cxx_compiler_flag("-Wa,-muse-unaligned-vector-move" KILN_HAS_UNALIGNED_VECTOR_MOVE)
  if(KILN_HAS_UNALIGNED_VECTOR_MOVE)
    add_compile_options("$<$<NOT:$<COMPILE_LANGUAGE:ASM_NASM>>:-Wa,-muse-unaligned-vector-move>")
  endif()
endif()
"#;

const REFLECTION_CHECK: &str = r#"
include(CheckCXXSourceCompiles)
set(CMAKE_REQUIRED_FLAGS "-std=c++26 -freflection")
check_cxx_source_compiles("constexpr auto kiln_probe = ^^int;\nint main() { return 0; }" KILN_HAS_REFLECTION)
unset(CMAKE_REQUIRED_FLAGS)
if(NOT KILN_HAS_REFLECTION)
  message(FATAL_ERROR "reflection = true needs a compiler with C++26 reflection (GCC 16 or newer), and ${CMAKE_CXX_COMPILER_ID} ${CMAKE_CXX_COMPILER_VERSION} does not have it. Run `kiln toolchain list` to see which compilers do.")
endif()
"#;

pub struct TestLayout {
    pub tests: Vec<PathBuf>,
    pub helpers: Vec<PathBuf>,
}

pub fn test_layout(root: &Path) -> TestLayout {
    let mut tests = Vec::new();
    let mut helpers = Vec::new();
    if let Ok(entries) = fs::read_dir(root.join("tests")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                helpers.extend(sources::files_under(&path).into_iter().filter(|file| sources::is_source(file)));
            } else if sources::is_source(&path) {
                tests.push(path);
            }
        }
    }
    tests.sort();
    helpers.sort();
    TestLayout { tests, helpers }
}

pub fn test_name(path: &Path) -> String {
    path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn test_output_name(member: &str, test: &Path) -> String {
    format!("{member}.{}", test_name(test))
}

pub fn tests_target(member: &str) -> String {
    format!("kiln_tests_{}", identifier(member))
}

pub fn quote(text: &str) -> String {
    let escaped = text.replace('\\', "\\\\").replace('"', "\\\"").replace('$', "\\$");
    format!("\"{escaped}\"")
}

pub fn quote_path(path: &Path) -> String {
    quote(&forward(path))
}

fn forward(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn identifier(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

fn join_quoted(items: &[String]) -> String {
    items.iter().map(|item| quote(item)).collect::<Vec<_>>().join(" ")
}

fn with_root(items: &[String], root: &Path) -> Vec<String> {
    let root = root.to_string_lossy().replace('\\', "/");
    items.iter().map(|item| item.replace("{root}", &root)).collect()
}

fn join_paths(root: &Path, items: &[String]) -> String {
    items.iter().map(|item| quote_path(&root.join(item))).collect::<Vec<_>>().join(" ")
}

fn std_feature(package: &Package) -> String {
    match package.lang {
        Lang::Cpp => format!("cxx_std_{}", package.standard()),
        Lang::C => format!("c_std_{}", package.standard()),
    }
}

#[derive(Debug, Default, Clone)]
pub struct Generated {
    pub include_dirs: Vec<PathBuf>,
    pub sources: Vec<PathBuf>,
}

pub struct Plan<'a> {
    pub project: &'a Project,
    pub graph: &'a Graph,
    pub active: &'a [bool],
    pub layouts: &'a [TestLayout],
    pub profile: &'a Profile,
    pub feature_defines: &'a [String],
    pub output_suffix: &'a str,
    pub output_dir: &'a Path,
    pub unit_outputs: &'a BTreeMap<PathBuf, PathBuf>,
    pub generated: &'a BTreeMap<PathBuf, Generated>,
}

struct Unit<'a> {
    root: &'a Path,
    manifest: &'a Manifest,
    links: &'a [Link],
    generated: Option<&'a Generated>,
}

impl Plan<'_> {
    fn units(&self) -> Vec<Unit<'_>> {
        let mut units: Vec<Unit<'_>> = self
            .graph
            .local_libs
            .iter()
            .map(|lib| Unit { root: &lib.root, manifest: &lib.manifest, links: &lib.links, generated: self.generated.get(&lib.root) })
            .collect();
        for ((member, links), active) in self.project.members.iter().zip(&self.graph.members).zip(self.active) {
            if *active && !member.manifest.package.kind.is_library() {
                units.push(Unit { root: &member.root, manifest: &member.manifest, links: &links.links, generated: self.generated.get(&member.root) });
            }
        }
        units
    }

    pub fn uses_shared_libraries(&self) -> bool {
        !self.profile.monolithic && self.units().iter().any(|unit| unit.manifest.package.kind == Kind::Shared)
    }

    fn uses_assembly(&self) -> bool {
        self.units().iter().any(|unit| {
            sources::select(unit.root, &unit.manifest.build).is_ok_and(|found| found.iter().any(|path| sources::is_assembly(path)))
                || unit.generated.is_some_and(|generated| generated.sources.iter().any(|path| sources::is_assembly(path)))
        })
    }

    fn uses_nasm(&self) -> bool {
        self.units().iter().any(|unit| unit_sources(unit).is_ok_and(|found| found.iter().any(|path| sources::is_nasm(path))))
    }

    fn unity_for(&self, manifest: &Manifest) -> Option<u32> {
        let enabled = self.profile.unity.unwrap_or(manifest.build.unity.unwrap_or(false));
        enabled.then(|| manifest.build.unity_batch.unwrap_or(DEFAULT_UNITY_BATCH))
    }
}

pub fn generate(plan: &Plan<'_>) -> Result<String> {
    let mut out = String::new();
    let project = plan.project;
    let shared = plan.uses_shared_libraries();
    let project_name = if project.is_workspace { "kiln_workspace" } else { project.members[0].name() };
    out.push_str("# Generated by kiln from kiln.toml. Changes here are overwritten on the next build.\n");
    out.push_str("cmake_minimum_required(VERSION 3.25)\n");
    out.push_str("set(CMAKE_POLICY_VERSION_MINIMUM 3.5)\n");
    let _ = writeln!(out, "project({project_name} LANGUAGES C CXX)");
    if plan.uses_assembly() {
        out.push_str("enable_language(ASM)\n");
    }
    if plan.uses_nasm() {
        out.push_str("set(CMAKE_ASM_NASM_COMPILE_OBJECT \"<CMAKE_ASM_NASM_COMPILER> <DEFINES> <INCLUDES> <FLAGS> -o <OBJECT> <SOURCE>\")\n");
        out.push_str("enable_language(ASM_NASM)\n");
    }
    let _ = writeln!(out, "set(CMAKE_RUNTIME_OUTPUT_DIRECTORY {})", quote_path(plan.output_dir));
    let _ = writeln!(out, "set(CMAKE_LIBRARY_OUTPUT_DIRECTORY {})", quote_path(plan.output_dir));
    out.push_str("set(CMAKE_EXPORT_COMPILE_COMMANDS ON)\n");
    out.push_str("set(BUILD_SHARED_LIBS OFF CACHE INTERNAL \"\")\n");
    let runtime = if shared { "MultiThreaded$<$<CONFIG:Debug>:Debug>DLL" } else { "MultiThreaded$<$<CONFIG:Debug>:Debug>" };
    let _ = writeln!(out, "set(CMAKE_MSVC_RUNTIME_LIBRARY \"{runtime}\" CACHE INTERNAL \"\")");
    out.push_str("set(CMAKE_POLICY_DEFAULT_CMP0091 NEW)\n");
    if shared {
        out.push_str("set(CMAKE_POSITION_INDEPENDENT_CODE ON)\nset(CMAKE_BUILD_RPATH_USE_ORIGIN ON)\n");
    }
    out.push_str(MINGW_AVX_WORKAROUND);
    let units = plan.units();
    if units.iter().any(|unit| unit.manifest.package.reflection) {
        out.push_str(REFLECTION_CHECK);
    }

    for dep in &plan.graph.externals {
        out.push('\n');
        for (key, value) in &dep.options {
            let _ = writeln!(out, "set({key} {} CACHE INTERNAL \"\")", quote(value));
        }
        let _ = writeln!(
            out,
            "add_subdirectory({} \"${{CMAKE_BINARY_DIR}}/deps/{}\" EXCLUDE_FROM_ALL SYSTEM)",
            quote_path(&dep.source_dir),
            identifier(&dep.name)
        );
    }

    out.push('\n');
    let mut global_defines: Vec<String> = plan.profile.defines.clone();
    global_defines.extend(plan.feature_defines.iter().cloned());
    if !global_defines.is_empty() {
        let _ = writeln!(out, "add_compile_definitions({})", join_quoted(&global_defines));
    }
    if !plan.profile.flags.is_empty() {
        let guarded: Vec<String> = plan.profile.flags.iter().map(|flag| not_nasm(flag)).collect();
        let _ = writeln!(out, "add_compile_options({})", join_quoted(&guarded));
    }
    if plan.profile.lto {
        out.push_str("set(CMAKE_INTERPROCEDURAL_OPTIMIZATION ON)\n");
    }

    let mut bases: BTreeMap<String, String> = BTreeMap::new();
    let mut artifacts: Vec<String> = Vec::new();
    for unit in &units {
        let name = unit.manifest.package.name.clone();
        let base = if unit.manifest.package.kind.is_library() {
            let (base, compiled) = emit_library(&mut out, plan, unit)?;
            if compiled {
                artifacts.push(name.clone());
            }
            base
        } else {
            artifacts.push(name.clone());
            emit_program(&mut out, plan, unit, shared)?
        };
        bases.insert(name, base);
    }

    if plan.layouts.iter().zip(plan.active).any(|(layout, active)| *active && !layout.tests.is_empty()) {
        out.push_str("\nadd_custom_target(kiln_tests)\n");
    }
    for (((member, links), layout), active) in project.members.iter().zip(&plan.graph.members).zip(plan.layouts).zip(plan.active) {
        if !active || layout.tests.is_empty() {
            continue;
        }
        let base = bases.get(member.name()).cloned().unwrap_or_else(|| member.name().to_owned());
        emit_tests(&mut out, plan, member.name(), &member.root, &member.manifest, &base, &links.test_links, layout, shared);
    }

    let mut listed = String::new();
    for name in &artifacts {
        let _ = write!(listed, "{name}=$<TARGET_FILE:{name}>\\n");
    }
    let _ = writeln!(out, "\nfile(GENERATE OUTPUT \"${{CMAKE_BINARY_DIR}}/{}\" CONTENT \"{listed}\")", crate::postbuild::ARTIFACTS_FILE);
    Ok(out)
}

fn not_nasm(flag: &str) -> String {
    format!("$<$<NOT:$<COMPILE_LANGUAGE:ASM_NASM>>:{flag}>")
}

fn default_nasm_format() -> &'static str {
    match current_platform() {
        "windows" => "win64",
        "macos" => "macho64",
        _ => "elf64",
    }
}

fn split_nasm(sources: Vec<PathBuf>) -> (Vec<PathBuf>, Vec<PathBuf>) {
    sources.into_iter().partition(|path| !sources::is_nasm(path))
}

fn emit_nasm_objects(out: &mut String, unit: &Unit<'_>, nasm: &[PathBuf], attach_to: &str, scope: &str) {
    if nasm.is_empty() {
        return;
    }
    let build = &unit.manifest.build;
    let target = format!("kiln_{}_nasm", identifier(&unit.manifest.package.name));
    let listed: Vec<String> = nasm.iter().map(|source| quote_path(source)).collect();
    let _ = writeln!(out, "add_library({target} OBJECT {})", listed.join(" "));
    let includes = format!("{} {}", join_paths(unit.root, &build.include_dirs()), join_paths(unit.root, &build.private_include_dirs()));
    let _ = writeln!(out, "target_include_directories({target} PRIVATE {includes})");
    let mut flags = with_root(&build.nasm_flags, unit.root);
    if !flags.iter().any(|flag| flag.starts_with("-f")) {
        flags.splice(0..0, ["-f".to_owned(), default_nasm_format().to_owned()]);
    }
    let _ = writeln!(out, "target_compile_options({target} PRIVATE {})", join_quoted(&flags));
    let _ = writeln!(out, "target_sources({attach_to} {scope} $<TARGET_OBJECTS:{target}>)");
}

fn unit_sources(unit: &Unit<'_>) -> Result<Vec<PathBuf>> {
    let mut selected = sources::select(unit.root, &unit.manifest.build)?;
    if let Some(generated) = unit.generated {
        selected.extend(generated.sources.iter().cloned());
    }
    Ok(selected)
}

fn emit_links(out: &mut String, target: &str, links: &[Link], public_scope: &str) {
    let public: Vec<&str> = links.iter().filter(|link| !link.private).map(|link| link.target.as_str()).collect();
    let private: Vec<&str> = links.iter().filter(|link| link.private).map(|link| link.target.as_str()).collect();
    if !public.is_empty() {
        let _ = writeln!(out, "target_link_libraries({target} {public_scope} {})", public.join(" "));
    }
    if !private.is_empty() {
        let scope = if public_scope == "INTERFACE" { "INTERFACE" } else { "PRIVATE" };
        let _ = writeln!(out, "target_link_libraries({target} {scope} {})", private.join(" "));
    }
}

fn compiler_condition(compiler: &str) -> &'static str {
    match compiler {
        "msvc" => "$<CXX_COMPILER_ID:MSVC>",
        "gcc" => "$<CXX_COMPILER_ID:GNU>",
        _ => "$<CXX_COMPILER_ID:Clang,AppleClang>",
    }
}

fn conditional(condition: &str, items: &[String]) -> String {
    items
        .iter()
        .map(|item| {
            let safe = item.replace('>', "$<ANGLE-R>").replace(',', "$<COMMA>").replace(';', "$<SEMICOLON>");
            format!("\"$<{condition}:{}>\"", safe.replace('\\', "\\\\").replace('"', "\\\""))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn emit_conditional(out: &mut String, command: &str, target: &str, scope: &str, condition: &str, items: &[String]) {
    if !items.is_empty() {
        let _ = writeln!(out, "{command}({target} {scope} {})", conditional(condition, items));
    }
}

fn emit_warning_flags(out: &mut String, target: &str, as_errors: &[String], disabled: &[String], only: Option<&str>) {
    let flags = crate::warnings::flags(as_errors, disabled);
    let gnu = match only {
        Some(compiler) => compiler_condition(compiler).to_owned(),
        None => "$<NOT:$<CXX_COMPILER_ID:MSVC>>".to_owned(),
    };
    if only.is_none() || only == Some("msvc") {
        emit_conditional(out, "target_compile_options", target, "PRIVATE", "$<CXX_COMPILER_ID:MSVC>", &flags.msvc);
    }
    if only != Some("msvc") {
        emit_conditional(out, "target_compile_options", target, "PRIVATE", &gnu, &flags.gnu);
        emit_conditional(out, "target_compile_options", target, "PRIVATE", &format!("$<AND:{gnu},$<COMPILE_LANGUAGE:CXX>>"), &flags.gnu_cxx);
    }
}

fn emit_compiler_link_flags(out: &mut String, target: &str, unit: &Unit<'_>) {
    for (compiler, settings) in unit.manifest.build.compilers() {
        if let Some(settings) = settings {
            emit_conditional(out, "target_link_options", target, "PRIVATE", compiler_condition(compiler), &with_root(&settings.link_flags, unit.root));
        }
    }
}

fn emit_usage(out: &mut String, target: &str, scope: &str, unit: &Unit<'_>) {
    let manifest = unit.manifest;
    let build = &manifest.build;
    let _ = writeln!(out, "target_compile_features({target} {scope} {})", std_feature(&manifest.package));
    if manifest.package.reflection {
        let _ = writeln!(out, "target_compile_options({target} {scope} \"$<$<COMPILE_LANGUAGE:CXX>:-freflection>\")");
    }
    for (compiler, settings) in build.compilers() {
        if let Some(settings) = settings {
            let condition = compiler_condition(compiler);
            emit_conditional(out, "target_compile_definitions", target, scope, condition, &settings.public_defines);
            emit_conditional(out, "target_link_libraries", target, scope, condition, &settings.libs);
        }
    }
    if !build.public_defines.is_empty() {
        let _ = writeln!(out, "target_compile_definitions({target} {scope} {})", join_quoted(&build.public_defines));
    }
    for lib in &build.libs {
        let found = |candidates: &[String]| -> Option<PathBuf> {
            build.lib_dirs.iter().flat_map(|dir| candidates.iter().map(move |file| unit.root.join(dir).join(file))).find(|path| path.is_file())
        };
        let msvc_file = found(&[format!("{lib}.lib")]);
        let gnu_file = found(&[format!("lib{lib}.dll.a"), format!("lib{lib}.a"), format!("{lib}.lib")]);
        if msvc_file.is_none() && gnu_file.is_none() {
            let _ = writeln!(out, "target_link_libraries({target} {scope} {})", quote(lib));
            continue;
        }
        let pick = |file: &Option<PathBuf>| file.as_deref().map(quote_path).unwrap_or_else(|| quote(lib));
        let _ = writeln!(
            out,
            "if(MSVC OR CMAKE_CXX_SIMULATE_ID STREQUAL \"MSVC\")\n  target_link_libraries({target} {scope} {})\nelse()\n  target_link_libraries({target} {scope} {})\nendif()",
            pick(&msvc_file),
            pick(&gnu_file)
        );
    }
    if !build.lib_dirs.is_empty() {
        let _ = writeln!(out, "target_link_directories({target} {scope} {})", join_paths(unit.root, &build.lib_dirs));
    }
    if !build.delay_load.is_empty() {
        let options: Vec<String> = build.delay_load.iter().map(|dll| quote(&format!("/DELAYLOAD:{dll}"))).collect();
        let _ = writeln!(
            out,
            "if(MSVC)\n  target_link_options({target} {scope} {})\n  target_link_libraries({target} {scope} delayimp)\nendif()",
            options.join(" ")
        );
    }
}

fn emit_compile_settings(out: &mut String, plan: &Plan<'_>, target: &str, unit: &Unit<'_>, sources: &[PathBuf]) -> Result<()> {
    let manifest = unit.manifest;
    let build = &manifest.build;
    let root = unit.root;
    let _ = writeln!(out, "set_target_properties({target} PROPERTIES CXX_EXTENSIONS OFF C_EXTENSIONS OFF)");
    if build.warnings() {
        let _ = writeln!(
            out,
            "if(MSVC)\n  target_compile_options({target} PRIVATE /W4)\nelse()\n  target_compile_options({target} PRIVATE -Wall -Wextra)\nendif()"
        );
    }
    if !build.defines.is_empty() {
        let _ = writeln!(out, "target_compile_definitions({target} PRIVATE {})", join_quoted(&build.defines));
    }
    if !build.flags.is_empty() {
        let _ = writeln!(out, "target_compile_options({target} PRIVATE {})", join_quoted(&with_root(&build.flags, unit.root)));
    }
    emit_warning_flags(out, target, &build.warnings_as_errors, &build.disabled_warnings, None);
    for (compiler, settings) in build.compilers() {
        if let Some(settings) = settings {
            let condition = compiler_condition(compiler);
            emit_conditional(out, "target_compile_definitions", target, "PRIVATE", condition, &settings.defines);
            emit_conditional(out, "target_compile_options", target, "PRIVATE", condition, &with_root(&settings.flags, unit.root));
            emit_warning_flags(out, target, &settings.warnings_as_errors, &settings.disabled_warnings, Some(compiler));
        }
    }
    if let Some(pch) = &build.pch {
        let header = forward(&root.join(pch)).replace('"', "\\\"");
        let entry = match manifest.package.lang {
            Lang::Cpp => format!("\"$<$<COMPILE_LANGUAGE:CXX>:{header}>\""),
            Lang::C => format!("\"{header}\""),
        };
        let _ = writeln!(out, "target_precompile_headers({target} PRIVATE {entry})");
    }
    for header in &build.force_include {
        let path = forward(&root.join(header));
        let _ = writeln!(
            out,
            "if(MSVC)\n  target_compile_options({target} PRIVATE {})\nelse()\n  target_compile_options({target} PRIVATE {})\nendif()",
            quote(&format!("/FI{path}")),
            quote(&format!("SHELL:-include \"{path}\""))
        );
    }
    if build.rtti == Some(false) {
        let _ = writeln!(
            out,
            "if(MSVC)\n  target_compile_options({target} PRIVATE \"$<$<COMPILE_LANGUAGE:CXX>:/GR->\")\nelse()\n  target_compile_options({target} PRIVATE \"$<$<COMPILE_LANGUAGE:CXX>:-fno-rtti>\")\nendif()"
        );
    }
    if build.exceptions == Some(false) {
        let _ = writeln!(
            out,
            "if(MSVC)\n  target_compile_options({target} PRIVATE \"$<$<COMPILE_LANGUAGE:CXX>:/EHs-c->\")\n  target_compile_definitions({target} PRIVATE _HAS_EXCEPTIONS=0)\nelse()\n  target_compile_options({target} PRIVATE \"$<$<COMPILE_LANGUAGE:CXX>:-fno-exceptions>\")\nendif()"
        );
    }
    if let Some(batch) = plan.unity_for(manifest) {
        let _ = writeln!(out, "set_target_properties({target} PROPERTIES UNITY_BUILD ON UNITY_BUILD_BATCH_SIZE {batch})");
    }
    for (key, settings) in &build.files {
        let matched: Vec<&PathBuf> =
            sources.iter().filter(|source| sources::file_key_matches(key, &sources::relative(root, source))).collect();
        if matched.is_empty() {
            continue;
        }
        for source in matched {
            let mut properties = String::new();
            if !settings.flags.is_empty() {
                let _ = write!(properties, " COMPILE_OPTIONS {}", quote(&settings.flags.join(";")));
            }
            if settings.unity == Some(false) {
                properties.push_str(" SKIP_UNITY_BUILD_INCLUSION ON");
            }
            if !properties.is_empty() {
                let _ = writeln!(out, "set_source_files_properties({} PROPERTIES{properties})", quote_path(source));
            }
        }
    }
    Ok(())
}

fn check_file_keys(unit: &Unit<'_>, sources: &[PathBuf]) -> Result<()> {
    for key in unit.manifest.build.files.keys() {
        if !sources.iter().any(|source| sources::file_key_matches(key, &sources::relative(unit.root, source))) {
            bail!("[build.files.\"{key}\"] in `{}` matches none of its source files", unit.manifest.package.name);
        }
    }
    Ok(())
}

fn emit_export_macro(out: &mut String, plan: &Plan<'_>, target: &str, unit: &Unit<'_>, compiled: bool) {
    let manifest = unit.manifest;
    let Some(name) = manifest.build.export_macro_name(&manifest.package) else {
        return;
    };
    if compiled && manifest.package.kind == Kind::Shared && !plan.profile.monolithic {
        let _ = writeln!(
            out,
            "if(WIN32)\n  target_compile_definitions({target} PRIVATE {} INTERFACE {})\nelse()\n  target_compile_definitions({target} PUBLIC {})\n  set_target_properties({target} PROPERTIES CXX_VISIBILITY_PRESET hidden C_VISIBILITY_PRESET hidden VISIBILITY_INLINES_HIDDEN ON)\nendif()",
            quote(&format!("{name}=__declspec(dllexport)")),
            quote(&format!("{name}=__declspec(dllimport)")),
            quote(&format!("{name}=__attribute__((visibility(\"default\")))"))
        );
    } else {
        let scope = if compiled { "PUBLIC" } else { "INTERFACE" };
        let _ = writeln!(out, "target_compile_definitions({target} {scope} {})", quote(&format!("{name}=")));
    }
}

fn generated_includes(unit: &Unit<'_>) -> String {
    let Some(generated) = unit.generated else {
        return String::new();
    };
    let mut text = String::new();
    for dir in &generated.include_dirs {
        text.push(' ');
        text.push_str(&quote_path(dir));
    }
    text
}

fn emit_library(out: &mut String, plan: &Plan<'_>, unit: &Unit<'_>) -> Result<(String, bool)> {
    let manifest = unit.manifest;
    let build = &manifest.build;
    let name = &manifest.package.name;
    let all_sources = unit_sources(unit)?;
    check_file_keys(unit, &all_sources)?;
    let (sources, nasm) = split_nasm(all_sources);
    let public_includes = format!("{}{}", join_paths(unit.root, &build.include_dirs()), generated_includes(unit));
    out.push('\n');
    if sources.is_empty() && nasm.is_empty() {
        let _ = writeln!(out, "add_library({name} INTERFACE)");
        let _ = writeln!(out, "target_include_directories({name} INTERFACE {public_includes})");
        emit_usage(out, name, "INTERFACE", unit);
        emit_links(out, name, unit.links, "INTERFACE");
        emit_export_macro(out, plan, name, unit, false);
        return Ok((name.clone(), false));
    }
    let binary = if manifest.package.kind == Kind::Shared && !plan.profile.monolithic { "SHARED" } else { "STATIC" };
    let listed: Vec<String> = sources.iter().map(|source| quote_path(source)).collect();
    let _ = writeln!(out, "add_library({name} {binary} {})", listed.join(" "));
    let _ = writeln!(
        out,
        "target_include_directories({name} PUBLIC {public_includes} PRIVATE {})",
        join_paths(unit.root, &build.private_include_dirs())
    );
    emit_usage(out, name, "PUBLIC", unit);
    emit_links(out, name, unit.links, "PUBLIC");
    emit_export_macro(out, plan, name, unit, true);
    emit_compile_settings(out, plan, name, unit, &sources)?;
    emit_nasm_objects(out, unit, &nasm, name, "PRIVATE");
    if binary == "SHARED" {
        emit_output_name(out, plan, name);
        emit_unit_output(out, plan, name, unit.root);
        let _ = writeln!(out, "if(WIN32)\n  set_target_properties({name} PROPERTIES PREFIX \"\")\nendif()");
        if !build.link_flags.is_empty() {
            let _ = writeln!(out, "target_link_options({name} PRIVATE {})", join_quoted(&with_root(&build.link_flags, unit.root)));
        }
        emit_compiler_link_flags(out, name, unit);
    }
    Ok((name.clone(), true))
}

fn emit_unit_output(out: &mut String, plan: &Plan<'_>, target: &str, root: &Path) {
    if let Some(dir) = plan.unit_outputs.get(root) {
        let _ = writeln!(out, "set_target_properties({target} PROPERTIES RUNTIME_OUTPUT_DIRECTORY {0} LIBRARY_OUTPUT_DIRECTORY {0})", quote_path(dir));
    }
}

fn emit_output_name(out: &mut String, plan: &Plan<'_>, target: &str) {
    if !plan.output_suffix.is_empty() {
        let _ = writeln!(out, "set_target_properties({target} PROPERTIES OUTPUT_NAME {})", quote(&format!("{target}{}", plan.output_suffix)));
    }
}

fn emit_static_link(out: &mut String, target: &str, lang: Lang, shared: bool) {
    if shared {
        return;
    }
    let _ = writeln!(out, "if(MINGW)\n  target_link_options({target} PRIVATE -static)");
    if lang == Lang::Cpp {
        let _ = writeln!(
            out,
            "  if(CMAKE_CXX_COMPILER_ID STREQUAL \"GNU\" AND CMAKE_CXX_COMPILER_VERSION VERSION_GREATER_EQUAL 14)\n    target_link_libraries({target} PRIVATE stdc++exp)\n  endif()"
        );
    }
    out.push_str("endif()\n");
}

fn emit_stdcxx_exp(out: &mut String, target: &str, lang: Lang) {
    if lang == Lang::Cpp {
        let _ = writeln!(
            out,
            "if(MINGW AND CMAKE_CXX_COMPILER_ID STREQUAL \"GNU\" AND CMAKE_CXX_COMPILER_VERSION VERSION_GREATER_EQUAL 14)\n  target_link_libraries({target} PRIVATE stdc++exp)\nendif()"
        );
    }
}

fn emit_program(out: &mut String, plan: &Plan<'_>, unit: &Unit<'_>, shared: bool) -> Result<String> {
    let manifest = unit.manifest;
    let build = &manifest.build;
    let name = &manifest.package.name;
    let ident = identifier(name);
    let usage = format!("kiln_{ident}_usage");
    let core = format!("kiln_{ident}_core");
    let all_sources = unit_sources(unit)?;
    check_file_keys(unit, &all_sources)?;
    if all_sources.is_empty() {
        bail!("`{name}` is a program but has no source files, add some under src/ or set `sources` in [build]");
    }
    let (sources, nasm) = split_nasm(all_sources);
    let mains: Vec<&PathBuf> = sources
        .iter()
        .filter(|source| source.file_stem().is_some_and(|stem| stem.eq_ignore_ascii_case("main")))
        .collect();
    let main = (mains.len() == 1).then(|| mains[0].clone());
    let others: Vec<&PathBuf> = sources.iter().filter(|source| Some(*source) != main.as_ref()).collect();
    let has_core = main.is_some() && !others.is_empty();

    out.push('\n');
    let _ = writeln!(out, "add_library({usage} INTERFACE)");
    let includes = format!(
        "{} {}{}",
        join_paths(unit.root, &build.include_dirs()),
        join_paths(unit.root, &build.private_include_dirs()),
        generated_includes(unit)
    );
    let _ = writeln!(out, "target_include_directories({usage} INTERFACE {includes})");
    emit_usage(out, &usage, "INTERFACE", unit);
    emit_links(out, &usage, unit.links, "INTERFACE");

    match &main {
        Some(main) if has_core => {
            let listed: Vec<String> = others.iter().map(|source| quote_path(source)).collect();
            let _ = writeln!(out, "add_library({core} OBJECT {})", listed.join(" "));
            let _ = writeln!(out, "target_link_libraries({core} PUBLIC {usage})");
            emit_compile_settings(out, plan, &core, unit, &sources)?;
            emit_nasm_objects(out, unit, &nasm, &core, "INTERFACE");
            let _ = writeln!(out, "add_executable({name} {})", quote_path(main));
            let _ = writeln!(out, "target_link_libraries({name} PRIVATE {core})");
        }
        _ => {
            let listed: Vec<String> = sources.iter().map(|source| quote_path(source)).collect();
            let _ = writeln!(out, "add_executable({name} {})", listed.join(" "));
            let _ = writeln!(out, "target_link_libraries({name} PRIVATE {usage})");
            emit_nasm_objects(out, unit, &nasm, name, "PRIVATE");
        }
    }
    emit_compile_settings(out, plan, name, unit, &sources)?;
    emit_output_name(out, plan, name);
    emit_unit_output(out, plan, name, unit.root);
    if !build.link_flags.is_empty() {
        let _ = writeln!(out, "target_link_options({name} PRIVATE {})", join_quoted(&with_root(&build.link_flags, unit.root)));
    }
    emit_compiler_link_flags(out, name, unit);
    emit_static_link(out, name, manifest.package.lang, shared);
    if shared {
        emit_stdcxx_exp(out, name, manifest.package.lang);
    }
    Ok(if has_core { core } else { usage })
}

#[allow(clippy::too_many_arguments)]
fn emit_tests(
    out: &mut String,
    plan: &Plan<'_>,
    member: &str,
    root: &Path,
    manifest: &Manifest,
    base: &str,
    test_links: &[Link],
    layout: &TestLayout,
    shared: bool,
) {
    let helpers: Vec<String> = layout.helpers.iter().map(|helper| quote_path(helper)).collect();
    let group = tests_target(member);
    let _ = writeln!(out, "\nadd_custom_target({group})\nadd_dependencies(kiln_tests {group})");
    let unit = Unit { root, manifest, links: test_links, generated: None };
    for test in &layout.tests {
        let target = format!("kiln_test_{}_{}", identifier(member), identifier(&test_name(test)));
        let mut listed = vec![quote_path(test)];
        listed.extend(helpers.iter().cloned());
        out.push('\n');
        let _ = writeln!(out, "add_executable({target} EXCLUDE_FROM_ALL {})", listed.join(" "));
        let _ = writeln!(out, "set_target_properties({target} PROPERTIES OUTPUT_NAME {})", quote(&test_output_name(member, test)));
        emit_unit_output(out, plan, &target, root);
        let _ = writeln!(
            out,
            "target_include_directories({target} PRIVATE {} {})",
            quote_path(&root.join("src")),
            quote_path(&root.join("tests"))
        );
        let mut links = vec![base.to_owned()];
        links.extend(test_links.iter().map(|link| link.target.clone()));
        let _ = writeln!(out, "target_link_libraries({target} PRIVATE {})", links.join(" "));
        let _ = emit_compile_settings(out, plan, &target, &unit, &[]);
        emit_static_link(out, &target, manifest.package.lang, shared);
        if shared {
            emit_stdcxx_exp(out, &target, manifest.package.lang);
        }
        let _ = writeln!(out, "add_dependencies({group} {target})");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_compiler_specific_items_safely() {
        let text = conditional("$<CXX_COMPILER_ID:GNU>", &["-Wl,--as-needed".to_owned(), "/bigobj".to_owned()]);
        assert_eq!(text, "\"$<$<CXX_COMPILER_ID:GNU>:-Wl$<COMMA>--as-needed>\" \"$<$<CXX_COMPILER_ID:GNU>:/bigobj>\"");
    }

    #[test]
    fn quotes_paths_and_specials() {
        assert_eq!(quote_path(Path::new(r"C:\Users\me\src")), "\"C:/Users/me/src\"");
        assert_eq!(quote("FOO=\"a b\""), "\"FOO=\\\"a b\\\"\"");
        assert_eq!(quote("${HOME}"), "\"\\${HOME}\"");
    }
}
