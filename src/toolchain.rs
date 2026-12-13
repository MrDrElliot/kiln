use crate::config::{self, Family, ToolchainEntry};
use crate::fetch::kiln_home;
use crate::msvc;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const BUILT_IN_NAMES: &[&str] = &["gcc", "clang", "msvc", "default"];

// A clang that targets MSVC by default skips CMake's GNU depfile and build type flags, and the Generic platform never adds them back.
const FREESTANDING_DEFINITIONS: &[&str] = &[
    "-DCMAKE_SYSTEM_NAME=Generic",
    "-DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY",
    "-DCMAKE_DEPFILE_FLAGS_C=-MD -MT <DEP_TARGET> -MF <DEP_FILE>",
    "-DCMAKE_DEPFILE_FLAGS_CXX=-MD -MT <DEP_TARGET> -MF <DEP_FILE>",
    "-DCMAKE_C_FLAGS_DEBUG=-g -O0",
    "-DCMAKE_CXX_FLAGS_DEBUG=-g -O0",
    "-DCMAKE_C_FLAGS_RELEASE=-O3 -DNDEBUG",
    "-DCMAKE_CXX_FLAGS_RELEASE=-O3 -DNDEBUG",
    "-DCMAKE_C_FLAGS_RELWITHDEBINFO=-O2 -g -DNDEBUG",
    "-DCMAKE_CXX_FLAGS_RELWITHDEBINFO=-O2 -g -DNDEBUG",
    "-DCMAKE_C_FLAGS_MINSIZEREL=-Os -DNDEBUG",
    "-DCMAKE_CXX_FLAGS_MINSIZEREL=-Os -DNDEBUG",
];

const REFLECTION_PROBE: &str = "constexpr auto kiln_probe = ^^int;\nint main() { return 0; }\n";

pub struct Toolchain {
    pub name: String,
    compilers: Option<(String, String)>,
    pub needs_msvc_environment: bool,
    linker_type: Option<&'static str>,
    runtime_path: Option<PathBuf>,
    freestanding: bool,
}

pub fn runs(program: &str) -> bool {
    Command::new(program).arg("--version").output().is_ok_and(|output| output.status.success())
}

pub fn version_line(cxx: &str) -> Option<String> {
    let output = Command::new(cxx).arg("--version").output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines().next().map(|line| line.trim().to_owned()).filter(|line| !line.is_empty())
}

pub fn supports_reflection(cxx: &str) -> Result<bool> {
    let probe = kiln_home()?.join("probe").join("reflection.cpp");
    if let Some(parent) = probe.parent() {
        fs::create_dir_all(parent).with_context(|| format!("could not create {}", parent.display()))?;
    }
    fs::write(&probe, REFLECTION_PROBE).with_context(|| format!("could not write {}", probe.display()))?;
    Ok(Command::new(cxx)
        .args(["-std=c++26", "-freflection", "-fsyntax-only"])
        .arg(&probe)
        .output()
        .is_ok_and(|output| output.status.success()))
}

fn targets_msvc(cxx: &str) -> bool {
    Command::new(cxx)
        .arg("-dumpmachine")
        .output()
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).contains("msvc"))
}

fn has_lld(cxx: &str) -> bool {
    let beside_compiler = Path::new(cxx)
        .parent()
        .is_some_and(|dir| dir.join(format!("lld-link{}", std::env::consts::EXE_SUFFIX)).is_file());
    beside_compiler || runs("lld-link")
}

fn runtime_library_dir(cxx: &str) -> Option<PathBuf> {
    let prefix = Path::new(cxx).parent()?.parent()?;
    ["lib64", "lib"].iter().map(|dir| prefix.join(dir)).find(|dir| dir.join("libstdc++.so").exists())
}

impl Toolchain {
    fn gnu_like(name: &str, family: Family, cc: &str, cxx: &str, registered: bool) -> Self {
        let msvc_target = cfg!(windows) && family == Family::Clang && targets_msvc(cxx);
        let runtime_path = if registered && family == Family::Gcc && !cfg!(windows) { runtime_library_dir(cxx) } else { None };
        Toolchain {
            name: name.to_owned(),
            compilers: Some((cc.to_owned(), cxx.to_owned())),
            needs_msvc_environment: msvc_target && !msvc::in_developer_prompt(),
            linker_type: (msvc_target && !has_lld(cxx)).then_some("MSVC"),
            runtime_path,
            freestanding: false,
        }
    }

    fn cmake_default() -> Self {
        Toolchain {
            name: "default compiler".to_owned(),
            compilers: None,
            needs_msvc_environment: false,
            linker_type: None,
            runtime_path: None,
            freestanding: false,
        }
    }

    pub fn select_for(requested: Option<&str>, configured: Option<&str>, freestanding: bool) -> Result<Self> {
        let toolchain = Self::select(requested, configured)?;
        if !freestanding {
            return Ok(toolchain);
        }
        if toolchain.name == "msvc" {
            bail!("freestanding builds need gcc or clang, msvc cannot leave out the host's libraries and linker settings");
        }
        // The project's own flags pick the target and linker, so nothing from the host's toolchain applies.
        Ok(Toolchain { needs_msvc_environment: false, linker_type: None, runtime_path: None, freestanding: true, ..toolchain })
    }

