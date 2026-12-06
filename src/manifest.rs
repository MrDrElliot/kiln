use crate::fetch::GitRef;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const MANIFEST_NAME: &str = "kiln.toml";
pub const DEPENDENCIES: &str = "dependencies";
pub const DEV_DEPENDENCIES: &str = "dev-dependencies";

const CPP_STANDARDS: &[u32] = &[11, 14, 17, 20, 23, 26];
const C_STANDARDS: &[u32] = &[99, 11, 17, 23];
const RESERVED_NAMES: &[&str] = &["all", "clean", "help", "install", "package", "test", "edit_cache", "rebuild_cache"];
const PLATFORMS: &[&str] = &["windows", "linux", "macos"];

pub fn current_platform() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub package: Package,
    #[serde(default)]
    pub dependencies: BTreeMap<String, DependencySpec>,
    #[serde(default, rename = "dev-dependencies")]
    pub dev_dependencies: BTreeMap<String, DependencySpec>,
    #[serde(default)]
    pub build: BuildSettings,
    #[serde(default)]
    pub generate: Vec<GenerateStep>,
    #[serde(default, rename = "post-build")]
    pub post_build: Vec<PostBuildStep>,
    #[serde(default)]
    pub profile: BTreeMap<String, ProfileDef>,
    #[serde(default)]
    pub features: BTreeMap<String, FeatureDef>,
    #[serde(default)]
    pub output: OutputSettings,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Package {
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub lang: Lang,
    pub std: Option<u32>,
    #[serde(default)]
    pub reflection: bool,
    #[serde(default)]
    pub required_features: Vec<String>,
}

impl Package {
    pub fn standard(&self) -> u32 {
        self.std.unwrap_or(match self.lang {
            Lang::Cpp => 23,
            Lang::C => 17,
        })
    }

    pub fn export_macro_default(&self) -> String {
        format!("{}_API", self.name.to_ascii_uppercase().replace('-', "_"))
    }
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Bin,
    Lib,
    Shared,
}

impl Kind {
    pub fn is_library(self) -> bool {
        matches!(self, Kind::Lib | Kind::Shared)
    }
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    Cpp,
    C,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(untagged)]
pub enum ExportMacro {
    Enabled(bool),
    Named(String),
}

#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct FileSettings {
    #[serde(default)]
    pub flags: Vec<String>,
    pub unity: Option<bool>,
}

#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct BuildSettings {
    pub compiler: Option<String>,
    pub freestanding: Option<bool>,
    pub warnings: Option<bool>,
    #[serde(default)]
    pub defines: Vec<String>,
    #[serde(default)]
    pub public_defines: Vec<String>,
    #[serde(default)]
    pub flags: Vec<String>,
    #[serde(default)]
    pub link_flags: Vec<String>,
    #[serde(default)]
    pub nasm_flags: Vec<String>,
    #[serde(default)]
    pub libs: Vec<String>,
    #[serde(default)]
    pub lib_dirs: Vec<String>,
    pub include: Option<Vec<String>>,
    pub private_include: Option<Vec<String>>,
    pub sources: Option<Vec<String>>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub force_include: Vec<String>,
    #[serde(default)]
    pub runtime_files: Vec<String>,
    #[serde(default)]
    pub optional_runtime_files: Vec<String>,
    #[serde(default)]
    pub delay_load: Vec<String>,
    pub unity: Option<bool>,
    pub unity_batch: Option<u32>,
    pub rtti: Option<bool>,
    pub exceptions: Option<bool>,
    pub pch: Option<String>,
    pub export_macro: Option<ExportMacro>,
    #[serde(default)]
    pub files: BTreeMap<String, FileSettings>,
    #[serde(default)]
    pub warnings_as_errors: Vec<String>,
    #[serde(default)]
    pub disabled_warnings: Vec<String>,
    pub windows: Option<Box<BuildSettings>>,
    pub linux: Option<Box<BuildSettings>>,
    pub macos: Option<Box<BuildSettings>>,
    pub msvc: Option<CompilerSettings>,
    pub gcc: Option<CompilerSettings>,
    pub clang: Option<CompilerSettings>,
    #[serde(default)]
    pub when: BTreeMap<String, BuildSettings>,
    #[serde(default)]
    pub without: BTreeMap<String, BuildSettings>,
}

