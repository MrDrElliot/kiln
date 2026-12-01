use crate::cmake_gen::{self, TestLayout};
use crate::manifest::Kind;
use crate::msvc;
use crate::project::{Member, Project};
use crate::resolve;
use crate::toolchain::{self, Toolchain};
use crate::ui;
use anyhow::{bail, Context, Result};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

#[derive(Debug, Clone, Copy)]
pub enum Profile {
    Debug,
    Release,
}

impl Profile {
    pub fn dir_name(self) -> &'static str {
        match self {
            Profile::Debug => "debug",
            Profile::Release => "release",
        }
    }

    fn build_type(self) -> &'static str {
        match self {
            Profile::Debug => "Debug",
            Profile::Release => "Release",
        }
    }
}

#[derive(clap::Args, Debug, Clone, Default)]
pub struct BuildOptions {
    #[arg(short, long, help = "Build with optimizations")]
    pub release: bool,
    #[arg(long, help = "Compiler or toolchain to use for this build instead of the one in kiln.toml")]
    pub compiler: Option<String>,
    #[arg(short, long, help = "Only this project of the workspace")]
    pub package: Option<String>,
}

impl BuildOptions {
    pub fn profile(&self) -> Profile {
        if self.release {
            Profile::Release
        } else {
            Profile::Debug
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    Program,
    Tests,
}

fn require_tool(program: &str, install_hint: &str) -> Result<()> {
    if toolchain::runs(program) {
        Ok(())
    } else {
        bail!("`{program}` was not found on PATH, install it with {install_hint}")
    }
}

fn write_if_changed(path: &Path, contents: &str) -> Result<()> {
    if fs::read_to_string(path).is_ok_and(|existing| existing == contents) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("could not create {}", parent.display()))?;
    }
    fs::write(path, contents).with_context(|| format!("could not write {}", path.display()))
}

fn with_environment<'a>(command: &'a mut Command, environment: &[(String, String)]) -> &'a mut Command {
    command.envs(environment.iter().map(|(key, value)| (key.as_str(), value.as_str())))
}

pub fn executable_path(binary_dir: &Path, member: &Member) -> PathBuf {
    binary_dir.join(format!("{}{}", member.name(), std::env::consts::EXE_SUFFIX))
}

pub fn test_executable_path(binary_dir: &Path, member: &Member, test: &Path) -> PathBuf {
    let folder: String = member.name().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    binary_dir.join("tests").join(folder).join(format!("{}{}", cmake_gen::test_name(test), std::env::consts::EXE_SUFFIX))
}

fn check_member(member: &Member, layout: &TestLayout) -> Result<()> {
    if member.manifest.package.kind == Kind::Bin && !cmake_gen::has_sources(&member.root.join("src")) {
        bail!("there are no .c or .cpp files in {}", member.root.join("src").display());
    }
    if let Some(pch) = &member.manifest.build.pch {
        if !member.root.join(pch).is_file() {
            bail!("the precompiled header {pch} set in [build] of `{}` does not exist", member.name());
        }
    }
    let mut seen = HashSet::new();
    for test in &layout.tests {
        let name = cmake_gen::test_name(test);
        if !seen.insert(name.clone()) {
            bail!("two files in {} are named `{name}`, rename one so each test program has its own name", member.root.join("tests").display());
        }
    }
    Ok(())
}

fn binary_dir_for(target_dir: &Path, options: &BuildOptions) -> PathBuf {
    let profile = options.profile().dir_name();
    match &options.compiler {
        Some(compiler) => {
            let folder: String =
                compiler.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
            target_dir.join(folder).join(profile)
        }
        None => target_dir.join(profile),
    }
}

fn build_targets(project: &Project, selection: &[usize], layouts: &[TestLayout], goal: Goal) -> Result<Vec<String>> {
    match goal {
        Goal::Program if project.covers_everything(selection) => Ok(Vec::new()),
        Goal::Program => Ok(selection.iter().map(|index| project.members[*index].name().to_owned()).collect()),
        Goal::Tests => {
            let with_tests: Vec<usize> = selection.iter().copied().filter(|index| !layouts[*index].tests.is_empty()).collect();
            if with_tests.is_empty() {
                let folder = match selection {
                    [only] => project.members[*only].root.join("tests").display().to_string(),
                    _ => "a project's tests folder".to_owned(),
                };
                bail!("there are no tests, add .cpp files to {folder} and each one becomes a test program");
            }
            if project.covers_everything(selection) {
                return Ok(vec!["kiln_tests".to_owned()]);
            }
            Ok(with_tests.iter().map(|index| cmake_gen::tests_target(project.members[*index].name())).collect())
        }
    }
}

