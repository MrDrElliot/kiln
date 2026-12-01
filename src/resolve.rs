use crate::fetch::{self, GitRef};
use crate::manifest::{self, DependencySpec, ForbidRule, Manifest, Source, MANIFEST_NAME};
use crate::project::Member;
use crate::registry;
use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

pub struct ExternalDep {
    pub name: String,
    pub source_dir: PathBuf,
    pub targets: Vec<String>,
    pub options: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub target: String,
    pub private: bool,
    pub local: bool,
}

pub struct LocalLib {
    pub root: PathBuf,
    pub manifest: Manifest,
    pub links: Vec<Link>,
}

pub struct MemberLinks {
    pub links: Vec<Link>,
    pub test_links: Vec<Link>,
}

pub struct Graph {
    pub externals: Vec<ExternalDep>,
    pub local_libs: Vec<LocalLib>,
    pub members: Vec<MemberLinks>,
}

pub fn canonical(path: &Path) -> Result<PathBuf> {
    let resolved = path.canonicalize().with_context(|| format!("{} does not exist", path.display()))?;
    let text = resolved.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(plain) if !plain.starts_with("UNC") => Ok(PathBuf::from(plain)),
        _ => Ok(resolved),
    }
}

pub fn missing_features<'a>(manifest: &'a Manifest, features: &BTreeSet<String>) -> Vec<&'a str> {
    manifest.package.required_features.iter().filter(|feature| !features.contains(*feature)).map(String::as_str).collect()
}

pub fn resolve(members: &[Member], active: &[bool], features: &BTreeSet<String>) -> Result<Graph> {
    let workspace: BTreeMap<String, PathBuf> = members.iter().map(|member| (member.name().to_owned(), member.root.clone())).collect();
    let mut resolver = Resolver::new(features, &workspace);
    let mut member_links = Vec::new();
    for (member, is_active) in members.iter().zip(active) {
        if !is_active {
            member_links.push(MemberLinks { links: Vec::new(), test_links: Vec::new() });
            continue;
        }
        let manifest = &member.manifest;
        let mut visiting = Vec::new();
        let links = if manifest.package.kind.is_library() {
            resolver.add_local(&member.root, false, &mut visiting)?
        } else {
            visiting.push(member.root.clone());
            resolver.resolve_dependencies(&member.root, manifest, &manifest.dependencies, &mut visiting)?
        };
        let test_links = resolver.resolve_dependencies(&member.root, manifest, &manifest.dev_dependencies, &mut visiting)?;
        member_links.push(MemberLinks { links, test_links });
    }
    resolver.check_requirements()?;
    Ok(Graph { externals: resolver.externals, local_libs: resolver.local_libs, members: member_links })
}

pub fn check_dependency(root: &Path, manifest: &Manifest, name: &str) -> Result<()> {
    let (_, spec) = manifest
        .find_dependency(name)
        .with_context(|| format!("`{name}` is not a dependency of `{}`", manifest.package.name))?;
    let all_features = BTreeSet::new();
    if matches!(spec.source()?, Source::Workspace) {
        return Ok(());
    }
    let no_workspace = BTreeMap::new();
    let mut resolver = Resolver::new(&all_features, &no_workspace);
    let mut visiting = vec![canonical(root)?];
    resolver.resolve_one(root, name, spec, &mut visiting)?;
    Ok(())
}

pub fn check_layering(rules: &[ForbidRule], graph: &Graph, members: &[Member], active: &[bool]) -> Result<()> {
    if rules.is_empty() {
        return Ok(());
    }
    let mut edges: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for lib in &graph.local_libs {
        edges.insert(&lib.manifest.package.name, lib.links.iter().filter(|link| link.local).map(|link| link.target.as_str()).collect());
    }
    for ((member, links), is_active) in members.iter().zip(&graph.members).zip(active) {
        if *is_active && !member.manifest.package.kind.is_library() {
            edges.insert(member.name(), links.links.iter().filter(|link| link.local).map(|link| link.target.as_str()).collect());
        }
    }
    for rule in rules {
        let mut path = vec![rule.project.as_str()];
        if find_path(&edges, &rule.dependency, &mut path) {
            let reason = rule.reason.as_deref().map(|reason| format!(", {reason}")).unwrap_or_default();
            bail!("`{}` must not depend on `{}`, but it does through {}{reason}", rule.project, rule.dependency, path.join(" -> "));
        }
    }
    Ok(())
}

fn find_path<'a>(edges: &BTreeMap<&'a str, Vec<&'a str>>, wanted: &str, path: &mut Vec<&'a str>) -> bool {
    let current = *path.last().unwrap_or(&"");
    for next in edges.get(current).into_iter().flatten() {
        if path.contains(next) {
            continue;
        }
        path.push(next);
        if *next == wanted || find_path(edges, wanted, path) {
            return true;
        }
        path.pop();
    }
    false
}

struct Resolver<'a> {
    externals: Vec<ExternalDep>,
    local_libs: Vec<LocalLib>,
    requirements: Vec<Requirement>,
    features: &'a BTreeSet<String>,
    workspace: &'a BTreeMap<String, PathBuf>,
}

