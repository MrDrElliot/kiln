use crate::builder::BuildOptions;
use crate::config;
use crate::manifest::Kind;
use crate::profile;
use crate::project::Project;
use crate::registry::REGISTRY;
use crate::resolve;
use anyhow::Result;
use serde::Serialize;
use std::path::Path;

#[derive(Serialize)]
struct Info {
    root: String,
    workspace: bool,
    current: Option<String>,
    profile: String,
    compiler: Option<String>,
    members: Vec<MemberInfo>,
    profiles: Vec<ProfileInfo>,
    features: Vec<FeatureInfo>,
    toolchains: Vec<String>,
}

#[derive(Serialize)]
struct MemberInfo {
    name: String,
    kind: &'static str,
    root: String,
    inherited: bool,
    skipped: bool,
    dependencies: Vec<String>,
}

#[derive(Serialize)]
struct ProfileInfo {
    name: String,
    inherits: Option<String>,
    suffix: Option<String>,
}

#[derive(Serialize)]
struct FeatureInfo {
    name: String,
    description: Option<String>,
    active: bool,
    on_by_default: bool,
}

#[derive(Serialize)]
struct Library {
    name: &'static str,
    description: &'static str,
    tests_only: bool,
    components: Vec<ComponentInfo>,
}

#[derive(Serialize)]
struct ComponentInfo {
    name: &'static str,
    description: &'static str,
    requires: &'static [&'static str],
}

fn forward(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Bin => "bin",
        Kind::Lib => "lib",
        Kind::Shared => "shared",
    }
}

pub fn info(cwd: &Path, options: &BuildOptions) -> Result<String> {
    let project = Project::locate(cwd)?;
    let chosen = profile::resolve_profile(options.profile_name(), &project.profiles)?;
    let features = profile::resolve_features(&project.features, &chosen, &options.features)?;
    let defaults = profile::resolve_features(&project.features, &chosen, &[])?;
    let members = project
        .members
        .iter()
        .map(|member| MemberInfo {
            name: member.name().to_owned(),
            kind: kind_name(member.manifest.package.kind),
            root: forward(&member.root),
            inherited: member.inherited,
            skipped: !resolve::missing_features(&member.manifest, &features.active).is_empty(),
            dependencies: member.manifest.dependencies.keys().chain(member.manifest.dev_dependencies.keys()).cloned().collect(),
        })
        .collect();
    let profiles = profile::profile_names(&project.profiles)
        .into_iter()
        .map(|name| {
            let def = project.profiles.get(&name);
            ProfileInfo {
                inherits: def.and_then(|def| def.inherits.clone()),
                suffix: def.and_then(|def| def.suffix.clone()),
                name,
            }
        })
        .collect();
    let feature_list = project
        .features
        .iter()
        .map(|(name, def)| FeatureInfo {
            name: name.clone(),
            description: def.description.clone(),
            active: features.active.contains(name),
            on_by_default: defaults.active.contains(name),
        })
        .collect();
    let report = Info {
        root: forward(&project.root),
        workspace: project.is_workspace,
        current: project.current.map(|index| project.members[index].name().to_owned()),
        profile: chosen.name.clone(),
        compiler: options.compiler.clone().or_else(|| project.compiler.clone()),
        members,
        profiles,
        features: feature_list,
        toolchains: config::load().map(|settings| settings.toolchains.into_keys().collect()).unwrap_or_default(),
    };
    Ok(serde_json::to_string_pretty(&report)?)
}

pub fn libraries() -> Result<String> {
    let libraries: Vec<Library> = REGISTRY
        .iter()
        .filter(|entry| !entry.hidden)
        .map(|entry| Library {
            name: entry.name,
            description: entry.description,
            tests_only: entry.dev,
            components: entry
                .components
                .iter()
                .map(|component| ComponentInfo { name: component.name, description: component.description, requires: component.requires })
                .collect(),
        })
        .collect();
    Ok(serde_json::to_string_pretty(&libraries)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libraries_json_lists_components_and_skips_hidden_entries() {
        let parsed: serde_json::Value = serde_json::from_str(&libraries().unwrap()).unwrap();
        let entries = parsed.as_array().unwrap();
        let imgui = entries.iter().find(|entry| entry["name"] == "imgui").unwrap();
        assert!(imgui["components"].as_array().unwrap().iter().any(|component| component["name"] == "docking"));
        assert!(entries.iter().all(|entry| entry["name"] != "vulkan-headers"));
    }
}