    fn select(requested: Option<&str>, configured: Option<&str>) -> Result<Self> {
        match requested.or(configured) {
            Some("gcc") => Ok(Self::gnu_like("gcc", Family::Gcc, "gcc", "g++", false)),
            Some("clang") => Ok(Self::gnu_like("clang", Family::Clang, "clang", "clang++", false)),
            Some("msvc") if !cfg!(windows) => bail!("the msvc compiler only works on Windows"),
            Some("msvc") => Ok(Toolchain {
                name: "msvc".to_owned(),
                compilers: Some(("cl".to_owned(), "cl".to_owned())),
                needs_msvc_environment: !msvc::in_developer_prompt(),
                linker_type: None,
                runtime_path: None,
                freestanding: false,
            }),
            Some("default") => Ok(Self::cmake_default()),
            Some(name) => {
                let config = config::load()?;
                let entry = config.toolchains.get(name).with_context(|| {
                    format!("unknown compiler `{name}`, use gcc, clang, msvc, default or a name from `kiln toolchain list`")
                })?;
                Ok(Self::gnu_like(name, entry.family, &entry.cc, &entry.cxx, true))
            }
            None if std::env::var_os("CC").is_some() || std::env::var_os("CXX").is_some() => Ok(Self::cmake_default()),
            None if cfg!(windows) && runs("g++") => Ok(Self::gnu_like("gcc", Family::Gcc, "gcc", "g++", false)),
            None => Ok(Self::cmake_default()),
        }
    }

    pub fn stamp(&self) -> String {
        let (cc, cxx) = self.compilers.clone().unwrap_or_default();
        format!(
            "{} cc={cc} cxx={cxx} linker={} freestanding={} env CC={} CXX={}",
            self.name,
            self.linker_type.unwrap_or("default"),
            if self.freestanding { FREESTANDING_DEFINITIONS.join(" ") } else { "no".to_owned() },
            std::env::var("CC").unwrap_or_default(),
            std::env::var("CXX").unwrap_or_default()
        )
    }

    pub fn apply(&self, command: &mut Command) {
        if let Some((c, cxx)) = &self.compilers {
            command.arg(format!("-DCMAKE_C_COMPILER={c}"));
            command.arg(format!("-DCMAKE_CXX_COMPILER={cxx}"));
        }
        if let Some(linker_type) = self.linker_type {
            command.arg(format!("-DCMAKE_LINKER_TYPE={linker_type}"));
        }
        if self.freestanding {
            command.args(FREESTANDING_DEFINITIONS);
        }
        if let Some(dir) = &self.runtime_path {
            command.arg(format!("-DCMAKE_BUILD_RPATH={}", dir.to_string_lossy().replace('\\', "/")));
        }
    }
}

fn find_cxx(path: &Path) -> Result<PathBuf> {
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    for dir in [path.to_path_buf(), path.join("bin")] {
        for name in ["g++", "clang++", "c++"] {
            let candidate = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    bail!("found no g++ or clang++ in {} or its bin folder", path.display())
}

fn c_compiler_beside(cxx: &Path) -> Result<PathBuf> {
    let file = cxx.file_name().and_then(|file| file.to_str()).context("the compiler path has no file name")?;
    let suffix = std::env::consts::EXE_SUFFIX;
    let stem = file.strip_suffix(suffix).unwrap_or(file);
    let c_stem = [("clang++", "clang"), ("g++", "gcc"), ("c++", "cc")]
        .iter()
        .find_map(|(cpp, c)| stem.strip_suffix(cpp).map(|prefix| format!("{prefix}{c}")))
        .with_context(|| format!("cannot tell which C compiler goes with {file}, point kiln at g++ or clang++"))?;
    let c = cxx.with_file_name(format!("{c_stem}{suffix}"));
    if !c.is_file() {
        bail!("{} has no matching C compiler at {}", cxx.display(), c.display());
    }
    Ok(c)
}

fn slashes(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

pub fn detect(path: &Path) -> Result<(ToolchainEntry, String)> {
    let found = find_cxx(path)?;
    let folder = found.parent().context("the compiler path has no folder")?;
    let cxx = crate::resolve::canonical(folder)?.join(found.file_name().context("the compiler path has no file name")?);
    let cc = c_compiler_beside(&cxx)?;
    let cxx_text = slashes(&cxx);
    let version = version_line(&cxx_text).with_context(|| format!("{} did not answer --version", cxx.display()))?;
    let family = if version.to_ascii_lowercase().contains("clang") { Family::Clang } else { Family::Gcc };
    Ok((ToolchainEntry { family, cc: slashes(&cc), cxx: cxx_text }, version))
}

pub struct Listing {
    pub name: String,
    pub version: String,
    pub reflection: bool,
    pub location: String,
}

pub fn listings() -> Result<Vec<Listing>> {
    let mut found = Vec::new();
    for (name, cxx) in [("gcc", "g++"), ("clang", "clang++")] {
        if let Some(version) = version_line(cxx) {
            found.push(Listing { name: name.to_owned(), version, reflection: supports_reflection(cxx)?, location: "PATH".to_owned() });
        }
    }
    if cfg!(windows) {
        if let Some(version) = msvc::installed_name() {
            found.push(Listing { name: "msvc".to_owned(), version, reflection: false, location: "Visual Studio".to_owned() });
        }
    }
    for (name, entry) in config::load()?.toolchains {
        let version = version_line(&entry.cxx).unwrap_or_else(|| "missing, run `kiln toolchain add` again".to_owned());
        let reflection = supports_reflection(&entry.cxx)?;
        found.push(Listing { name, version, reflection, location: entry.cxx });
    }
    Ok(found)
}