struct Requirement {
    library: &'static str,
    component: &'static str,
    needed: &'static str,
}

const BUILD_SCRIPT_FOLDER: &str = "kiln-cmake";

fn registry_checkout(entry: &registry::RegistryEntry, version: &str, tag_suffix: &str) -> Result<PathBuf> {
    let tag = format!("{}{version}{tag_suffix}", entry.tag_prefix);
    let checkout = fetch::ensure_source(entry.name, entry.git, &GitRef::Tag(tag), &format!("{} {version}{tag_suffix}", entry.name))?;
    let source_dir = match entry.subdir {
        Some(subdir) => checkout.join(subdir),
        None => checkout,
    };
    let Some(script) = entry.build_script else {
        return Ok(source_dir);
    };
    let script_dir = source_dir.join(BUILD_SCRIPT_FOLDER);
    let script_path = script_dir.join("CMakeLists.txt");
    if fs::read_to_string(&script_path).ok().as_deref() != Some(script) {
        fs::create_dir_all(&script_dir).with_context(|| format!("could not create {}", script_dir.display()))?;
        fs::write(&script_path, script).with_context(|| format!("could not write {}", script_path.display()))?;
    }
    Ok(script_dir)
}

fn chosen_components(entry: &registry::RegistryEntry, names: &[String]) -> Result<Vec<&'static registry::Component>> {
    names
        .iter()
        .map(|name| {
            entry.component(name).with_context(|| match entry.components {
                [] => format!("`{}` has no components", entry.name),
                _ => format!("`{}` has no component `{name}`, choose from {}", entry.name, entry.component_names().join(", ")),
            })
        })
        .collect()
}

fn targets_or_name(spec: &DependencySpec, name: &str) -> Vec<String> {
    if spec.targets().is_empty() {
        vec![name.to_owned()]
    } else {
        spec.targets().to_vec()
    }
}

impl<'a> Resolver<'a> {
    fn new(features: &'a BTreeSet<String>, workspace: &'a BTreeMap<String, PathBuf>) -> Self {
        Resolver { externals: Vec::new(), local_libs: Vec::new(), requirements: Vec::new(), features, workspace }
    }

    fn check_requirements(&self) -> Result<()> {
        for requirement in &self.requirements {
            if !self.externals.iter().any(|external| external.name == requirement.needed) {
                let Requirement { library, component, needed } = requirement;
                bail!("the `{component}` component of `{library}` needs `{needed}` in the build, add it with `kiln add {needed}`");
            }
        }
        Ok(())
    }

    fn resolve_dependencies(
        &mut self,
        base: &Path,
        manifest: &Manifest,
        dependencies: &BTreeMap<String, DependencySpec>,
        visiting: &mut Vec<PathBuf>,
    ) -> Result<Vec<Link>> {
        let mut links = Vec::new();
        for (name, spec) in dependencies {
            if !spec.is_active(self.features) {
                continue;
            }
            let found = self
                .resolve_one(base, name, spec, visiting)
                .with_context(|| format!("dependency `{name}` of `{}`", manifest.package.name))?;
            links.extend(found.into_iter().map(|mut link| {
                link.private = spec.is_private();
                link
            }));
        }
        Ok(links)
    }

