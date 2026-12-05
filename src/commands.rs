use crate::builder::{self, BuildOptions, Goal};
use crate::cmake_gen;
use crate::config;
use crate::fetch;
use crate::configure;
use crate::manifest::{self, DependencySpec, Kind, DEPENDENCIES, DEV_DEPENDENCIES};
use crate::postbuild;
use crate::profile;
use crate::project::Project;
use crate::registry::{self, RegistryEntry, REGISTRY};
use crate::resolve;
use crate::toolchain;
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
    #[arg(long, value_delimiter = ',', help = "Optional parts of a built-in library, such as --components glfw,opengl3 for imgui")]
    pub components: Vec<String>,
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
    if entry.hidden {
        let owner = REGISTRY.iter().find(|other| other.companions.contains(&entry.name)).map_or("another library", |other| other.name);
        bail!("`{}` comes with `{owner}`, add that instead", entry.name);
    }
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
    let project = Project::locate(cwd)?;
    let root = project.current_member()?.root.clone();
    let (name, requested) = split_spec(&args.package);

    let workspace_library = project
        .members
        .iter()
        .find(|member| member.name() == name && member.root != root && member.manifest.package.kind.is_library());
    if let (Some(member), None, None, None) = (workspace_library, &args.git, &args.path, requested) {
        let mut table = toml_edit::InlineTable::new();
        table.insert("workspace", true.into());
        let section = if args.dev { DEV_DEPENDENCIES } else { DEPENDENCIES };
        manifest::set_dependency(&root, section, member.name(), toml_edit::Item::Value(table.into()))?;
        let origin = if member.inherited { ", from the workspace this extends" } else { "" };
        ui::status("Added", &format!("{} (workspace project{origin}){}", member.name(), section_note(section)));
        return Ok(());
    }

    if args.git.is_none() && args.path.is_none() {
        let (entry, version) = resolve_registry_version(name, requested)?;
        for component in &args.components {
            if entry.component(component).is_none() {
                bail!("`{}` has no component `{component}`, run `kiln list` to see them", entry.name);
            }
        }
        let item = if args.targets.is_empty() && args.components.is_empty() {
            toml_edit::value(version.as_str())
        } else {
            let mut table = toml_edit::InlineTable::new();
            table.insert("version", version.as_str().into());
            if !args.targets.is_empty() {
                table.insert("targets", string_array(&args.targets));
            }
            if !args.components.is_empty() {
                table.insert("components", string_array(&args.components));
            }
            toml_edit::Item::Value(table.into())
        };
        let section = if args.dev || entry.dev { DEV_DEPENDENCIES } else { DEPENDENCIES };
        manifest::set_dependency(&root, section, entry.name, item)?;
        ui::status("Added", &format!("{} {version}{}", entry.name, section_note(section)));
        warn_missing_requirements(&project, entry, &args.components);
        if args.components.is_empty() && !entry.components.is_empty() {
            ui::status("Hint", &format!("pick parts of {} with --components, from {}", entry.name, entry.component_names().join(", ")));
        }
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

fn warn_missing_requirements(project: &Project, entry: &RegistryEntry, components: &[String]) {
    let declared = |needed: &str| project.members.iter().any(|member| member.manifest.find_dependency(needed).is_some());
    for component in components.iter().filter_map(|name| entry.component(name)) {
        for needed in component.requires.iter().filter(|needed| !declared(needed)) {
            ui::warn(&format!("the `{}` component needs `{needed}` too, add it with `kiln add {needed}`", component.name));
        }
    }
}

pub fn remove(cwd: &Path, name: &str) -> Result<()> {
    let root = member_root(cwd)?;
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

fn member_root(cwd: &Path) -> Result<PathBuf> {
    Ok(Project::locate(cwd)?.current_member()?.root.clone())
}

pub fn build(cwd: &Path, options: &BuildOptions) -> Result<()> {
    let project = Project::locate(cwd)?;
    let selection = project.selection(options.package.as_deref())?;
    builder::build(&project, &selection, options, Goal::Program)?;
    Ok(())
}

pub fn test(cwd: &Path, options: &BuildOptions, filter: Option<&str>, args: &[String]) -> Result<ExitCode> {
    let project = Project::locate(cwd)?;
    let selection = project.selection(options.package.as_deref())?;
    let mut planned: Vec<(usize, PathBuf)> = Vec::new();
    let mut any_tests = false;
    for index in &selection {
        let layout = cmake_gen::test_layout(&project.members[*index].root);
        any_tests |= !layout.tests.is_empty();
        planned.extend(
            layout
                .tests
                .into_iter()
                .filter(|test| filter.is_none_or(|wanted| cmake_gen::test_name(test).contains(wanted)))
                .map(|test| (*index, test)),
        );
    }
    if let (Some(wanted), true, true) = (filter, planned.is_empty(), any_tests) {
        bail!("no test has `{wanted}` in its file name");
    }
    let output = builder::build(&project, &selection, options, Goal::Tests)?;

    let mut failed = Vec::new();
    for (index, test) in &planned {
        let member = &project.members[*index];
        let name = cmake_gen::test_name(test);
        let executable = output.test_executable(member, test);
        let shown = test.strip_prefix(&project.root).unwrap_or(test).to_string_lossy().replace('\\', "/");
        ui::status("Running", &shown);
        let status = Command::new(&executable)
            .args(args)
            .current_dir(&member.root)
            .status()
            .with_context(|| format!("could not start {}", executable.display()))?;
        if !status.success() {
            failed.push(if project.is_workspace { format!("{}/{name}", member.name()) } else { name });
        }
    }
    let selected = planned;

    let passed = selected.len() - failed.len();
    if failed.is_empty() {
        ui::status("Passed", &format!("{passed} of {} test programs", selected.len()));
        Ok(ExitCode::SUCCESS)
    } else {
        ui::error(&format!("{} of {} test programs failed ({})", failed.len(), selected.len(), failed.join(", ")));
        Ok(ExitCode::FAILURE)
    }
}

pub fn run(cwd: &Path, options: &BuildOptions, args: &[String]) -> Result<ExitCode> {
    let project = Project::locate(cwd)?;
    if !project.runner.is_empty() && options.package.is_none() {
        return run_with_runner(&project, options, args);
    }
    let index = project.runnable(options.package.as_deref())?;
    let member = &project.members[index];
    let output = builder::build(&project, &[index], options, Goal::Program)?;
    let executable = output.executable(member);
    let shown = executable.strip_prefix(&project.root).unwrap_or(&executable);
    ui::status("Running", &shown.display().to_string());
    let status = Command::new(&executable)
        .args(args)
        .current_dir(&member.root)
        .status()
        .with_context(|| format!("could not start {}", executable.display()))?;
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        Some(code) => {
            let shown_code = if code < 0 { format!("{:#010x}", code as u32) } else { code.to_string() };
            ui::warn(&format!("`{}` exited with code {shown_code}", member.name()));
            ExitCode::from(u8::try_from(code).unwrap_or(1))
        }
        None => ExitCode::FAILURE,
    })
}

