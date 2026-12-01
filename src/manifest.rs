use crate::fetch::GitRef;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const MANIFEST_NAME: &str = "kiln.toml";
pub const DEPENDENCIES: &str = "dependencies";
pub const DEV_DEPENDENCIES: &str = "dev-dependencies";

const CPP_STANDARDS: &[u32] = &[11, 14, 17, 20, 23, 26];
const C_STANDARDS: &[u32] = &[99, 11, 17, 23];
const RESERVED_NAMES: &[&str] = &["all", "clean", "help", "install", "package", "test", "edit_cache", "rebuild_cache"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub package: Package,
    #[serde(default)]
    pub dependencies: BTreeMap<String, DependencySpec>,
    #[serde(default, rename = "dev-dependencies")]
    pub dev_dependencies: BTreeMap<String, DependencySpec>,
    #[serde(default)]
    pub build: BuildSettings,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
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
}

impl Package {
    pub fn standard(&self) -> u32 {
        self.std.unwrap_or(match self.lang {
            Lang::Cpp => 23,
            Lang::C => 17,
        })
    }
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Bin,
    Lib,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    Cpp,
    C,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildSettings {
    pub compiler: Option<String>,
    #[serde(default = "default_true")]
    pub warnings: bool,
    #[serde(default)]
    pub defines: Vec<String>,
    #[serde(default)]
    pub flags: Vec<String>,
    #[serde(default)]
    pub libs: Vec<String>,
    pub pch: Option<String>,
}

impl Default for BuildSettings {
    fn default() -> Self {
        Self { compiler: None, warnings: true, defines: Vec::new(), flags: Vec::new(), libs: Vec::new(), pch: None }
    }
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
}

impl DependencySpec {
    pub fn source(&self) -> Result<Source<'_>> {
        let detail = match self {
            DependencySpec::Version(version) => return Ok(Source::Registry { version }),
            DependencySpec::Detailed(detail) => detail,
        };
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
        match self {
            DependencySpec::Version(_) => &[],
            DependencySpec::Detailed(detail) => &detail.targets,
        }
    }

    pub fn options(&self) -> Vec<(String, String)> {
        match self {
            DependencySpec::Version(_) => Vec::new(),
            DependencySpec::Detailed(detail) => {
                detail.options.iter().map(|(key, value)| (key.clone(), value.to_cmake())).collect()
            }
        }
    }
}

fn default_version() -> String {
    "0.1.0".to_owned()
}

fn default_true() -> bool {
    true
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
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Workspace {
    #[serde(default)]
    pub members: Vec<String>,
    pub default_run: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceBuild {
    pub compiler: Option<String>,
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
    Ok(AnyManifest::Workspace(toml::from_str(&text).with_context(invalid)?))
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

pub fn parse(text: &str) -> Result<Manifest> {
    let manifest: Manifest = toml::from_str(text)?;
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
        assert!(manifest.build.warnings);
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
}
