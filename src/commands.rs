use crate::builder::{self, Goal, Profile};
use crate::cmake_gen;
use crate::fetch;
use crate::manifest::{self, DependencySpec, Kind, DEPENDENCIES, DEV_DEPENDENCIES};
use crate::registry::{self, RegistryEntry, REGISTRY};
use crate::resolve;
use crate::ui;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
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
    #[arg(long, help = "Only link it into tests, under [dev-dependencies]")]
    pub dev: bool,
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
        let section = if args.dev || entry.dev { DEV_DEPENDENCIES } else { DEPENDENCIES };
        manifest::set_dependency(&root, section, entry.name, item)?;
        ui::status("Added", &format!("{} {version}{}", entry.name, section_note(section)));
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

    let section = if args.dev { DEV_DEPENDENCIES } else { DEPENDENCIES };
    manifest::set_dependency(&root, section, name, toml_edit::Item::Value(table.into()))?;
    let checked = manifest::load(&root).and_then(|manifest| resolve::check_dependency(&root, &manifest, name));
    if let Err(error) = checked {
        manifest::remove_dependency(&root, name)?;
        return Err(error.context(format!("did not add `{name}`")));
    }
    ui::status("Added", &format!("{name}{}", section_note(section)));
    if args.targets.is_empty() && args.path.as_deref().is_none_or(|path| !root.join(path).join(manifest::MANIFEST_NAME).is_file()) {
        ui::warn(&format!("linking the CMake target `{name}`, pass --target if the library names its target differently"));
    }
    Ok(())
}

pub fn remove(cwd: &Path, name: &str) -> Result<()> {
    let root = manifest::find_root(cwd)?;
    let Some(section) = manifest::remove_dependency(&root, name)? else {
        bail!("`{name}` is not a dependency in {}", manifest::MANIFEST_NAME);
    };
    ui::status("Removed", &format!("{name}{}", section_note(section)));
    Ok(())
}

fn section_note(section: &str) -> &'static str {
    if section == DEV_DEPENDENCIES {
        " (dev, tests only)"
    } else {
        ""
    }
}

pub fn build(cwd: &Path, profile: Profile) -> Result<()> {
    let root = manifest::find_root(cwd)?;
    let manifest = manifest::load(&root)?;
    builder::build(&root, &manifest, profile, Goal::Program)?;
    Ok(())
}

pub fn test(cwd: &Path, profile: Profile, filter: Option<&str>, args: &[String]) -> Result<ExitCode> {
    let root = manifest::find_root(cwd)?;
    let manifest = manifest::load(&root)?;
    let layout = cmake_gen::test_layout(&root);
    let selected: Vec<&PathBuf> = layout
        .tests
        .iter()
        .filter(|test| filter.is_none_or(|wanted| cmake_gen::test_name(test).contains(wanted)))
        .collect();
    if let (Some(wanted), true, false) = (filter, selected.is_empty(), layout.tests.is_empty()) {
        bail!("no test in tests/ has `{wanted}` in its name");
    }
    let binary_dir = builder::build(&root, &manifest, profile, Goal::Tests)?;

    let mut failed = Vec::new();
    for test in &selected {
        let name = cmake_gen::test_name(test);
        let executable = builder::test_executable_path(&binary_dir, test);
        let file = test.file_name().map(|file| file.to_string_lossy().into_owned()).unwrap_or_default();
        ui::status("Running", &format!("tests/{file}"));
        let status = Command::new(&executable)
            .args(args)
            .current_dir(&root)
            .status()
            .with_context(|| format!("could not start {}", executable.display()))?;
        if !status.success() {
            failed.push(name);
        }
    }

    let passed = selected.len() - failed.len();
    if failed.is_empty() {
        ui::status("Passed", &format!("{passed} of {} test programs", selected.len()));
        Ok(ExitCode::SUCCESS)
    } else {
        ui::error(&format!("{} of {} test programs failed ({})", failed.len(), selected.len(), failed.join(", ")));
        Ok(ExitCode::FAILURE)
    }
}

pub fn run(cwd: &Path, profile: Profile, args: &[String]) -> Result<ExitCode> {
    let root = manifest::find_root(cwd)?;
    let manifest = manifest::load(&root)?;
    if manifest.package.kind == Kind::Lib {
        bail!("`{}` is a library, there is nothing to run (use `kiln build`)", manifest.package.name);
    }
    let binary_dir = builder::build(&root, &manifest, profile, Goal::Program)?;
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
    let sections = [(DEPENDENCIES, &manifest.dependencies), (DEV_DEPENDENCIES, &manifest.dev_dependencies)];
    let all = sections.iter().flat_map(|(section, map)| map.iter().map(move |(name, spec)| (*section, name, spec)));
    for (section, name, spec) in all {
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
            manifest::set_dependency(&root, section, name, toml_edit::value(latest.as_str()))?;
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