fn run_with_runner(project: &Project, options: &BuildOptions, args: &[String]) -> Result<ExitCode> {
    let everything: Vec<usize> = project.own_members().map(|(index, _)| index).collect();
    let output = builder::build(project, &everything, options, Goal::Program)?;
    let expanded: Vec<String> = project.runner.iter().map(|argument| output.expand(argument, &project.root)).collect::<Result<_>>()?;
    let (command, runner_args) = expanded.split_first().expect("runner is not empty");
    let program = postbuild::command_path(&project.root, command);
    ui::status("Running", &expanded.join(" "));
    let status = Command::new(&program)
        .args(runner_args)
        .args(args)
        .current_dir(&project.root)
        .status()
        .with_context(|| format!("could not start the runner {}", program.display()))?;
    Ok(match status.code() {
        Some(0) => ExitCode::SUCCESS,
        Some(code) => {
            ui::warn(&format!("the runner `{command}` exited with code {code}"));
            ExitCode::from(u8::try_from(code).unwrap_or(1))
        }
        None => ExitCode::FAILURE,
    })
}

pub fn clean(cwd: &Path) -> Result<()> {
    let root = Project::locate(cwd)?.root;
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
    let shown: Vec<&RegistryEntry> = REGISTRY.iter().filter(|entry| !entry.hidden).collect();
    let width = shown.iter().map(|entry| entry.name.len()).max().unwrap_or(0);
    for entry in shown {
        println!("  {:<width$}  {}", entry.name, entry.description);
        let component_width = entry.components.iter().map(|component| component.name.len()).max().unwrap_or(0);
        for component in entry.components {
            println!("  {:<width$}    {:<component_width$}  {}", "", component.name, component.description);
        }
    }
    println!("\nPick components with `kiln add <name> --components a,b` or `components = [\"a\", \"b\"]` in kiln.toml.");
    println!("Any other CMake project works with `kiln add <name> --git <url> --target <cmake target>`.");
}

pub fn update(cwd: &Path, only: Option<&str>) -> Result<()> {
    let root = member_root(cwd)?;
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

#[derive(clap::Subcommand)]
pub enum ToolchainAction {
    #[command(about = "Show every compiler kiln can use, with its version and C++26 reflection support")]
    List,
    #[command(about = "Register a GCC or clang build, such as a trunk build, under a name")]
    Add {
        #[arg(help = "Name to use with compiler = \"<name>\" or --compiler <name>")]
        name: String,
        #[arg(help = "The g++ or clang++ executable, or the folder (or its bin folder) holding it")]
        path: PathBuf,
    },
    #[command(about = "Forget a registered toolchain")]
    Remove { name: String },
}

fn yes_no(value: bool) -> &'static str {
    if value {
        "yes"
    } else {
        "no"
    }
}