impl BuildSettings {
    pub fn warnings(&self) -> bool {
        self.warnings.unwrap_or(true)
    }

    pub fn include_dirs(&self) -> Vec<String> {
        self.include.clone().unwrap_or_else(|| vec!["include".to_owned()])
    }

    pub fn private_include_dirs(&self) -> Vec<String> {
        self.private_include.clone().unwrap_or_else(|| vec!["src".to_owned()])
    }

    pub fn export_macro_name(&self, package: &Package) -> Option<String> {
        match &self.export_macro {
            None | Some(ExportMacro::Enabled(true)) => Some(package.export_macro_default()),
            Some(ExportMacro::Enabled(false)) => None,
            Some(ExportMacro::Named(name)) => Some(name.clone()),
        }
    }

    fn merge(&mut self, overlay: BuildSettings) {
        fn replace<T>(target: &mut Option<T>, value: Option<T>) {
            if value.is_some() {
                *target = value;
            }
        }
        replace(&mut self.compiler, overlay.compiler);
        replace(&mut self.freestanding, overlay.freestanding);
        replace(&mut self.warnings, overlay.warnings);
        replace(&mut self.include, overlay.include);
        replace(&mut self.private_include, overlay.private_include);
        replace(&mut self.unity, overlay.unity);
        replace(&mut self.unity_batch, overlay.unity_batch);
        replace(&mut self.rtti, overlay.rtti);
        replace(&mut self.exceptions, overlay.exceptions);
        replace(&mut self.pch, overlay.pch);
        replace(&mut self.export_macro, overlay.export_macro);
        if let Some(sources) = overlay.sources {
            self.sources.get_or_insert_with(|| vec!["src/**".to_owned()]).extend(sources);
        }
        self.defines.extend(overlay.defines);
        self.public_defines.extend(overlay.public_defines);
        self.flags.extend(overlay.flags);
        self.link_flags.extend(overlay.link_flags);
        self.nasm_flags.extend(overlay.nasm_flags);
        self.libs.extend(overlay.libs);
        self.lib_dirs.extend(overlay.lib_dirs);
        self.exclude.extend(overlay.exclude);
        self.force_include.extend(overlay.force_include);
        self.runtime_files.extend(overlay.runtime_files);
        self.optional_runtime_files.extend(overlay.optional_runtime_files);
        self.delay_load.extend(overlay.delay_load);
        self.warnings_as_errors.extend(overlay.warnings_as_errors);
        self.disabled_warnings.extend(overlay.disabled_warnings);
        for (target, value) in [(&mut self.msvc, overlay.msvc), (&mut self.gcc, overlay.gcc), (&mut self.clang, overlay.clang)] {
            if let Some(value) = value {
                target.get_or_insert_with(CompilerSettings::default).merge(value);
            }
        }
        for (file, settings) in overlay.files {
            let entry = self.files.entry(file).or_default();
            entry.flags.extend(settings.flags);
            replace(&mut entry.unity, settings.unity);
        }
        for (feature, settings) in overlay.when {
            self.when.entry(feature).or_default().merge(settings);
        }
        for (feature, settings) in overlay.without {
            self.without.entry(feature).or_default().merge(settings);
        }
    }

