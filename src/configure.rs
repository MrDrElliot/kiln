use crate::manifest::{FeatureDefault, Kind, MANIFEST_NAME};
use crate::profile::{self, BUILT_IN_PROFILES};
use crate::project::Project;
use crate::ui;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::Path;

#[derive(clap::Subcommand)]
pub enum ProfileAction {
    #[command(alias = "ls", about = "Show every profile and what it does")]
    List,
    #[command(alias = "set", about = "Create a profile, or change one (including debug and release)")]
    Add(ProfileArgs),
    #[command(alias = "rm", about = "Delete a profile, or the changes made to debug or release")]
    Remove { name: String },
}

#[derive(clap::Args)]
pub struct ProfileArgs {
    pub name: String,
    #[arg(long, help = "Profile to start from (new profiles start from debug)")]
    pub inherits: Option<String>,
    #[arg(long, num_args = 0..=1, default_missing_value = "true", value_name = "BOOL", help = "Optimize the code")]
    pub optimize: Option<bool>,
    #[arg(long, num_args = 0..=1, default_missing_value = "true", value_name = "BOOL", help = "Keep debug information")]
    pub debug_info: Option<bool>,
    #[arg(long, num_args = 0..=1, default_missing_value = "true", value_name = "BOOL", help = "Link-time optimization")]
    pub lto: Option<bool>,
    #[arg(long, num_args = 0..=1, default_missing_value = "true", value_name = "BOOL", help = "Build shared projects as static libraries")]
    pub monolithic: Option<bool>,
    #[arg(long, num_args = 0..=1, default_missing_value = "true", value_name = "BOOL", help = "Unity builds for every project")]
    pub unity: Option<bool>,
    #[arg(long, allow_hyphen_values = true, help = "Added to program and shared library names, such as -Profiling")]
    pub suffix: Option<String>,
    #[arg(long, help = "Where programs and shared libraries go, such as bin/{profile}")]
    pub output_dir: Option<String>,
    #[arg(short = 'F', long = "feature", value_delimiter = ',', help = "Features this profile turns on")]
    pub features: Vec<String>,
    #[arg(short = 'D', long = "define", help = "Define for every project, repeatable")]
    pub defines: Vec<String>,
    #[arg(long = "flag", allow_hyphen_values = true, help = "Compiler flag for every project, repeatable")]
    pub flags: Vec<String>,
}

#[derive(clap::Subcommand)]
pub enum FeatureAction {
    #[command(alias = "ls", about = "Show every feature and when it is on")]
    List,
    #[command(alias = "set", about = "Create a feature, or change one")]
    Add(FeatureArgs),
    #[command(alias = "rm", about = "Delete a feature")]
    Remove { name: String },
}

#[derive(clap::Args)]
pub struct FeatureArgs {
    pub name: String,
    #[arg(long, value_name = "on|off|PROFILES", help = "on, off, or the profiles that turn it on, such as debug,profiling")]
    pub default: Option<String>,
    #[arg(short = 'D', long = "define", help = "Define added while the feature is on, repeatable")]
    pub defines: Vec<String>,
    #[arg(long, help = "One line shown by kiln info")]
    pub description: Option<String>,
    #[arg(long, allow_hyphen_values = true, help = "Added to program and shared library names while on, such as -Tools")]
    pub suffix: Option<String>,
}

fn string_array(items: &[String]) -> toml_edit::Item {
    toml_edit::value(toml_edit::Value::Array(items.iter().map(String::as_str).collect()))
}

fn edit_root(project: &Project, edit: impl FnOnce(&mut toml_edit::DocumentMut) -> Result<()>) -> Result<String> {
    let path = project.root.join(MANIFEST_NAME);
    let original = fs::read_to_string(&path).with_context(|| format!("could not read {}", path.display()))?;
    let mut document: toml_edit::DocumentMut = original.parse().with_context(|| format!("invalid {}", path.display()))?;
    edit(&mut document)?;
    fs::write(&path, document.to_string()).with_context(|| format!("could not write {}", path.display()))?;
    Ok(original)
}

