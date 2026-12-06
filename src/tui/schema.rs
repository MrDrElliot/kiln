#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Kinds,
    Languages,
    Standards,
    Compilers,
    Profiles,
    Features,
    Platforms,
    Programs,
    Components,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Bool,
    Text,
    Number,
    List,
    Choice(Source),
    NumberChoice(Source),
    Multi(Source),
    FeatureDefault,
    ExportMacro,
}

#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: FieldKind,
    pub table: Option<&'static [&'static str]>,
}

const fn field(key: &'static str, label: &'static str, kind: FieldKind, help: &'static str) -> Field {
    Field { key, label, help, kind, table: None }
}

const fn field_in(table: &'static [&'static str], key: &'static str, label: &'static str, kind: FieldKind, help: &'static str) -> Field {
    Field { key, label, help, kind, table: Some(table) }
}

pub const PACKAGE_FIELDS: &[Field] = &[
    field("name", "Name", FieldKind::Text, "The project's name, also the name of the program or library it builds."),
    field("version", "Version", FieldKind::Text, "Shown in build messages. Defaults to 0.1.0."),
    field("kind", "Kind", FieldKind::Choice(Source::Kinds), "bin builds a program, lib a static library, shared a DLL or .so."),
    field("lang", "Language", FieldKind::Choice(Source::Languages), "cpp or c. Defaults to cpp."),
    field("std", "Standard", FieldKind::NumberChoice(Source::Standards), "The C++ or C standard. Defaults to C++23 or C17."),
    field("reflection", "C++26 reflection", FieldKind::Bool, "Adds -freflection. Needs std 26 and a compiler that supports it."),
    field(
        "required-features",
        "Required features",
        FieldKind::Multi(Source::Features),
        "Leave this project out of every build unless these features are on.",
    ),
];

pub const SINGLE_PROJECT_EXTRA_FIELDS: &[Field] = &[field_in(
    &["output"],
    "dir",
    "Output folder",
    FieldKind::Text,
    "Where programs and shared libraries go, such as bin/{profile}. Defaults to target/<profile>.",
)];

pub const BUILD_FIELDS: &[Field] = &[
    field("compiler", "Compiler", FieldKind::Choice(Source::Compilers), "gcc, clang, msvc, default or a registered toolchain."),
    field("freestanding", "Freestanding", FieldKind::Bool, "Build for no operating system, such as a kernel. Uses only your own flags to link."),
    field("warnings", "Warnings", FieldKind::Bool, "-Wall -Wextra, or /W4 with MSVC. On unless turned off."),
    field("sources", "Sources", FieldKind::List, "Globs, folders or files to compile. Defaults to src/**."),
    field("exclude", "Exclude", FieldKind::List, "Globs or folders to leave out of the sources."),
    field("include", "Public includes", FieldKind::List, "Header folders for this project and its users. Defaults to include."),
    field("private-include", "Private includes", FieldKind::List, "Header folders for this project alone. Defaults to src."),
    field("defines", "Defines", FieldKind::List, "Defines for this project alone, such as APP_LOGGING or LEVEL=2."),
    field("public-defines", "Public defines", FieldKind::List, "Defines for this project and everything that uses it."),
    field("flags", "Compiler flags", FieldKind::List, "Extra compiler options."),
    field("link-flags", "Linker flags", FieldKind::List, "Extra linker options for programs and shared libraries."),
    field("libs", "Libraries", FieldKind::List, "Libraries to link, such as opengl32 or a prebuilt SDK's library."),
    field("lib-dirs", "Library folders", FieldKind::List, "Folders to find libraries in, for prebuilt SDKs."),
    field("runtime-files", "Runtime files", FieldKind::List, "Files such as DLLs to copy next to the programs."),
    field("optional-runtime-files", "Optional runtime files", FieldKind::List, "Like runtime files, skipped when missing."),
    field("delay-load", "Delay-load DLLs", FieldKind::List, "DLLs MSVC loads on first use instead of at startup."),
    field("pch", "Precompiled header", FieldKind::Text, "A header compiled once and reused, such as src/pch.hpp."),
    field("force-include", "Force-include", FieldKind::List, "Headers included ahead of every source file."),
    field("unity", "Unity build", FieldKind::Bool, "Compile several sources as one file for faster full builds."),
    field("unity-batch", "Unity batch size", FieldKind::Number, "How many sources go into each unity file. Defaults to 16."),
    field("rtti", "RTTI", FieldKind::Bool, "Off removes typeid and dynamic_cast support."),
    field("exceptions", "Exceptions", FieldKind::Bool, "Off builds with exceptions disabled."),
    field("export-macro", "Export macro", FieldKind::ExportMacro, "Name of the DLL export macro, or false. Defaults to <NAME>_API."),
];

