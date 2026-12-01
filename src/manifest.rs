use crate::fetch::GitRef;
use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const MANIFEST_NAME: &str = "kiln.toml";

const CPP_STANDARDS: &[u32] = &[11, 14, 17, 20, 23, 26];
const C_STANDARDS: &[u32] = &[99, 11, 17, 23];
const RESERVED_NAMES: &[&str] = &["all", "clean", "help", "install", "package", "test", "edit_cache", "rebuild_cache"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub package: Package,
    #[serde(default)]
    pub dependencies: BTreeMap<String, DependencySpec>,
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
}

impl Default for BuildSettings {
    fn default() -> Self {
        Self { compiler: None, warnings: true, defines: Vec::new(), flags: Vec::new(), libs: Vec::new() }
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

pub fn find_root(start: &Path) -> Result<PathBuf> {
    start
        .ancestors()
        .find(|dir| dir.join(MANIFEST_NAME).is_file())
        .map(Path::to_path_buf)
        .with_context(|| format!("could not find {MANIFEST_NAME} here or in any parent folder, run `kiln new` or `kiln init` first"))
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
    Ok(manifest)
}

pub fn load(root: &Path) -> Result<Manifest> {
    let path = root.join(MANIFEST_NAME);
    let text = fs::read_to_string(&path).with_context(|| format!("could not read {}", path.display()))?;
    parse(&text).with_context(|| format!("invalid {}", path.display()))
}

fn edit_document(root: &Path, edit: impl FnOnce(&mut toml_edit::Table) -> Result<()>) -> Result<()> {
    let path = root.join(MANIFEST_NAME);
    let text = fs::read_to_string(&path).with_context(|| format!("could not read {}", path.display()))?;
    let mut document: toml_edit::DocumentMut = text.parse().with_context(|| format!("invalid {}", path.display()))?;
    let dependencies = document
        .entry("dependencies")
        .or_insert(toml_edit::table())
        .as_table_mut()
        .context("[dependencies] in kiln.toml must be a table")?;
    edit(dependencies)?;
    fs::write(&path, document.to_string()).with_context(|| format!("could not write {}", path.display()))
}

pub fn set_dependency(root: &Path, name: &str, item: toml_edit::Item) -> Result<()> {
    edit_document(root, |dependencies| {
        dependencies.insert(name, item);
        Ok(())
    })
}

pub fn remove_dependency(root: &Path, name: &str) -> Result<bool> {
    let mut removed = false;
    edit_document(root, |dependencies| {
        removed = dependencies.remove(name).is_some();
        Ok(())
    })?;
    Ok(removed)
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
    }

    #[test]
    fn rejects_ambiguous_dependency() {
        let manifest = parse("[package]\nname = \"ok\"\n[dependencies]\nx = { git = \"u\", path = \"p\" }").unwrap();
        assert!(manifest.dependencies["x"].source().is_err());
    }
}