fn restore_if_invalid(project: &Project, original: &str, check: impl FnOnce(&Project) -> Result<()>) -> Result<()> {
    let checked = Project::locate(&project.root).and_then(|reloaded| check(&reloaded));
    if let Err(error) = checked {
        let path = project.root.join(MANIFEST_NAME);
        fs::write(&path, original).with_context(|| format!("could not restore {}", path.display()))?;
        return Err(error.context("left kiln.toml unchanged"));
    }
    Ok(())
}

fn section<'a>(document: &'a mut toml_edit::DocumentMut, group: &str, name: &str) -> Result<(&'a mut toml_edit::Table, bool)> {
    let groups = document
        .entry(group)
        .or_insert_with(|| {
            let mut table = toml_edit::Table::new();
            table.set_implicit(true);
            toml_edit::Item::Table(table)
        })
        .as_table_mut()
        .with_context(|| format!("[{group}] in {MANIFEST_NAME} must be a table"))?;
    let existed = groups.contains_key(name);
    let table = groups
        .entry(name)
        .or_insert(toml_edit::table())
        .as_table_mut()
        .with_context(|| format!("[{group}.{name}] in {MANIFEST_NAME} must be a table"))?;
    Ok((table, existed))
}

pub fn validate_name(kind: &str, name: &str) -> Result<()> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("`{name}` is not a valid {kind} name, use letters, digits, `-` and `_`");
    }
    Ok(())
}

pub fn print_profiles(project: &Project, chosen: Option<&str>) -> Result<()> {
    println!("Profiles (build with --profile <name>, change with kiln profile add):");
    for name in profile::profile_names(&project.profiles) {
        let resolved = profile::resolve_profile(&name, &project.profiles)?;
        let mut traits = vec![resolved.cmake_build_type().to_owned()];
        for (on, label) in [(resolved.lto, "lto"), (resolved.monolithic, "monolithic"), (resolved.unity == Some(true), "unity")] {
            if on {
                traits.push(label.to_owned());
            }
        }
        if !resolved.features.is_empty() {
            traits.push(format!("features {}", resolved.features.join(", ")));
        }
        if let Some(suffix) = &resolved.suffix {
            traits.push(format!("suffix {suffix}"));
        }
        if !resolved.defines.is_empty() {
            traits.push(format!("defines {}", resolved.defines.join(" ")));
        }
        if let Some(dir) = resolved.output_dir.as_ref().or(project.output_dir.as_ref()) {
            traits.push(format!("into {dir}"));
        }
        let marker = if chosen == Some(name.as_str()) { "*" } else { " " };
        let origin = match project.profiles.get(&name).and_then(|def| def.inherits.as_deref()) {
            Some(parent) => format!(" (from {parent})"),
            None => String::new(),
        };
        println!(" {marker}{:<19} {}{origin}", name, traits.join(", "));
    }
    Ok(())
}

pub fn print_features(project: &Project, profile_name: &str, requested: &[String]) -> Result<()> {
    if project.features.is_empty() {
        println!("No features yet, add one with `kiln feature add <name> --define <MACRO>`.");
        return Ok(());
    }
    let chosen = profile::resolve_profile(profile_name, &project.profiles)?;
    let active = profile::resolve_features(&project.features, &chosen, requested)?.active;
    println!("Features in profile `{profile_name}` (change one build with -F name or -F name=off):");
    for (name, def) in &project.features {
        let default = match &def.default {
            FeatureDefault::Always(true) => "on by default".to_owned(),
            FeatureDefault::Always(false) => "off by default".to_owned(),
            FeatureDefault::InProfiles(profiles) => format!("on in {}", profiles.join(", ")),
        };
        let state = if active.contains(name) { "on " } else { "off" };
        let defines = if def.defines.is_empty() { String::new() } else { format!(", defines {}", def.defines.join(" ")) };
        let description = def.description.as_deref().map(|text| format!(", {text}")).unwrap_or_default();
        println!("  {state} {name:<18} {default}{defines}{description}");
    }
    Ok(())
}

