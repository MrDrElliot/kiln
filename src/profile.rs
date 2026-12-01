use crate::manifest::{FeatureDef, FeatureDefault, ProfileDef};
use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
pub struct Profile {
    pub name: String,
    pub optimize: bool,
    pub debug_info: bool,
    pub lto: bool,
    pub monolithic: bool,
    pub unity: Option<bool>,
    pub suffix: Option<String>,
    pub defines: Vec<String>,
    pub flags: Vec<String>,
}

impl Profile {
    fn built_in(name: &str) -> Option<Self> {
        let optimize = match name {
            "debug" => false,
            "release" => true,
            _ => return None,
        };
        Some(Profile {
            name: name.to_owned(),
            optimize,
            debug_info: !optimize,
            lto: false,
            monolithic: false,
            unity: None,
            suffix: None,
            defines: Vec::new(),
            flags: Vec::new(),
        })
    }

    pub fn cmake_build_type(&self) -> &'static str {
        match (self.optimize, self.debug_info) {
            (true, true) => "RelWithDebInfo",
            (true, false) => "Release",
            (false, _) => "Debug",
        }
    }

    fn apply(&mut self, def: &ProfileDef) {
        self.optimize = def.optimize.unwrap_or(self.optimize);
        self.debug_info = def.debug_info.unwrap_or(self.debug_info);
        self.lto = def.lto.unwrap_or(self.lto);
        self.monolithic = def.monolithic.unwrap_or(self.monolithic);
        self.unity = def.unity.or(self.unity);
        if def.suffix.is_some() {
            self.suffix = def.suffix.clone();
        }
        self.defines.extend(def.defines.iter().cloned());
        self.flags.extend(def.flags.iter().cloned());
    }
}

pub fn resolve_profile(name: &str, defs: &BTreeMap<String, ProfileDef>) -> Result<Profile> {
    let mut chain: Vec<&str> = Vec::new();
    let mut current = name;
    let mut base = loop {
        if chain.contains(&current) {
            bail!("profile `{name}` inherits from itself through {}", chain.join(" -> "));
        }
        chain.push(current);
        match defs.get(current).and_then(|def| def.inherits.as_deref()) {
            Some(parent) => current = parent,
            None => match Profile::built_in(current) {
                Some(profile) => break profile,
                None if defs.contains_key(current) => bail!(
                    "profile `{current}` needs `inherits = \"debug\"` or `inherits = \"release\"` (or another profile) to start from"
                ),
                None => {
                    let known: Vec<&str> = ["debug", "release"].into_iter().chain(defs.keys().map(String::as_str)).collect();
                    bail!("there is no profile named `{current}`, the profiles are {}", known.join(", "));
                }
            },
        }
    };
    for level in chain.iter().rev() {
        if let Some(def) = defs.get(*level) {
            base.apply(def);
        }
    }
    base.name = name.to_owned();
    Ok(base)
}

pub fn profile_names(defs: &BTreeMap<String, ProfileDef>) -> Vec<String> {
    let mut names: Vec<String> = vec!["debug".to_owned(), "release".to_owned()];
    names.extend(defs.keys().filter(|name| !names.contains(name)).cloned().collect::<Vec<_>>());
    names
}

fn default_state(def: &FeatureDef, profile: &str) -> bool {
    match &def.default {
        FeatureDefault::Always(state) => *state,
        FeatureDefault::InProfiles(profiles) => profiles.iter().any(|name| name == profile),
    }
}

pub struct FeatureSet {
    pub active: BTreeSet<String>,
    pub defines: Vec<String>,
    pub suffix: String,
}

