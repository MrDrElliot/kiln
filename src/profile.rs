use crate::manifest::{FeatureDef, FeatureDefault, ProfileDef};
use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet};

pub const BUILT_IN_PROFILES: &[&str] = &["debug", "release"];

#[derive(Debug, Clone)]
pub struct Profile {
    pub name: String,
    pub optimize: bool,
    pub debug_info: bool,
    pub lto: bool,
    pub monolithic: bool,
    pub unity: Option<bool>,
    pub suffix: Option<String>,
    pub output_dir: Option<String>,
    pub features: Vec<String>,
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
            output_dir: None,
            features: Vec::new(),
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
        if def.output_dir.is_some() {
            self.output_dir = def.output_dir.clone();
        }
        for feature in &def.features {
            if !self.features.contains(feature) {
                self.features.push(feature.clone());
            }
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
                None => bail!("there is no profile named `{current}`, the profiles are {}", profile_names(defs).join(", ")),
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
    let mut names: Vec<String> = BUILT_IN_PROFILES.iter().map(|name| name.to_string()).collect();
    names.extend(defs.keys().filter(|name| !names.contains(name)).cloned().collect::<Vec<_>>());
    names
}

fn default_state(def: &FeatureDef, profile: &Profile) -> bool {
    match &def.default {
        FeatureDefault::Always(state) => *state,
        FeatureDefault::InProfiles(profiles) => profiles.iter().any(|name| *name == profile.name),
    }
}

pub struct FeatureSet {
    pub active: BTreeSet<String>,
    pub defines: Vec<String>,
    pub suffix: String,
}

fn unknown_feature(defs: &BTreeMap<String, FeatureDef>, name: &str) -> String {
    let known: Vec<&str> = defs.keys().map(String::as_str).collect();
    if known.is_empty() {
        format!("there is no feature named `{name}`, this project defines no [features] (add one with `kiln feature add {name}`)")
    } else {
        format!("there is no feature named `{name}`, the features are {}", known.join(", "))
    }
}

pub fn resolve_features(defs: &BTreeMap<String, FeatureDef>, profile: &Profile, requested: &[String]) -> Result<FeatureSet> {
    let mut active: BTreeSet<String> =
        defs.iter().filter(|(_, def)| default_state(def, profile)).map(|(name, _)| name.clone()).collect();
    for feature in &profile.features {
        if !defs.contains_key(feature) {
            let known: Vec<&str> = defs.keys().map(String::as_str).collect();
            let listed = if known.is_empty() { "none are defined yet".to_owned() } else { format!("the features are {}", known.join(", ")) };
            bail!("profile `{}` turns on the feature `{feature}`, which does not exist ({listed})", profile.name);
        }
        active.insert(feature.clone());
    }
    for request in requested.iter().map(|request| request.trim()).filter(|request| !request.is_empty()) {
        let (name, state) = match request.split_once('=') {
            Some((name, state)) => (name.trim(), state.trim().to_ascii_lowercase()),
            None => (request, "on".to_owned()),
        };
        let def = defs.get(name).with_context(|| unknown_feature(defs, name))?;
        let on = match state.as_str() {
            "on" | "true" | "yes" => true,
            "off" | "false" | "no" => false,
            "auto" | "default" => default_state(def, profile) || profile.features.iter().any(|feature| feature == name),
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
            [profiling]
            inherits = "release"
            debug-info = true
            suffix = "-Profiling"
            features = ["profiler"]
            defines = ["APP_PROFILING"]

            [final]
            inherits = "profiling"
            debug-info = false
            lto = true
            monolithic = true
            defines = ["APP_FINAL"]

            [loop-a]
            inherits = "loop-b"

            [loop-b]
            inherits = "loop-a"
            "#,
        )
        .unwrap()
    }

    fn features() -> BTreeMap<String, FeatureDef> {
        toml::from_str(
            r#"
            [logging]
            default = ["debug"]
            defines = ["APP_LOGGING"]

            [profiler]
            defines = ["APP_PROFILER"]

            [tools]
            defines = ["APP_TOOLS=1"]
            suffix = "-Tools"
            "#,
        )
        .unwrap()
    }

    #[test]
    fn profiles_inherit_and_accumulate() {
        let defs = profiles();
        let profiling = resolve_profile("profiling", &defs).unwrap();
        assert_eq!(profiling.cmake_build_type(), "RelWithDebInfo");
        assert_eq!(profiling.suffix.as_deref(), Some("-Profiling"));
        let final_build = resolve_profile("final", &defs).unwrap();
        assert_eq!(final_build.cmake_build_type(), "Release");
        assert!(final_build.lto && final_build.monolithic);
        assert_eq!(final_build.defines, ["APP_PROFILING", "APP_FINAL"]);
        assert_eq!(final_build.features, ["profiler"]);
        assert_eq!(resolve_profile("debug", &defs).unwrap().cmake_build_type(), "Debug");
        assert!(resolve_profile("loop-a", &defs).is_err());
        assert!(resolve_profile("nope", &defs).is_err());
    }

    #[test]
    fn features_follow_defaults_profiles_and_overrides() {
        let profile_defs = profiles();
        let defs = features();
        let debug = resolve_profile("debug", &profile_defs).unwrap();
        let profiling = resolve_profile("profiling", &profile_defs).unwrap();

        let in_debug = resolve_features(&defs, &debug, &[]).unwrap();
        assert_eq!(in_debug.active.iter().collect::<Vec<_>>(), ["logging"]);
        assert_eq!(in_debug.defines, ["APP_LOGGING"]);

        let in_profiling = resolve_features(&defs, &profiling, &[]).unwrap();
        assert_eq!(in_profiling.active.iter().collect::<Vec<_>>(), ["profiler"]);

        let tools = resolve_features(&defs, &debug, &["tools".to_owned()]).unwrap();
        assert_eq!(tools.suffix, "-Tools");
        let overridden = resolve_features(&defs, &profiling, &["profiler=off".to_owned(), "logging".to_owned()]).unwrap();
        assert_eq!(overridden.active.iter().collect::<Vec<_>>(), ["logging"]);
        let back_to_default = resolve_features(&defs, &profiling, &["profiler=off".to_owned(), "profiler=auto".to_owned()]).unwrap();
        assert!(back_to_default.active.contains("profiler"));

        assert!(resolve_features(&defs, &debug, &["nope".to_owned()]).is_err());
        assert!(resolve_features(&defs, &debug, &["logging=maybe".to_owned()]).is_err());
        let mut broken = debug.clone();
        broken.features.push("missing".to_owned());
        assert!(resolve_features(&defs, &broken, &[]).is_err());
    }
}