    fn resolve_one(&mut self, base: &Path, name: &str, spec: &DependencySpec, visiting: &mut Vec<PathBuf>) -> Result<Vec<Link>> {
        let source = spec.source()?;
        if !spec.components().is_empty() && !matches!(source, Source::Registry { .. }) {
            bail!("`components` only work with kiln's built-in libraries, use `options` to configure other CMake projects");
        }
        match source {
            Source::Registry { version } => {
                let entry = registry::find(name).with_context(|| {
                    format!("`{name}` is not one of kiln's built-in libraries (see `kiln list`), add it with `kiln add {name} --git <url>`")
                })?;
                let components = chosen_components(entry, spec.components())?;
                let mut links = Vec::new();
                let mut extra_sources: Vec<(&str, PathBuf)> = Vec::new();
                for companion_name in entry.companions {
                    let companion = registry::find(companion_name)
                        .with_context(|| format!("`{}` needs `{companion_name}`, which is missing from kiln's list", entry.name))?;
                    let source_dir = registry_checkout(companion, version, "")?;
                    extra_sources.push((companion.name, source_dir.clone()));
                    let targets = companion.targets.iter().map(|target| target.to_string()).collect();
                    let options = companion.options.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect();
                    links.extend(self.add_external(ExternalDep { name: companion.name.to_owned(), source_dir, targets, options })?);
                }
                for component in &components {
                    for pinned in component.sources {
                        let reference = GitRef::Rev(pinned.rev.to_owned());
                        let display = format!("{} for {} {}", pinned.name, entry.name, component.name);
                        extra_sources.push((pinned.name, fetch::ensure_source(pinned.name, pinned.git, &reference, &display)?));
                    }
                    self.requirements.extend(component.requires.iter().map(|needed| Requirement { library: entry.name, component: component.name, needed }));
                }
                let tag_suffix = components.iter().map(|component| component.tag_suffix).find(|suffix| !suffix.is_empty()).unwrap_or("");
                let source_dir = registry_checkout(entry, version, tag_suffix)?;
                let targets = if spec.targets().is_empty() {
                    entry.targets.iter().map(|target| target.to_string()).collect()
                } else {
                    spec.targets().to_vec()
                };
                let fill = |value: &str| -> String {
                    extra_sources.iter().fold(value.to_owned(), |text, (source, dir)| {
                        text.replace(&format!("{{source:{source}}}"), &dir.to_string_lossy().replace('\\', "/"))
                    })
                };
                let preset = entry.options.iter().chain(components.iter().flat_map(|component| component.options));
                let mut options: Vec<(String, String)> = preset.map(|(key, value)| (key.to_string(), fill(value))).collect();
                options.extend(spec.options());
                links.extend(self.add_external(ExternalDep { name: name.to_owned(), source_dir, targets, options })?);
                Ok(links)
            }
            Source::Git { url, reference, subdir } => {
                let display = match &reference {
                    GitRef::DefaultBranch => name.to_owned(),
                    GitRef::Tag(label) | GitRef::Branch(label) | GitRef::Rev(label) => format!("{name} {label}"),
                };
                let checkout = fetch::ensure_source(name, url, &reference, &display)?;
                let source_dir = match subdir {
                    Some(subdir) => checkout.join(subdir),
                    None => checkout,
                };
                self.add_external(ExternalDep {
                    name: name.to_owned(),
                    source_dir,
                    targets: targets_or_name(spec, name),
                    options: spec.options(),
                })
            }
            Source::Workspace => {
                let Some(root) = self.workspace.get(name).cloned() else {
                    let known: Vec<&str> = self.workspace.keys().map(String::as_str).collect();
                    bail!("`{name}` uses `workspace = true`, but no project in the workspace is named that ({})", known.join(", "));
                };
                self.add_local(&root, true, visiting)
            }
            Source::Path { path } => {
                let dir = canonical(&base.join(path))?;
                if dir.join(MANIFEST_NAME).is_file() {
                    self.add_local(&dir, true, visiting)
                } else if dir.join("CMakeLists.txt").is_file() {
                    self.add_external(ExternalDep {
                        name: name.to_owned(),
                        source_dir: dir,
                        targets: targets_or_name(spec, name),
                        options: spec.options(),
                    })
                } else {
                    bail!("{} has neither a {MANIFEST_NAME} nor a CMakeLists.txt", dir.display());
                }
            }
        }
    }

    fn add_local(&mut self, dir: &Path, as_dependency: bool, visiting: &mut Vec<PathBuf>) -> Result<Vec<Link>> {
        if let Some(existing) = self.local_libs.iter().find(|lib| lib.root == dir) {
            return Ok(vec![Link { target: existing.manifest.package.name.clone(), private: false, local: true }]);
        }
        if visiting.iter().any(|seen| seen == dir) {
            bail!("{} depends on itself through a chain of path dependencies", dir.display());
        }
        let mut manifest = manifest::load(dir)?;
        manifest.build.apply_features(self.features);
        if !manifest.package.kind.is_library() {
            bail!("{} is not a library, set kind = \"lib\" or kind = \"shared\" in its {MANIFEST_NAME}", dir.display());
        }
        let missing = missing_features(&manifest, self.features);
        if as_dependency && !missing.is_empty() {
            bail!(
                "`{}` needs the feature {} turned on, turn it on or add feature = \"{}\" to the dependency so it is skipped without it",
                manifest.package.name,
                missing.join(", "),
                missing[0]
            );
        }
        visiting.push(dir.to_path_buf());
        let links = self.resolve_dependencies(dir, &manifest, &manifest.dependencies, visiting)?;
        visiting.pop();
        let name = manifest.package.name.clone();
        self.local_libs.push(LocalLib { root: dir.to_path_buf(), manifest, links });
        Ok(vec![Link { target: name, private: false, local: true }])
    }

    fn add_external(&mut self, dep: ExternalDep) -> Result<Vec<Link>> {
        let links = |targets: &[String]| -> Vec<Link> {
            targets.iter().map(|target| Link { target: target.clone(), private: false, local: false }).collect()
        };
        let Some(existing) = self.externals.iter_mut().find(|existing| existing.name == dep.name) else {
            let found = links(&dep.targets);
            self.externals.push(dep);
            return Ok(found);
        };
        if existing.source_dir != dep.source_dir {
            bail!(
                "`{}` is required from two different sources ({} and {}), make every project ask for the same version and components",
                dep.name,
                existing.source_dir.display(),
                dep.source_dir.display()
            );
        }
        for (key, value) in dep.options {
            match existing.options.iter().find(|(existing_key, _)| *existing_key == key) {
                Some((_, existing_value)) if *existing_value != value => {
                    bail!("`{}` gets {key} = {existing_value} from one project and {key} = {value} from another", dep.name)
                }
                Some(_) => {}
                None => existing.options.push((key, value)),
            }
        }
        Ok(links(&existing.targets))
    }
}