pub fn resolve_features(defs: &BTreeMap<String, FeatureDef>, profile: &str, requested: &[String]) -> Result<FeatureSet> {
    let mut active: BTreeSet<String> =
        defs.iter().filter(|(_, def)| default_state(def, profile)).map(|(name, _)| name.clone()).collect();
    for request in requested.iter().map(|request| request.trim()).filter(|request| !request.is_empty()) {
        let (name, state) = match request.split_once('=') {
            Some((name, state)) => (name.trim(), state.trim().to_ascii_lowercase()),
            None => (request, "on".to_owned()),
        };
        let def = defs.get(name).with_context(|| {
            let known: Vec<&str> = defs.keys().map(String::as_str).collect();
            if known.is_empty() {
                format!("there is no feature named `{name}`, this project defines no [features]")
            } else {
                format!("there is no feature named `{name}`, the features are {}", known.join(", "))
            }
        })?;
        let on = match state.as_str() {
            "on" | "true" | "yes" => true,
            "off" | "false" | "no" => false,
            "auto" | "default" => default_state(def, profile),
            other => bail!("`{other}` is not a feature state, use {name}=on, {name}=off or {name}=auto"),
        };
        if on {
            active.insert(name.to_owned());
        } else {
            active.remove(name);
        }
    }
    let defines = active.iter().flat_map(|name| defs[name].defines.iter().cloned()).collect();
    let suffix = active.iter().filter_map(|name| defs[name].suffix.as_deref()).collect();
    Ok(FeatureSet { active, defines, suffix })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profiles() -> BTreeMap<String, ProfileDef> {
        toml::from_str(
            r#"
            [development]
            inherits = "release"
            debug-info = true
            suffix = "-Development"
            defines = ["LE_DEVELOPMENT"]

            [shipping]
            inherits = "development"
            debug-info = false
            lto = true
            monolithic = true
            defines = ["LE_SHIPPING"]

            [loop-a]
            inherits = "loop-b"

            [loop-b]
            inherits = "loop-a"
            "#,
        )
        .unwrap()
    }

    #[test]
    fn profiles_inherit_and_accumulate() {
        let defs = profiles();
        let development = resolve_profile("development", &defs).unwrap();
        assert_eq!(development.cmake_build_type(), "RelWithDebInfo");
        assert_eq!(development.suffix.as_deref(), Some("-Development"));
        let shipping = resolve_profile("shipping", &defs).unwrap();
        assert_eq!(shipping.cmake_build_type(), "Release");
        assert!(shipping.lto && shipping.monolithic);
        assert_eq!(shipping.defines, ["LE_DEVELOPMENT", "LE_SHIPPING"]);
        assert_eq!(resolve_profile("debug", &defs).unwrap().cmake_build_type(), "Debug");
        assert!(resolve_profile("loop-a", &defs).is_err());
        assert!(resolve_profile("nope", &defs).is_err());
    }

    #[test]
    fn features_follow_profile_defaults_and_overrides() {
        let defs: BTreeMap<String, FeatureDef> = toml::from_str(
            r#"
            [tracy]
            default = ["debug", "development"]
            defines = ["TRACY_ENABLE"]

            [editor]
            defines = ["WITH_EDITOR=1"]
            suffix = "-Editor"
            "#,
        )
        .unwrap();
        let editor: FeatureSet = resolve_features(&defs, "debug", &["editor".to_owned()]).unwrap();
        assert_eq!(editor.suffix, "-Editor");
        let debug = resolve_features(&defs, "debug", &[]).unwrap();
        assert!(debug.active.contains("tracy") && !debug.active.contains("editor"));
        assert_eq!(debug.defines, ["TRACY_ENABLE"]);
        let shipping = resolve_features(&defs, "shipping", &[]).unwrap();
        assert!(shipping.active.is_empty());
        let overridden = resolve_features(&defs, "debug", &["tracy=off".to_owned(), "editor".to_owned()]).unwrap();
        assert_eq!(overridden.active.iter().collect::<Vec<_>>(), ["editor"]);
        assert!(resolve_features(&defs, "debug", &["nope".to_owned()]).is_err());
        assert!(resolve_features(&defs, "debug", &["tracy=maybe".to_owned()]).is_err());
    }
}
