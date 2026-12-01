use crate::cmake_gen::{self, TestLayout};
use crate::manifest::{Kind, Manifest};
use crate::msvc;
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

pub fn executable_path(binary_dir: &Path, manifest: &Manifest) -> PathBuf {
    binary_dir.join(format!("{}{}", manifest.package.name, std::env::consts::EXE_SUFFIX))
}

pub fn test_executable_path(binary_dir: &Path, test: &Path) -> PathBuf {
    binary_dir.join("tests").join(format!("{}{}", cmake_gen::test_name(test), std::env::consts::EXE_SUFFIX))
}

fn check_test_names(layout: &TestLayout) -> Result<()> {
    let mut seen = HashSet::new();
    for test in &layout.tests {
        let name = cmake_gen::test_name(test);
        if !seen.insert(name.clone()) {
            bail!("two files in tests/ are named `{name}`, rename one so each test program has its own name");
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

pub fn build(root: &Path, manifest: &Manifest, options: &BuildOptions, goal: Goal) -> Result<PathBuf> {
    let started = Instant::now();
    let profile = options.profile();
    require_tool("cmake", "`winget install Kitware.CMake` or your package manager")?;
    require_tool("ninja", "`winget install Ninja-build.Ninja` or your package manager")?;
    if manifest.package.kind == Kind::Bin && !cmake_gen::has_sources(&root.join("src")) {
        bail!("there are no .c or .cpp files in {}", root.join("src").display());
    }
    if let Some(pch) = &manifest.build.pch {
        if !root.join(pch).is_file() {
            bail!("the precompiled header {pch} set in [build] does not exist");
        }
    }
    let layout = cmake_gen::test_layout(root);
    check_test_names(&layout)?;
    if goal == Goal::Tests && layout.tests.is_empty() {
        bail!("there are no tests, add .cpp files to {} and each one becomes a test program", root.join("tests").display());
    }

    let graph = resolve::resolve(root, manifest)?;
    let target_dir = root.join("target");
    let source_dir = target_dir.join("kiln");
    write_if_changed(&source_dir.join("CMakeLists.txt"), &cmake_gen::generate(root, manifest, &graph, &layout))?;

    let binary_dir = binary_dir_for(&target_dir, options);
    let shown_dir = binary_dir.strip_prefix(root).unwrap_or(&binary_dir).to_string_lossy().replace('\\', "/");
    let toolchain = Toolchain::select(options.compiler.as_deref(), manifest)?;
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

    if !binary_dir.join("build.ninja").is_file() {
        ui::status("Configuring", &format!("{} ({}, {})", manifest.package.name, profile.dir_name(), toolchain.name));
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
        Goal::Program => format!("{} v{}", manifest.package.name, manifest.package.version),
        Goal::Tests => format!("{} v{} tests", manifest.package.name, manifest.package.version),
    };
    ui::status("Compiling", &what);
    let mut command = Command::new("cmake");
    command.arg("--build").arg(&binary_dir);
    if goal == Goal::Tests {
        command.args(["--target", "kiln_tests"]);
    }
    let status = with_environment(&mut command, &environment).status().context("failed to run cmake --build")?;
    if !status.success() {
        bail!("could not compile `{}`", manifest.package.name);
    }

    if let Ok(contents) = fs::read_to_string(binary_dir.join("compile_commands.json")) {
        write_if_changed(&root.join("compile_commands.json"), &contents)?;
    }
    ui::status("Finished", &format!("{shown_dir} in {:.1}s", started.elapsed().as_secs_f32()));
    Ok(binary_dir)
}