pub fn profile(cwd: &Path, action: &ProfileAction) -> Result<()> {
    let project = Project::locate(cwd)?;
    match action {
        ProfileAction::List => print_profiles(&project, None),
        ProfileAction::Add(args) => add_profile(&project, args),
        ProfileAction::Remove { name } => remove_profile(&project, name),
    }
}

fn add_profile(project: &Project, args: &ProfileArgs) -> Result<()> {
    validate_name("profile", &args.name)?;
    let built_in = BUILT_IN_PROFILES.contains(&args.name.as_str());
    if built_in && args.inherits.is_some() {
        bail!("`{}` is built in and cannot inherit from another profile", args.name);
    }
    let mut created = false;
    let original = edit_root(project, |document| {
        let (table, existed) = section(document, "profile", &args.name)?;
        created = !existed;
        match &args.inherits {
            Some(parent) => {
                table.insert("inherits", toml_edit::value(parent.as_str()));
            }
            None if !existed && !built_in => {
                table.insert("inherits", toml_edit::value("debug"));
            }
            None => {}
        }
        let flags = [
            ("optimize", args.optimize),
            ("debug-info", args.debug_info),
            ("lto", args.lto),
            ("monolithic", args.monolithic),
            ("unity", args.unity),
        ];
        for (key, value) in flags {
            if let Some(value) = value {
                table.insert(key, toml_edit::value(value));
            }
        }
        for (key, value) in [("suffix", &args.suffix), ("output-dir", &args.output_dir)] {
            if let Some(value) = value {
                table.insert(key, toml_edit::value(value.as_str()));
            }
        }
        for (key, values) in [("features", &args.features), ("defines", &args.defines), ("flags", &args.flags)] {
            if !values.is_empty() {
                table.insert(key, string_array(values));
            }
        }
        Ok(())
    })?;
    restore_if_invalid(project, &original, |reloaded| {
        let resolved = profile::resolve_profile(&args.name, &reloaded.profiles)?;
        profile::resolve_features(&reloaded.features, &resolved, &[])?;
        Ok(())
    })?;
    let reloaded = Project::locate(&project.root)?;
    let resolved = profile::resolve_profile(&args.name, &reloaded.profiles)?;
    let verb = if created && !built_in { "Added" } else { "Updated" };
    let parent = reloaded.profiles.get(&args.name).and_then(|def| def.inherits.clone());
    let origin = parent.map(|parent| format!(", from {parent}")).unwrap_or_default();
    ui::status(verb, &format!("profile `{}` ({}{origin})", args.name, resolved.cmake_build_type()));
    eprintln!("             build with: kiln build --profile {}", args.name);
    Ok(())
}

pub fn check_profile_removal(project: &Project, name: &str) -> Result<()> {
    let dependents: Vec<&str> = project
        .profiles
        .iter()
        .filter(|(_, def)| def.inherits.as_deref() == Some(name))
        .map(|(child, _)| child.as_str())
        .collect();
    if !dependents.is_empty() {
        bail!("profile `{name}` is inherited by {}, change or remove those first", dependents.join(", "));
    }
    if !project.profiles.contains_key(name) {
        if BUILT_IN_PROFILES.contains(&name) {
            bail!("`{name}` is built in and has no changes to remove");
        }
        bail!("there is no profile named `{name}`, the profiles are {}", profile::profile_names(&project.profiles).join(", "));
    }
    Ok(())
}

pub fn check_feature_removal(project: &Project, name: &str) -> Result<()> {
    if !project.features.contains_key(name) {
        let known: Vec<&str> = project.features.keys().map(String::as_str).collect();
        bail!("there is no feature named `{name}`, the features are {}", if known.is_empty() { "none".to_owned() } else { known.join(", ") });
    }
    let uses = uses_of_feature(project, name);
    if !uses.is_empty() {
        bail!("feature `{name}` is still used by {}, remove those uses first", uses.join(", "));
    }
    Ok(())
}

