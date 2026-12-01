use anyhow::{bail, Context, Result};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn in_developer_prompt() -> bool {
    std::env::var_os("VSCMD_VER").is_some()
}

fn parse_environment(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, _)| !key.is_empty() && !key.starts_with('='))
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect()
}

fn vswhere_property(property: &str) -> Result<Option<String>> {
    let program_files = std::env::var_os("ProgramFiles(x86)").unwrap_or_else(|| r"C:\Program Files (x86)".into());
    let vswhere = PathBuf::from(program_files).join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    if !vswhere.is_file() {
        bail!("Visual Studio was not found, install it with the \"Desktop development with C++\" workload");
    }
    let output = Command::new(&vswhere)
        .args(["-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64"])
        .args(["-property", property])
        .output()
        .context("failed to run vswhere.exe")?;
    let value = String::from_utf8_lossy(&output.stdout).lines().next().unwrap_or_default().trim().to_owned();
    Ok(Some(value).filter(|value| !value.is_empty()))
}

pub fn installed_name() -> Option<String> {
    let name = vswhere_property("displayName").ok()??;
    let version = vswhere_property("catalog_productDisplayVersion").ok().flatten().unwrap_or_default();
    Some(format!("{name} {version}").trim().to_owned())
}

fn find_vcvars() -> Result<PathBuf> {
    let Some(install) = vswhere_property("installationPath")? else {
        bail!("no Visual Studio install has the C++ tools, add the \"Desktop development with C++\" workload");
    };
    let vcvars = PathBuf::from(install).join(r"VC\Auxiliary\Build\vcvars64.bat");
    if !vcvars.is_file() {
        bail!("{} is missing, repair the Visual Studio C++ tools", vcvars.display());
    }
    Ok(vcvars)
}

#[cfg(windows)]
fn run_vcvars(vcvars: &Path) -> Result<String> {
    use std::os::windows::process::CommandExt;
    let output = Command::new("cmd")
        .raw_arg(format!("/d /s /c \"\"{}\" >nul && set\"", vcvars.display()))
        .output()
        .context("failed to run vcvars64.bat")?;
    if !output.status.success() {
        bail!("vcvars64.bat failed\n{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(not(windows))]
fn run_vcvars(_vcvars: &Path) -> Result<String> {
    bail!("the MSVC compiler is only available on Windows")
}

pub fn developer_environment(cache_file: &Path) -> Result<Vec<(String, String)>> {
    if let Ok(text) = fs::read_to_string(cache_file) {
        return Ok(parse_environment(&text));
    }
    let vcvars = find_vcvars()?;
    let changed: Vec<(String, String)> = parse_environment(&run_vcvars(&vcvars)?)
        .into_iter()
        .filter(|(key, value)| std::env::var(key).ok().as_deref() != Some(value.as_str()))
        .collect();
    if !changed.iter().any(|(key, _)| key.eq_ignore_ascii_case("INCLUDE")) {
        bail!("{} did not set up the compiler environment", vcvars.display());
    }
    if let Some(parent) = cache_file.parent() {
        fs::create_dir_all(parent).with_context(|| format!("could not create {}", parent.display()))?;
    }
    let mut text = String::new();
    for (key, value) in &changed {
        let _ = writeln!(text, "{key}={value}");
    }
    fs::write(cache_file, text).with_context(|| format!("could not write {}", cache_file.display()))?;
    Ok(changed)
}
