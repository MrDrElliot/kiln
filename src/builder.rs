use crate::cmake_gen;
use crate::manifest::{Kind, Manifest};
use crate::resolve;
use crate::ui;
use anyhow::{bail, Context, Result};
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
    pub fn from_release(release: bool) -> Self {
        if release {
            Profile::Release
        } else {
            Profile::Debug
        }
    }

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

enum Toolchain {
    CmakeDefault,
    Named { label: &'static str, c: &'static str, cxx: &'static str },
}

const GCC: Toolchain = Toolchain::Named { label: "gcc", c: "gcc", cxx: "g++" };
const CLANG: Toolchain = Toolchain::Named { label: "clang", c: "clang", cxx: "clang++" };

fn runs(program: &str) -> bool {
    Command::new(program).arg("--version").output().is_ok_and(|output| output.status.success())
}

impl Toolchain {
    fn select(manifest: &Manifest) -> Result<Self> {
        match manifest.build.compiler.as_deref() {
            Some("gcc") => Ok(GCC),
            Some("clang") => Ok(CLANG),
            Some("default") => Ok(Toolchain::CmakeDefault),
            Some(other) => bail!("unknown compiler `{other}` in [build], use \"gcc\", \"clang\" or \"default\""),
            None if std::env::var_os("CC").is_some() || std::env::var_os("CXX").is_some() => Ok(Toolchain::CmakeDefault),
            None if cfg!(windows) && runs("g++") => Ok(GCC),
            None => Ok(Toolchain::CmakeDefault),
        }
    }

    fn stamp(&self) -> String {
        match self {
            Toolchain::Named { label, .. } => (*label).to_owned(),
            Toolchain::CmakeDefault => format!(
                "default CC={} CXX={}",
                std::env::var("CC").unwrap_or_default(),
                std::env::var("CXX").unwrap_or_default()
            ),
        }
    }

    fn apply(&self, command: &mut Command) {
        if let Toolchain::Named { c, cxx, .. } = self {
            command.arg(format!("-DCMAKE_C_COMPILER={c}"));
            command.arg(format!("-DCMAKE_CXX_COMPILER={cxx}"));
        }
    }
}

fn require_tool(program: &str, install_hint: &str) -> Result<()> {
    if runs(program) {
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

pub fn executable_path(binary_dir: &Path, manifest: &Manifest) -> PathBuf {
    binary_dir.join(format!("{}{}", manifest.package.name, std::env::consts::EXE_SUFFIX))
}

pub fn build(root: &Path, manifest: &Manifest, profile: Profile) -> Result<PathBuf> {
    let started = Instant::now();
    require_tool("cmake", "`winget install Kitware.CMake` or your package manager")?;
    require_tool("ninja", "`winget install Ninja-build.Ninja` or your package manager")?;
    if manifest.package.kind == Kind::Bin && !cmake_gen::has_sources(&root.join("src")) {
        bail!("there are no .c or .cpp files in {}", root.join("src").display());
    }

    let graph = resolve::resolve(root, manifest)?;
    let target_dir = root.join("target");
    let source_dir = target_dir.join("kiln");
    write_if_changed(&source_dir.join("CMakeLists.txt"), &cmake_gen::generate(root, manifest, &graph))?;

    let binary_dir = target_dir.join(profile.dir_name());
    let toolchain = Toolchain::select(manifest)?;
    let stamp = toolchain.stamp();
    let stamp_path = binary_dir.join("kiln-toolchain.txt");
    let configured = binary_dir.join("build.ninja").is_file();
    if configured && fs::read_to_string(&stamp_path).ok().as_deref() != Some(stamp.as_str()) {
        ui::status("Cleaning", &format!("target/{} because the compiler changed", profile.dir_name()));
        fs::remove_dir_all(&binary_dir).with_context(|| format!("could not clear {}", binary_dir.display()))?;
    }

    if !binary_dir.join("build.ninja").is_file() {
        ui::status("Configuring", &format!("{} ({}, {})", manifest.package.name, profile.dir_name(), toolchain_label(&toolchain)));
        let mut command = Command::new("cmake");
        command
            .arg("-S")
            .arg(&source_dir)
            .arg("-B")
            .arg(&binary_dir)
            .args(["-G", "Ninja"])
            .arg(format!("-DCMAKE_BUILD_TYPE={}", profile.build_type()));
        toolchain.apply(&mut command);
        let output = command.output().context("failed to run cmake")?;
        if !output.status.success() {
            eprint!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            let _ = fs::remove_file(binary_dir.join("CMakeCache.txt"));
            bail!("CMake could not configure the project, see the output above");
        }
        fs::write(&stamp_path, &stamp).with_context(|| format!("could not write {}", stamp_path.display()))?;
    }

    ui::status("Compiling", &format!("{} v{}", manifest.package.name, manifest.package.version));
    let status = Command::new("cmake").arg("--build").arg(&binary_dir).status().context("failed to run cmake --build")?;
    if !status.success() {
        bail!("could not compile `{}`", manifest.package.name);
    }

    let compile_commands = binary_dir.join("compile_commands.json");
    if let Ok(contents) = fs::read_to_string(&compile_commands) {
        write_if_changed(&root.join("compile_commands.json"), &contents)?;
    }
    ui::status(
        "Finished",
        &format!("{} build in {:.1}s", profile.dir_name(), started.elapsed().as_secs_f32()),
    );
    Ok(binary_dir)
}

fn toolchain_label(toolchain: &Toolchain) -> &'static str {
    match toolchain {
        Toolchain::Named { label, .. } => label,
        Toolchain::CmakeDefault => "default compiler",
    }
}