pub fn build(project: &Project, selection: &[usize], options: &BuildOptions, goal: Goal) -> Result<PathBuf> {
    let started = Instant::now();
    let profile = options.profile();
    require_tool("cmake", "`winget install Kitware.CMake` or your package manager")?;
    require_tool("ninja", "`winget install Ninja-build.Ninja` or your package manager")?;
    let layouts: Vec<TestLayout> = project.members.iter().map(|member| cmake_gen::test_layout(&member.root)).collect();
    for (member, layout) in project.members.iter().zip(&layouts) {
        check_member(member, layout)?;
    }
    if project.is_workspace {
        for member in &project.members {
            let own = member.manifest.build.compiler.as_deref();
            if own.is_some() && own != project.compiler.as_deref() {
                ui::warn(&format!(
                    "the compiler set in `{}` is ignored, a workspace builds with the compiler in its own kiln.toml",
                    member.name()
                ));
            }
        }
    }
    let targets = build_targets(project, selection, &layouts, goal)?;

    let graph = resolve::resolve(&project.members)?;
    let target_dir = project.root.join("target");
    let source_dir = target_dir.join("kiln");
    write_if_changed(&source_dir.join("CMakeLists.txt"), &cmake_gen::generate(project, &graph, &layouts))?;

    let binary_dir = binary_dir_for(&target_dir, options);
    let shown_dir = binary_dir.strip_prefix(&project.root).unwrap_or(&binary_dir).to_string_lossy().replace('\\', "/");
    let toolchain = Toolchain::select(options.compiler.as_deref(), project.compiler.as_deref())?;
    let stamp = toolchain.stamp();
    let stamp_path = binary_dir.join("kiln-toolchain.txt");
    if binary_dir.join("build.ninja").is_file() && fs::read_to_string(&stamp_path).ok().as_deref() != Some(stamp.as_str()) {
        ui::status("Cleaning", &format!("{shown_dir} because the compiler changed"));
        fs::remove_dir_all(&binary_dir).with_context(|| format!("could not clear {}", binary_dir.display()))?;
    }

    let environment = if toolchain.needs_msvc_environment {
        msvc::developer_environment(&binary_dir.join("kiln-msvc-environment.txt"))?
    } else {
        Vec::new()
    };

    let names: Vec<&str> = selection.iter().map(|index| project.members[*index].name()).collect();
    let described = match selection {
        _ if project.covers_everything(selection) && project.is_workspace => format!("workspace ({})", names.join(", ")),
        [only] => format!("{} v{}", project.members[*only].name(), project.members[*only].manifest.package.version),
        _ => names.join(", "),
    };
    if !binary_dir.join("build.ninja").is_file() {
        ui::status("Configuring", &format!("{described} ({}, {})", profile.dir_name(), toolchain.name));
        let mut command = Command::new("cmake");
        command
            .arg("-S")
            .arg(&source_dir)
            .arg("-B")
            .arg(&binary_dir)
            .args(["-G", "Ninja"])
            .arg(format!("-DCMAKE_BUILD_TYPE={}", profile.build_type()));
        toolchain.apply(&mut command);
        let output = with_environment(&mut command, &environment).output().context("failed to run cmake")?;
        if !output.status.success() {
            eprint!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            let _ = fs::remove_file(binary_dir.join("CMakeCache.txt"));
            bail!("CMake could not configure the project, see the output above");
        }
        fs::write(&stamp_path, &stamp).with_context(|| format!("could not write {}", stamp_path.display()))?;
    }

    let what = match goal {
        Goal::Program => described.clone(),
        Goal::Tests => format!("{described} tests"),
    };
    ui::status("Compiling", &what);
    let mut command = Command::new("cmake");
    command.arg("--build").arg(&binary_dir);
    if !targets.is_empty() {
        command.arg("--target").args(&targets);
    }
    let status = with_environment(&mut command, &environment).status().context("failed to run cmake --build")?;
    if !status.success() {
        bail!("could not compile {described}");
    }

    if let Ok(contents) = fs::read_to_string(binary_dir.join("compile_commands.json")) {
        write_if_changed(&project.root.join("compile_commands.json"), &contents)?;
    }
    ui::status("Finished", &format!("{shown_dir} in {:.1}s", started.elapsed().as_secs_f32()));
    Ok(binary_dir)
}