pub fn toolchain(action: &ToolchainAction) -> Result<()> {
    match action {
        ToolchainAction::List => {
            let listings = toolchain::listings()?;
            if listings.is_empty() {
                println!("No compilers found. Install GCC, clang or Visual Studio, or register one with `kiln toolchain add`.");
                return Ok(());
            }
            let width = listings.iter().map(|listing| listing.name.len()).max().unwrap_or(4).max(4);
            println!("{:<width$}  REFLECTION  VERSION", "NAME");
            for listing in &listings {
                println!("{:<width$}  {:<10}  {}", listing.name, yes_no(listing.reflection), listing.version);
                if listing.location != "PATH" && listing.location != "Visual Studio" {
                    println!("{:<width$}              {}", "", listing.location);
                }
            }
            println!("\nUse one with compiler = \"<name>\" under [build] in kiln.toml, or --compiler <name> for a single build.");
            Ok(())
        }
        ToolchainAction::Add { name, path } => {
            if toolchain::BUILT_IN_NAMES.contains(&name.as_str()) {
                bail!("`{name}` is a built-in compiler name, pick another one such as `{name}-trunk`");
            }
            manifest::validate_name(name).context("toolchain names follow the same rules as project names")?;
            let (entry, version) = toolchain::detect(path)?;
            let reflection = toolchain::supports_reflection(&entry.cxx)?;
            config::add_toolchain(name, &entry)?;
            ui::status("Added", &format!("toolchain `{name}`"));
            eprintln!("             {version}");
            eprintln!("             {} {}", entry.family.as_str(), entry.cxx);
            eprintln!("             C++26 reflection {}", if reflection { "supported" } else { "not supported" });
            Ok(())
        }
        ToolchainAction::Remove { name } => {
            if !config::remove_toolchain(name)? {
                bail!("no toolchain named `{name}` is registered, see `kiln toolchain list`");
            }
            ui::status("Removed", &format!("toolchain `{name}`"));
            Ok(())
        }
    }
}

const FORMATTED_EXTENSIONS: &[&str] = &["c", "cc", "cpp", "cxx", "h", "hh", "hpp", "hxx", "inl", "ipp"];

fn collect_formattable(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_formattable(&path, found);
        } else if path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| FORMATTED_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()))
        {
            found.push(path);
        }
    }
}

pub fn fmt(cwd: &Path, check: bool) -> Result<ExitCode> {
    let project = Project::locate(cwd)?;
    let root = project.root.clone();
    if !toolchain::runs("clang-format") {
        bail!("`clang-format` was not found on PATH, it comes with LLVM (`winget install LLVM.LLVM`) or your package manager");
    }
    let mut files = Vec::new();
    for index in project.selection(None)? {
        for dir in ["src", "include", "tests"] {
            collect_formattable(&project.members[index].root.join(dir), &mut files);
        }
    }
    files.sort();
    if files.is_empty() {
        ui::status("Formatted", "nothing, there are no source files yet");
        return Ok(ExitCode::SUCCESS);
    }
    let mode: &[&str] = if check { &["--dry-run", "--Werror"] } else { &["-i"] };
    let mut clean = true;
    for chunk in files.chunks(64) {
        let status = Command::new("clang-format")
            .args(mode)
            .args(chunk)
            .current_dir(&root)
            .status()
            .context("failed to run clang-format")?;
        clean &= status.success();
    }
    match (check, clean) {
        (false, true) => {
            ui::status("Formatted", &format!("{} files", files.len()));
            Ok(ExitCode::SUCCESS)
        }
        (false, false) => bail!("clang-format failed, see the output above"),
        (true, true) => {
            ui::status("Checked", &format!("{} files are formatted", files.len()));
            Ok(ExitCode::SUCCESS)
        }
        (true, false) => {
            ui::error("some files need formatting, run `kiln fmt` to fix them");
            Ok(ExitCode::FAILURE)
        }
    }
}

pub fn info(cwd: &Path, options: &BuildOptions) -> Result<()> {
    let project = Project::locate(cwd)?;
    let chosen = profile::resolve_profile(options.profile_name(), &project.profiles)?;
    let features = profile::resolve_features(&project.features, &chosen, &options.features)?;
    let heading = if project.is_workspace { "Workspace" } else { "Project" };
    println!("{heading} {}", project.root.display());

    println!("\nProjects:");
    if project.members.is_empty() {
        println!("  none yet, create one here with `kiln new <name>`");
    }
    for member in &project.members {
        let kind = match member.manifest.package.kind {
            Kind::Bin => "program",
            Kind::Lib => "static library",
            Kind::Shared if chosen.monolithic => "shared library (static in this profile)",
            Kind::Shared => "shared library",
        };
        let missing = resolve::missing_features(&member.manifest, &features.active);
        let state = if missing.is_empty() { String::new() } else { format!(", skipped without feature {}", missing.join(", ")) };
        let origin = if member.inherited { ", from the extended workspace" } else { "" };
        println!("  {:<20} {kind}{state}{origin}", member.name());
    }

    println!();
    configure::print_profiles(&project, Some(&chosen.name))?;
    println!();
    configure::print_features(&project, &chosen.name, &options.features)
}