    pub fn compilers(&self) -> [(&'static str, Option<&CompilerSettings>); 3] {
        [("msvc", self.msvc.as_ref()), ("gcc", self.gcc.as_ref()), ("clang", self.clang.as_ref())]
    }

    fn validate_warnings(&self) -> Result<()> {
        crate::warnings::validate(&self.warnings_as_errors, "warnings-as-errors", true)?;
        crate::warnings::validate(&self.disabled_warnings, "disabled-warnings", false)?;
        for (name, settings) in self.compilers() {
            if let Some(settings) = settings {
                crate::warnings::validate(&settings.warnings_as_errors, &format!("[build.{name}] warnings-as-errors"), true)?;
                crate::warnings::validate(&settings.disabled_warnings, &format!("[build.{name}] disabled-warnings"), false)?;
            }
        }
        for overlay in [&self.windows, &self.linux, &self.macos].into_iter().flatten() {
            overlay.validate_warnings()?;
        }
        for overlay in self.when.values().chain(self.without.values()) {
            overlay.validate_warnings()?;
        }
        Ok(())
    }

    pub fn feature_names(&self) -> impl Iterator<Item = &String> {
        self.when.keys().chain(self.without.keys())
    }

    pub fn apply_features(&mut self, features: &BTreeSet<String>) {
        let on: Vec<BuildSettings> =
            self.when.iter().filter(|(feature, _)| features.contains(*feature)).map(|(_, settings)| settings.clone()).collect();
        let off: Vec<BuildSettings> =
            self.without.iter().filter(|(feature, _)| !features.contains(*feature)).map(|(_, settings)| settings.clone()).collect();
        for settings in on.into_iter().chain(off) {
            self.merge(settings);
        }
    }

    fn apply_platform(&mut self, platform: &str) {
        let overlays = [("windows", self.windows.take()), ("linux", self.linux.take()), ("macos", self.macos.take())];
        for (name, overlay) in overlays {
            if let Some(overlay) = overlay {
                if name == platform {
                    self.merge(*overlay);
                }
            }
        }
    }
}

#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct CompilerSettings {
    #[serde(default)]
    pub defines: Vec<String>,
    #[serde(default)]
    pub public_defines: Vec<String>,
    #[serde(default)]
    pub flags: Vec<String>,
    #[serde(default)]
    pub link_flags: Vec<String>,
    #[serde(default)]
    pub libs: Vec<String>,
    #[serde(default)]
    pub warnings_as_errors: Vec<String>,
    #[serde(default)]
    pub disabled_warnings: Vec<String>,
}

impl CompilerSettings {
    fn merge(&mut self, overlay: CompilerSettings) {
        self.defines.extend(overlay.defines);
        self.public_defines.extend(overlay.public_defines);
        self.flags.extend(overlay.flags);
        self.link_flags.extend(overlay.link_flags);
        self.libs.extend(overlay.libs);
        self.warnings_as_errors.extend(overlay.warnings_as_errors);
        self.disabled_warnings.extend(overlay.disabled_warnings);
    }
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct PostBuildStep {
    pub name: Option<String>,
    pub tool: Option<String>,
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    pub platform: Option<String>,
}

impl PostBuildStep {
    pub fn is_active(&self) -> bool {
        self.platform.as_deref().is_none_or(|platform| platform == current_platform())
    }
}

#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct OutputSettings {
    pub dir: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct GenerateStep {
    pub name: Option<String>,
    pub tool: Option<String>,
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub inputs: Vec<String>,
}

#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct ProfileDef {
    pub inherits: Option<String>,
    pub optimize: Option<bool>,
    pub debug_info: Option<bool>,
    pub lto: Option<bool>,
    pub monolithic: Option<bool>,
    pub unity: Option<bool>,
    pub suffix: Option<String>,
    pub output_dir: Option<String>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub defines: Vec<String>,
    #[serde(default)]
    pub flags: Vec<String>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(untagged)]
pub enum FeatureDefault {
    Always(bool),
    InProfiles(Vec<String>),
}

impl Default for FeatureDefault {
    fn default() -> Self {
        FeatureDefault::Always(false)
    }
}

