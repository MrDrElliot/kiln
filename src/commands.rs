use crate::builder::{self, Profile};
use crate::fetch;
use crate::manifest::{self, DependencySpec, Kind};
use crate::registry::{self, RegistryEntry, REGISTRY};
use crate::resolve;
use crate::ui;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::Path;
use std::process::{Command, ExitCode};

#[derive(clap::Args)]
pub struct AddArgs {
    #[arg(help = "Library name, optionally with a version such as raylib@5.5")]
    pub package: String,
    #[arg(long, help = "Git URL of any CMake project")]
    pub git: Option<String>,
    #[arg(long, requires = "git", conflicts_with_all = ["branch", "rev"], help = "Git tag to use with --git")]
    pub tag: Option<String>,
    #[arg(long, requires = "git", conflicts_with = "rev", help = "Git branch to use with --git")]
    pub branch: Option<String>,
    #[arg(long, requires = "git", help = "Git commit to use with --git")]
    pub rev: Option<String>,
    #[arg(long, conflicts_with = "git", help = "Local folder with a kiln.toml or a CMakeLists.txt")]
    pub path: Option<String>,
    #[arg(long = "target", help = "CMake target to link, repeat for several (defaults to the library name)")]
    pub targets: Vec<String>,
}

pub fn split_spec(spec: &str) -> (&str, Option<&str>) {
    match spec.split_once('@') {
        Some((name, version)) => (name, Some(version)),
        None => (spec, None),
    }
}

pub fn resolve_registry_version(name: &str, requested: Option<&str>) -> Result<(&'static RegistryEntry, String)> {
    let entry = registry::find(name).with_context(|| {
        format!(
            "`{name}` is not one of kiln's built-in libraries (run `kiln list`), add any CMake project with `kiln add {name} --git <url> --target <cmake target>`"
        )
    })?;
    let versions = fetch::registry_versions(entry)?;
    match fetch::pick_version(&versions, requested) {
        Some(version) => Ok((entry, version.clone())),
        None => {
            let recent: Vec<&str> = versions.iter().rev().take(5).map(String::as_str).collect();
            bail!("{} has no release matching `{}`, recent ones are {}", entry.name, requested.unwrap_or_default(), recent.join(", "))
        }
    }
}

fn string_array(items: &[String]) -> toml_edit::Value {
    toml_edit::Value::Array(items.iter().map(String::as_str).collect())
}

pub fn add(cwd: &Path, args: &AddArgs) -> Result<()> {
    let root = manifest::find_root(cwd)?;
    let (name, requested) = split_spec(&args.package);

    if args.git.is_none() && args.path.is_none() {
        let (entry, version) = resolve_registry_version(name, requested)?;
        let item = if args.targets.is_empty() {
            toml_edit::value(version.as_str())
        } else {
            let mut table = toml_edit::InlineTable::new();
            table.insert("version", version.as_str().into());
            table.insert("targets", string_array(&args.targets));
            toml_edit::Item::Value(table.into())
        };
        manifest::set_dependency(&root, entry.name, item)?;
        ui::status("Added", &format!("{} {version}", entry.name));
        return Ok(());
    }

    if requested.is_some() {
        bail!("`@version` only works for built-in libraries, use --tag with --git");
    }
    let mut table = toml_edit::InlineTable::new();
    if let Some(url) = &args.git {
        table.insert("git", url.as_str().into());
        for (key, value) in [("tag", &args.tag), ("branch", &args.branch), ("rev", &args.rev)] {
            if let Some(value) = value {
                table.insert(key, value.as_str().into());
            }
        }
    }
    if let Some(path) = &args.path {
        table.insert("path", path.as_str().into());
    }
    if !args.targets.is_empty() {
        table.insert("targets", string_array(&args.targets));
    }

    manifest::set_dependency(&root, name, toml_edit::Item::Value(table.into()))?;
    let checked = manifest::load(&root).and_then(|manifest| resolve::check_dependency(&root, &manifest, name));
    if let Err(error) = checked {
        manifest::remove_dependency(&root, name)?;
        return Err(error.context(format!("did not add `{name}`")));
    }
    ui::status("Added", name);
    if args.targets.is_empty() && args.path.as_deref().is_none_or(|path| !root.join(path).join(manifest::MANIFEST_NAME).is_file()) {
        ui::warn(&format!("linking the CMake target `{name}`, pass --target if the library names its target differently"));
    }
    Ok(())
}

