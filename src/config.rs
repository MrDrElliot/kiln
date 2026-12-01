use crate::fetch::kiln_home;
use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Family {
    Gcc,
    Clang,
}

impl Family {
    pub fn as_str(self) -> &'static str {
        match self {
            Family::Gcc => "gcc",
            Family::Clang => "clang",
        }
    }
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ToolchainEntry {
    pub family: Family,
    pub cc: String,
    pub cxx: String,
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub toolchains: BTreeMap<String, ToolchainEntry>,
}

pub fn path() -> Result<PathBuf> {
    Ok(kiln_home()?.join("config.toml"))
}

pub fn load() -> Result<Config> {
    let path = path()?;
    match fs::read_to_string(&path) {
        Ok(text) => toml::from_str(&text).with_context(|| format!("invalid {}", path.display())),
        Err(_) => Ok(Config::default()),
    }
}

fn edit(change: impl FnOnce(&mut toml_edit::Table) -> bool) -> Result<bool> {
    let path = path()?;
    let text = fs::read_to_string(&path).unwrap_or_default();
    let mut document: toml_edit::DocumentMut = text.parse().with_context(|| format!("invalid {}", path.display()))?;
    let toolchains = document
        .entry("toolchains")
        .or_insert_with(|| {
            let mut table = toml_edit::Table::new();
            table.set_implicit(true);
            toml_edit::Item::Table(table)
        })
        .as_table_mut()
        .with_context(|| format!("[toolchains] in {} must be a table", path.display()))?;
    let changed = change(toolchains);
    if changed {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("could not create {}", parent.display()))?;
        }
        fs::write(&path, document.to_string()).with_context(|| format!("could not write {}", path.display()))?;
    }
    Ok(changed)
}

pub fn add_toolchain(name: &str, entry: &ToolchainEntry) -> Result<()> {
    edit(|toolchains| {
        let mut table = toml_edit::Table::new();
        table.insert("family", toml_edit::value(entry.family.as_str()));
        table.insert("cc", toml_edit::value(entry.cc.as_str()));
        table.insert("cxx", toml_edit::value(entry.cxx.as_str()));
        toolchains.insert(name, toml_edit::Item::Table(table));
        true
    })?;
    Ok(())
}

pub fn remove_toolchain(name: &str) -> Result<bool> {
    edit(|toolchains| toolchains.remove(name).is_some())
}