fn remove_profile(project: &Project, name: &str) -> Result<()> {
    check_profile_removal(project, name)?;
    edit_root(project, |document| {
        if let Some(groups) = document.get_mut("profile").and_then(|item| item.as_table_mut()) {
            groups.remove(name);
        }
        Ok(())
    })?;
    let message = if BUILT_IN_PROFILES.contains(&name) { format!("the changes to profile `{name}`") } else { format!("profile `{name}`") };
    ui::status("Removed", &message);
    Ok(())
}

pub fn feature(cwd: &Path, action: &FeatureAction) -> Result<()> {
    let project = Project::locate(cwd)?;
    match action {
        FeatureAction::List => print_features(&project, "debug", &[]),
        FeatureAction::Add(args) => add_feature(&project, args),
        FeatureAction::Remove { name } => remove_feature(&project, name),
    }
}

fn feature_default(project: &Project, text: &str) -> Result<toml_edit::Item> {
    match text.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "yes" => return Ok(toml_edit::value(true)),
        "off" | "false" | "no" => return Ok(toml_edit::value(false)),
        _ => {}
    }
    let known = profile::profile_names(&project.profiles);
    let profiles: Vec<String> = text.split(',').map(|name| name.trim().to_owned()).filter(|name| !name.is_empty()).collect();
    for name in &profiles {
        if !known.contains(name) {
            bail!("--default takes on, off or profile names, and there is no profile named `{name}` ({})", known.join(", "));
        }
    }
    Ok(string_array(&profiles))
}

fn add_feature(project: &Project, args: &FeatureArgs) -> Result<()> {
    validate_name("feature", &args.name)?;
    let default = args.default.as_deref().map(|text| feature_default(project, text)).transpose()?;
    let mut created = false;
    let original = edit_root(project, |document| {
        let (table, existed) = section(document, "features", &args.name)?;
        created = !existed;
        if let Some(default) = default {
            table.insert("default", default);
        }
        if !args.defines.is_empty() {
            table.insert("defines", string_array(&args.defines));
        }
        for (key, value) in [("description", &args.description), ("suffix", &args.suffix)] {
            if let Some(value) = value {
                table.insert(key, toml_edit::value(value.as_str()));
            }
        }
        Ok(())
    })?;
    restore_if_invalid(project, &original, |reloaded| {
        if !reloaded.features.contains_key(&args.name) {
            bail!("the feature `{}` did not save", args.name);
        }
        Ok(())
    })?;
    ui::status(if created { "Added" } else { "Updated" }, &format!("feature `{}`", args.name));
    eprintln!("             turn it on for one build with: kiln build -F {}", args.name);
    Ok(())
}

fn uses_of_feature(project: &Project, name: &str) -> Vec<String> {
    let mut uses = Vec::new();
    for (profile_name, def) in &project.profiles {
        if def.features.iter().any(|feature| feature == name) {
            uses.push(format!("profile `{profile_name}`"));
        }
    }
    for member in &project.members {
        let manifest = &member.manifest;
        let in_dependencies = manifest
            .dependencies
            .values()
            .chain(manifest.dev_dependencies.values())
            .any(|spec| matches!(spec, crate::manifest::DependencySpec::Detailed(detail) if detail.feature.as_deref() == Some(name)));
        let required = manifest.package.required_features.iter().any(|feature| feature == name);
        let overlays = manifest.build.feature_names().any(|feature| feature == name);
        if in_dependencies || required || overlays {
            let kind = if manifest.package.kind == Kind::Bin { "program" } else { "library" };
            uses.push(format!("{kind} `{}`", member.name()));
        }
    }
    uses
}

fn remove_feature(project: &Project, name: &str) -> Result<()> {
    check_feature_removal(project, name)?;
    edit_root(project, |document| {
        if let Some(groups) = document.get_mut("features").and_then(|item| item.as_table_mut()) {
            groups.remove(name);
        }
        Ok(())
    })?;
    ui::status("Removed", &format!("feature `{name}`"));
    Ok(())
}