pub fn remove(cwd: &Path, name: &str) -> Result<()> {
    let root = manifest::find_root(cwd)?;
    if !manifest::remove_dependency(&root, name)? {
        bail!("`{name}` is not a dependency in {}", manifest::MANIFEST_NAME);
    }
    ui::status("Removed", name);
    Ok(())
}

pub fn build(cwd: &Path, profile: Profile) -> Result<()> {
    let root = manifest::find_root(cwd)?;
    let manifest = manifest::load(&root)?;
    builder::build(&root, &manifest, profile)?;
    Ok(())
}

pub fn run(cwd: &Path, profile: Profile, args: &[String]) -> Result<ExitCode> {
    let root = manifest::find_root(cwd)?;
    let manifest = manifest::load(&root)?;
    if manifest.package.kind == Kind::Lib {
        bail!("`{}` is a library, there is nothing to run (use `kiln build`)", manifest.package.name);
    }
    let binary_dir = builder::build(&root, &manifest, profile)?;
    let executable = builder::executable_path(&binary_dir, &manifest);
    let shown = executable.strip_prefix(&root).unwrap_or(&executable);
    ui::status("Running", &shown.display().to_string());
    let status = Command::new(&executable)
        .args(args)
        .current_dir(&root)
        .status()
        .with_context(|| format!("could not start {}", executable.display()))?;
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        Some(code) => {
            let shown_code = if code < 0 { format!("{:#010x}", code as u32) } else { code.to_string() };
            ui::warn(&format!("`{}` exited with code {shown_code}", manifest.package.name));
            ExitCode::from(u8::try_from(code).unwrap_or(1))
        }
        None => ExitCode::FAILURE,
    })
}

pub fn clean(cwd: &Path) -> Result<()> {
    let root = manifest::find_root(cwd)?;
    let target = root.join("target");
    if target.exists() {
        fs::remove_dir_all(&target).with_context(|| format!("could not delete {}", target.display()))?;
        ui::status("Removed", "target/");
    } else {
        ui::status("Clean", "nothing to remove");
    }
    Ok(())
}

pub fn list() {
    println!("Built-in libraries (add with `kiln add <name>` or `kiln add <name>@<version>`):\n");
    for entry in REGISTRY {
        println!("  {:<8} {}", entry.name, entry.description);
    }
    println!("\nAny other CMake project works with `kiln add <name> --git <url> --target <cmake target>`.");
}

pub fn update(cwd: &Path, only: Option<&str>) -> Result<()> {
    let root = manifest::find_root(cwd)?;
    let manifest = manifest::load(&root)?;
    let mut matched = false;
    let mut changed = 0;
    for (name, spec) in &manifest.dependencies {
        if only.is_some_and(|wanted| !wanted.eq_ignore_ascii_case(name)) {
            continue;
        }
        matched = true;
        let (DependencySpec::Version(current), Some(entry)) = (spec, registry::find(name)) else {
            if only.is_some() {
                ui::warn(&format!("`{name}` is not a built-in library with a plain version, change it in kiln.toml"));
            }
            continue;
        };
        let versions = fetch::registry_versions(entry)?;
        let Some(latest) = versions.last() else { continue };
        if latest != current {
            manifest::set_dependency(&root, name, toml_edit::value(latest.as_str()))?;
            ui::status("Updated", &format!("{name} {current} -> {latest}"));
            changed += 1;
        }
    }
    if let Some(wanted) = only {
        if !matched {
            bail!("`{wanted}` is not a dependency in {}", manifest::MANIFEST_NAME);
        }
    }
    if changed == 0 {
        ui::status("Unchanged", "dependencies are already on their newest release");
    }
    Ok(())
}