#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct FeatureDef {
    #[serde(default)]
    pub default: FeatureDefault,
    #[serde(default)]
    pub defines: Vec<String>,
    pub description: Option<String>,
    pub suffix: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(untagged)]
pub enum DependencySpec {
    Version(String),
    Detailed(DetailedDependency),
}

#[derive(Debug, Deserialize, Clone, Default)]
#[serde(deny_unknown_fields)]
pub struct DetailedDependency {
    pub version: Option<String>,
    pub git: Option<String>,
    pub tag: Option<String>,
    pub branch: Option<String>,
    pub rev: Option<String>,
    pub path: Option<String>,
    pub subdir: Option<String>,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub options: BTreeMap<String, OptionValue>,
    #[serde(default)]
    pub components: Vec<String>,
    pub feature: Option<String>,
    pub platform: Option<String>,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub workspace: bool,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(untagged)]
pub enum OptionValue {
    Bool(bool),
    Integer(i64),
    Text(String),
}

impl OptionValue {
    pub fn to_cmake(&self) -> String {
        match self {
            OptionValue::Bool(true) => "ON".to_owned(),
            OptionValue::Bool(false) => "OFF".to_owned(),
            OptionValue::Integer(number) => number.to_string(),
            OptionValue::Text(text) => text.clone(),
        }
    }
}

pub enum Source<'a> {
    Registry { version: &'a str },
    Git { url: &'a str, reference: GitRef, subdir: Option<&'a str> },
    Path { path: &'a str },
    Workspace,
}

impl DependencySpec {
    fn detail(&self) -> Option<&DetailedDependency> {
        match self {
            DependencySpec::Version(_) => None,
            DependencySpec::Detailed(detail) => Some(detail),
        }
    }

    pub fn source(&self) -> Result<Source<'_>> {
        let detail = match self {
            DependencySpec::Version(version) => return Ok(Source::Registry { version }),
            DependencySpec::Detailed(detail) => detail,
        };
        if detail.workspace {
            if detail.version.is_some() || detail.git.is_some() || detail.path.is_some() {
                bail!("`workspace = true` finds the project by name, so leave out `version`, `git` and `path`");
            }
            return Ok(Source::Workspace);
        }
        match (&detail.version, &detail.git, &detail.path) {
            (Some(version), None, None) => Ok(Source::Registry { version }),
            (None, Some(url), None) => {
                let reference = match (&detail.tag, &detail.branch, &detail.rev) {
                    (Some(tag), None, None) => GitRef::Tag(tag.clone()),
                    (None, Some(branch), None) => GitRef::Branch(branch.clone()),
                    (None, None, Some(rev)) => GitRef::Rev(rev.clone()),
                    (None, None, None) => GitRef::DefaultBranch,
                    _ => bail!("use at most one of `tag`, `branch` or `rev`"),
                };
                Ok(Source::Git { url, reference, subdir: detail.subdir.as_deref() })
            }
            (None, None, Some(path)) => Ok(Source::Path { path }),
            _ => bail!("give exactly one of `version`, `git` or `path`"),
        }
    }

    pub fn targets(&self) -> &[String] {
        self.detail().map_or(&[], |detail| &detail.targets)
    }

    pub fn options(&self) -> Vec<(String, String)> {
        self.detail()
            .map(|detail| detail.options.iter().map(|(key, value)| (key.clone(), value.to_cmake())).collect())
            .unwrap_or_default()
    }

    pub fn components(&self) -> &[String] {
        self.detail().map_or(&[], |detail| &detail.components)
    }

    pub fn is_private(&self) -> bool {
        self.detail().is_some_and(|detail| detail.private)
    }

    pub fn is_active(&self, features: &BTreeSet<String>) -> bool {
        let Some(detail) = self.detail() else {
            return true;
        };
        let feature_on = detail.feature.as_ref().is_none_or(|feature| features.contains(feature));
        let platform_matches = detail.platform.as_deref().is_none_or(|platform| platform == current_platform());
        feature_on && platform_matches
    }
}