pub const PROFILE_FIELDS: &[Field] = &[
    field("inherits", "Inherits", FieldKind::Choice(Source::Profiles), "The profile this one starts from. Settings below add to it."),
    field("optimize", "Optimize", FieldKind::Bool, "Optimize the code."),
    field("debug-info", "Debug info", FieldKind::Bool, "Keep debug information for debuggers and crash reports."),
    field("lto", "Link-time optimization", FieldKind::Bool, "Optimize across the whole program when linking."),
    field("monolithic", "Monolithic", FieldKind::Bool, "Build shared libraries as static ones, for a single executable."),
    field("unity", "Unity builds", FieldKind::Bool, "Turn unity builds on or off for every project."),
    field("features", "Features", FieldKind::Multi(Source::Features), "Features this profile turns on."),
    field("defines", "Defines", FieldKind::List, "Defines for every project built with this profile."),
    field("flags", "Compiler flags", FieldKind::List, "Compiler flags for every project built with this profile."),
    field("suffix", "Name suffix", FieldKind::Text, "Added to program and shared library names, such as -Profiling."),
    field("output-dir", "Output folder", FieldKind::Text, "Where this profile's programs go, such as bin/{profile}."),
];

pub const FEATURE_FIELDS: &[Field] = &[
    field("default", "Default", FieldKind::FeatureDefault, "Off, on, or on in chosen profiles. -F name=on or =off changes one build."),
    field("defines", "Defines", FieldKind::List, "Defines added to every project while the feature is on."),
    field("description", "Description", FieldKind::Text, "One line shown in kiln info and here."),
    field("suffix", "Name suffix", FieldKind::Text, "Added to program and shared library names while on, such as -Tools."),
];

pub const REGISTRY_DEPENDENCY_FIELDS: &[Field] = &[
    field("version", "Version", FieldKind::Text, "The release to use. kiln update moves it to the newest."),
    field("components", "Components", FieldKind::Multi(Source::Components), "Optional parts of the library, such as imgui's backends."),
    field("private", "Private", FieldKind::Bool, "Link it into this project only, without passing it on to users."),
    field("feature", "Only with feature", FieldKind::Choice(Source::Features), "Only link it while this feature is on."),
    field("platform", "Only on platform", FieldKind::Choice(Source::Platforms), "Only link it on this platform."),
    field("targets", "CMake targets", FieldKind::List, "The CMake targets to link, when they differ from the defaults."),
];

pub const GIT_DEPENDENCY_FIELDS: &[Field] = &[
    field("git", "Git URL", FieldKind::Text, "The repository to clone."),
    field("tag", "Tag", FieldKind::Text, "The tag to check out."),
    field("branch", "Branch", FieldKind::Text, "The branch to check out, when there is no tag."),
    field("rev", "Commit", FieldKind::Text, "The exact commit to check out."),
    field("subdir", "Subfolder", FieldKind::Text, "The folder inside the repository that holds its CMakeLists.txt."),
    field("targets", "CMake targets", FieldKind::List, "The CMake targets to link. Defaults to the dependency's name."),
    field("private", "Private", FieldKind::Bool, "Link it into this project only, without passing it on to users."),
    field("feature", "Only with feature", FieldKind::Choice(Source::Features), "Only link it while this feature is on."),
    field("platform", "Only on platform", FieldKind::Choice(Source::Platforms), "Only link it on this platform."),
];

pub const PATH_DEPENDENCY_FIELDS: &[Field] = &[
    field("path", "Folder", FieldKind::Text, "A folder with a kiln.toml or a CMakeLists.txt, relative to this project."),
    field("targets", "CMake targets", FieldKind::List, "For CMake folders, the targets to link."),
    field("private", "Private", FieldKind::Bool, "Link it into this project only, without passing it on to users."),
    field("feature", "Only with feature", FieldKind::Choice(Source::Features), "Only link it while this feature is on."),
    field("platform", "Only on platform", FieldKind::Choice(Source::Platforms), "Only link it on this platform."),
];

pub const WORKSPACE_FIELDS: &[Field] = &[
    field_in(&["workspace"], "default-run", "Default program", FieldKind::Choice(Source::Programs), "What kiln run starts at the workspace root."),
    field_in(&["build"], "compiler", "Compiler", FieldKind::Choice(Source::Compilers), "The compiler for the whole workspace."),
    field_in(&["build"], "freestanding", "Freestanding", FieldKind::Bool, "Build every member for no operating system, such as a kernel and its bootloader."),
    field_in(&["output"], "dir", "Output folder", FieldKind::Text, "Where programs and shared libraries go, such as bin/{profile}."),
];

pub const STANDARDS_CPP: &[&str] = &["11", "14", "17", "20", "23", "26"];
pub const STANDARDS_C: &[&str] = &["99", "11", "17", "23"];