fn default_version() -> String {
    "0.1.0".to_owned()
}

pub fn validate_name(name: &str) -> Result<()> {
    let mut chars = name.chars();
    let starts_well = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if !starts_well || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        bail!("`{name}` is not a valid project name, use letters, digits, `_` and `-`, starting with a letter");
    }
    if RESERVED_NAMES.contains(&name.to_ascii_lowercase().as_str()) {
        bail!("`{name}` is reserved by CMake, pick another project name");
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceManifest {
    pub workspace: Workspace,
    #[serde(default)]
    pub build: WorkspaceBuild,
    #[serde(default)]
    pub profile: BTreeMap<String, ProfileDef>,
    #[serde(default)]
    pub features: BTreeMap<String, FeatureDef>,
    #[serde(default, rename = "post-build")]
    pub post_build: Vec<PostBuildStep>,
    #[serde(default)]
    pub output: OutputSettings,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ForbidRule {
    pub project: String,
    pub dependency: String,
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Workspace {
    #[serde(default)]
    pub members: Vec<String>,
    pub extends: Option<String>,
    pub default_run: Option<String>,
    #[serde(default)]
    pub runner: Vec<String>,
    #[serde(default)]
    pub forbid: Vec<ForbidRule>,
    pub windows: Option<WorkspacePlatform>,
    pub linux: Option<WorkspacePlatform>,
    pub macos: Option<WorkspacePlatform>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspacePlatform {
    pub runner: Option<Vec<String>>,
}

impl Workspace {
    pub fn runner(&self) -> Vec<String> {
        let overlay = match current_platform() {
            "windows" => &self.windows,
            "macos" => &self.macos,
            _ => &self.linux,
        };
        overlay.as_ref().and_then(|platform| platform.runner.clone()).unwrap_or_else(|| self.runner.clone())
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceBuild {
    pub compiler: Option<String>,
    pub freestanding: Option<bool>,
}

pub enum AnyManifest {
    Package(Manifest),
    Workspace(WorkspaceManifest),
}

pub fn load_any(root: &Path) -> Result<AnyManifest> {
    let path = root.join(MANIFEST_NAME);
    let text = fs::read_to_string(&path).with_context(|| format!("could not read {}", path.display()))?;
    let invalid = || format!("invalid {}", path.display());
    let table: toml::Table = toml::from_str(&text).with_context(invalid)?;
    if !table.contains_key("workspace") {
        return Ok(AnyManifest::Package(parse(&text).with_context(invalid)?));
    }
    if table.contains_key("package") {
        bail!("{} has both [workspace] and [package], keep it to [workspace] and give each project its own member folder", path.display());
    }
    let workspace: WorkspaceManifest = toml::from_str(&text).with_context(invalid)?;
    validate_profiles_and_features(&workspace.profile, &workspace.features).with_context(invalid)?;
    validate_post_build(&workspace.post_build).with_context(invalid)?;
    Ok(AnyManifest::Workspace(workspace))
}

pub fn add_workspace_member(workspace_root: &Path, member: &str) -> Result<bool> {
    let (path, mut document) = read_document(workspace_root)?;
    let workspace = document
        .get_mut("workspace")
        .and_then(|item| item.as_table_like_mut())
        .with_context(|| format!("{} has no [workspace] table", path.display()))?;
    if workspace.get("members").is_none() {
        workspace.insert("members", toml_edit::value(toml_edit::Array::new()));
    }
    let members = workspace
        .get_mut("members")
        .and_then(|item| item.as_array_mut())
        .with_context(|| format!("`members` in {} must be a list", path.display()))?;
    if members.iter().any(|existing| existing.as_str() == Some(member)) {
        return Ok(false);
    }
    members.push(member);
    write_document(&path, &document)?;
    Ok(true)
}

fn validate_post_build(steps: &[PostBuildStep]) -> Result<()> {
    for step in steps {
        if step.tool.is_some() == step.command.is_some() {
            bail!("each [[post-build]] step needs exactly one of `tool` (a program in the workspace) or `command`");
        }
        if let Some(platform) = step.platform.as_deref().filter(|platform| !PLATFORMS.contains(platform)) {
            bail!("a [[post-build]] step names platform `{platform}`, use one of {PLATFORMS:?}");
        }
    }
    Ok(())
}

fn validate_profiles_and_features(profiles: &BTreeMap<String, ProfileDef>, features: &BTreeMap<String, FeatureDef>) -> Result<()> {
    for name in profiles.keys().chain(features.keys()) {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            bail!("`{name}` is not a valid profile or feature name, use letters, digits, `-` and `_`");
        }
    }
    Ok(())
}

pub fn parse(text: &str) -> Result<Manifest> {
    let mut manifest: Manifest = toml::from_str(text)?;
    validate_name(&manifest.package.name)?;
    let standard = manifest.package.standard();
    let allowed = match manifest.package.lang {
        Lang::Cpp => CPP_STANDARDS,
        Lang::C => C_STANDARDS,
    };
    if !allowed.contains(&standard) {
        bail!("std = {standard} is not a known standard for this language, use one of {allowed:?}");
    }
    if manifest.package.reflection && (manifest.package.lang != Lang::Cpp || standard < 26) {
        bail!("reflection = true needs a C++ project with std = 26");
    }
    for (name, spec) in manifest.dependencies.iter().chain(&manifest.dev_dependencies) {
        if let Some(platform) = spec.detail().and_then(|detail| detail.platform.as_deref()) {
            if !PLATFORMS.contains(&platform) {
                bail!("dependency `{name}` names platform `{platform}`, use one of {PLATFORMS:?}");
            }
        }
    }
    for step in &manifest.generate {
        if step.tool.is_some() == step.command.is_some() {
            bail!("each [[generate]] step needs exactly one of `tool` (a program in the workspace) or `command`");
        }
    }
    validate_post_build(&manifest.post_build)?;
    validate_profiles_and_features(&manifest.profile, &manifest.features)?;
    manifest.build.validate_warnings()?;
    manifest.build.apply_platform(current_platform());
    Ok(manifest)
}

pub fn load(root: &Path) -> Result<Manifest> {
    match load_any(root)? {
        AnyManifest::Package(manifest) => Ok(manifest),
        AnyManifest::Workspace(_) => bail!("{} is a workspace, not a project", root.join(MANIFEST_NAME).display()),
    }
}

impl Manifest {
    pub fn find_dependency(&self, name: &str) -> Option<(&'static str, &DependencySpec)> {
        self.dependencies
            .get(name)
            .map(|spec| (DEPENDENCIES, spec))
            .or_else(|| self.dev_dependencies.get(name).map(|spec| (DEV_DEPENDENCIES, spec)))
    }
}

fn read_document(root: &Path) -> Result<(PathBuf, toml_edit::DocumentMut)> {
    let path = root.join(MANIFEST_NAME);
    let text = fs::read_to_string(&path).with_context(|| format!("could not read {}", path.display()))?;
    let document = text.parse().with_context(|| format!("invalid {}", path.display()))?;
    Ok((path, document))
}

fn write_document(path: &Path, document: &toml_edit::DocumentMut) -> Result<()> {
    fs::write(path, document.to_string()).with_context(|| format!("could not write {}", path.display()))
}

pub fn set_dependency(root: &Path, section: &str, name: &str, item: toml_edit::Item) -> Result<()> {
    let (path, mut document) = read_document(root)?;
    let other = if section == DEPENDENCIES { DEV_DEPENDENCIES } else { DEPENDENCIES };
    if let Some(table) = document.get_mut(other).and_then(|item| item.as_table_like_mut()) {
        table.remove(name);
    }
    document
        .entry(section)
        .or_insert(toml_edit::table())
        .as_table_like_mut()
        .with_context(|| format!("[{section}] in {MANIFEST_NAME} must be a table"))?
        .insert(name, item);
    write_document(&path, &document)
}

pub fn remove_dependency(root: &Path, name: &str) -> Result<Option<&'static str>> {
    let (path, mut document) = read_document(root)?;
    for section in [DEPENDENCIES, DEV_DEPENDENCIES] {
        let removed = document
            .get_mut(section)
            .and_then(|item| item.as_table_like_mut())
            .is_some_and(|table| table.remove(name).is_some());
        if removed {
            write_document(&path, &document)?;
            return Ok(Some(section));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_dependency_form() {
        let manifest = parse(
            r#"
            [package]
            name = "my-game"

            [dependencies]
            raylib = "6.2"
            fmt = { version = "12.1.0" }
            engine = { path = "../engine" }
            imgui = { git = "https://example.com/imgui", tag = "v1.0", targets = ["imgui"], options = { IMGUI_DEMO = false } }
            "#,
        )
        .unwrap();
        assert_eq!(manifest.package.kind, Kind::Bin);
        assert_eq!(manifest.package.standard(), 23);
        assert!(manifest.build.warnings());
        assert!(matches!(manifest.dependencies["raylib"].source().unwrap(), Source::Registry { version: "6.2" }));
        assert!(matches!(manifest.dependencies["fmt"].source().unwrap(), Source::Registry { version: "12.1.0" }));
        assert!(matches!(manifest.dependencies["engine"].source().unwrap(), Source::Path { path: "../engine" }));
        let imgui = &manifest.dependencies["imgui"];
        assert!(matches!(imgui.source().unwrap(), Source::Git { reference: GitRef::Tag(_), .. }));
        assert_eq!(imgui.options(), [("IMGUI_DEMO".to_owned(), "OFF".to_owned())]);
    }

    #[test]
    fn rejects_bad_names_and_standards() {
        assert!(parse("[package]\nname = \"9lives\"").is_err());
        assert!(parse("[package]\nname = \"test\"").is_err());
        assert!(parse("[package]\nname = \"ok\"\nstd = 19").is_err());
        assert!(parse("[package]\nname = \"ok\"\nlang = \"c\"\nstd = 17").is_ok());
        assert!(parse("[package]\nname = \"ok\"\nreflection = true").is_err());
        assert!(parse("[package]\nname = \"ok\"\nstd = 26\nreflection = true").is_ok());
    }

    #[test]
    fn applies_only_the_current_platform_overlay() {
        let manifest = parse(
            r#"
            [package]
            name = "glfw"
            kind = "lib"

            [build]
            defines = ["COMMON"]
            sources = ["src/init.c"]

            [build.windows]
            defines = ["_GLFW_WIN32"]
            sources = ["src/win32_init.c"]
            libs = ["gdi32"]

            [build.linux]
            defines = ["_GLFW_X11"]
            sources = ["src/x11_init.c"]
            "#,
        )
        .unwrap();
        let build = &manifest.build;
        assert!(build.windows.is_none() && build.linux.is_none());
        assert_eq!(build.defines[0], "COMMON");
        let expected = if cfg!(windows) { "_GLFW_WIN32" } else { "_GLFW_X11" };
        assert_eq!(build.defines.last().unwrap(), expected);
        assert_eq!(build.sources.as_ref().unwrap().len(), 2);
    }

    #[test]
    fn gates_dependencies_on_features_and_platforms() {
        let manifest = parse(
            r#"
            [package]
            name = "runtime"
            kind = "shared"

            [dependencies]
            always = { path = "../always" }
            reporter = { path = "../reporter", feature = "crash-reports" }
            winonly = { path = "../winonly", platform = "windows" }
            "#,
        )
        .unwrap();
        let none = BTreeSet::new();
        let with_reports: BTreeSet<String> = ["crash-reports".to_owned()].into();
        assert!(manifest.dependencies["always"].is_active(&none));
        assert!(!manifest.dependencies["reporter"].is_active(&none));
        assert!(manifest.dependencies["reporter"].is_active(&with_reports));
        assert_eq!(manifest.dependencies["winonly"].is_active(&none), cfg!(windows));
        assert_eq!(manifest.build.export_macro_name(&manifest.package).as_deref(), Some("RUNTIME_API"));
    }

    #[test]
    fn feature_overlays_apply_when_on_or_off() {
        let manifest = parse(
            r#"
            [package]
            name = "runtime"
            kind = "shared"

            [build.when.dev-tools]
            public-defines = ["APP_DEV_TOOLS"]

            [build.without.dev-tools]
            exclude = ["src/tools/panels"]
            "#,
        )
        .unwrap();
        let mut with_tools = manifest.build.clone();
        with_tools.apply_features(&["dev-tools".to_owned()].into());
        assert_eq!(with_tools.public_defines, ["APP_DEV_TOOLS"]);
        assert!(with_tools.exclude.is_empty());
        let mut without = manifest.build.clone();
        without.apply_features(&BTreeSet::new());
        assert!(without.public_defines.is_empty());
        assert_eq!(without.exclude, ["src/tools/panels"]);
    }

    #[test]
    fn moves_dependency_between_sections_and_keeps_comments() {
        let dir = std::env::temp_dir().join(format!("kiln-manifest-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(MANIFEST_NAME), "[package]\nname = \"ok\"\n\n[dependencies]\n# keep me\nglm = \"1.0.3\"\nfmt = \"12.0.0\"\n").unwrap();

        set_dependency(&dir, DEV_DEPENDENCIES, "fmt", toml_edit::value("12.1.0")).unwrap();
        let text = fs::read_to_string(dir.join(MANIFEST_NAME)).unwrap();
        assert!(text.contains("# keep me\nglm"));
        let manifest = parse(&text).unwrap();
        assert_eq!(manifest.dependencies.keys().collect::<Vec<_>>(), ["glm"]);
        assert!(matches!(manifest.find_dependency("fmt"), Some((DEV_DEPENDENCIES, _))));

        assert_eq!(remove_dependency(&dir, "fmt").unwrap(), Some(DEV_DEPENDENCIES));
        assert_eq!(remove_dependency(&dir, "fmt").unwrap(), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_ambiguous_dependency() {
        let manifest = parse("[package]\nname = \"ok\"\n[dependencies]\nx = { git = \"u\", path = \"p\" }").unwrap();
        assert!(manifest.dependencies["x"].source().is_err());
    }

    #[test]
    fn picks_the_current_platform_runner() {
        let workspace: WorkspaceManifest = toml::from_str(
            r#"
            [workspace]
            runner = ["qemu", "-accel", "kvm"]

            [workspace.windows]
            runner = ["qemu", "-accel", "whpx"]
            "#,
        )
        .unwrap();
        let expected = if cfg!(windows) { "whpx" } else { "kvm" };
        assert_eq!(workspace.workspace.runner()[2], expected);
    }

    #[test]
    fn keeps_post_build_steps_to_their_platform() {
        let manifest = parse("[package]
name = \"ok\"
[[post-build]]
command = \"x\"
platform = \"linux\"").unwrap();
        assert_eq!(manifest.post_build[0].is_active(), current_platform() == "linux");
        assert!(parse("[package]
name = \"ok\"
[[post-build]]
command = \"x\"
platform = \"beos\"").is_err());
    }

    #[test]
    fn reads_freestanding_from_the_workspace() {
        let workspace: WorkspaceManifest = toml::from_str("[workspace]
[build]
freestanding = true").unwrap();
        assert_eq!(workspace.build.freestanding, Some(true));
    }
}
