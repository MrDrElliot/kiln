use crate::fetch::{self, GitRef};
use crate::manifest::{self, DependencySpec, Kind, Manifest, Source, MANIFEST_NAME};
use crate::project::Member;
use crate::registry;
use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub struct ExternalDep {
    pub name: String,
    pub source_dir: PathBuf,
    pub targets: Vec<String>,
    pub options: Vec<(String, String)>,
}

pub struct LocalLib {
    pub root: PathBuf,
    pub manifest: Manifest,
    pub links: Vec<String>,
}

pub struct MemberLinks {
    pub links: Vec<String>,
    pub test_links: Vec<String>,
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

pub fn resolve(members: &[Member]) -> Result<Graph> {
    let mut resolver = Resolver { externals: Vec::new(), local_libs: Vec::new() };
    let mut member_links = Vec::new();
    for member in members {
        let manifest = &member.manifest;
        let mut visiting = Vec::new();
        let links = match manifest.package.kind {
            Kind::Lib => resolver.add_local(&member.root, &mut visiting)?,
            Kind::Bin => {
                visiting.push(member.root.clone());
                resolver.resolve_dependencies(&member.root, manifest, &manifest.dependencies, &mut visiting)?
            }
        };
        let test_links = resolver.resolve_dependencies(&member.root, manifest, &manifest.dev_dependencies, &mut visiting)?;
        member_links.push(MemberLinks { links, test_links });
    }
    Ok(Graph { externals: resolver.externals, local_libs: resolver.local_libs, members: member_links })
}

pub fn check_dependency(root: &Path, manifest: &Manifest, name: &str) -> Result<()> {
    let (_, spec) = manifest
        .find_dependency(name)
        .with_context(|| format!("`{name}` is not a dependency of `{}`", manifest.package.name))?;
    let mut resolver = Resolver { externals: Vec::new(), local_libs: Vec::new() };
    let mut visiting = vec![canonical(root)?];
    resolver.resolve_one(root, name, spec, &mut visiting)?;
    Ok(())
}

struct Resolver {
    externals: Vec<ExternalDep>,
    local_libs: Vec<LocalLib>,
}

fn targets_or_name(spec: &DependencySpec, name: &str) -> Vec<String> {
    if spec.targets().is_empty() {
        vec![name.to_owned()]
    } else {
        spec.targets().to_vec()
    }
}

impl Resolver {
    fn resolve_dependencies(
        &mut self,
        base: &Path,
        manifest: &Manifest,
        dependencies: &BTreeMap<String, DependencySpec>,
        visiting: &mut Vec<PathBuf>,
    ) -> Result<Vec<String>> {
        let mut links = Vec::new();
        for (name, spec) in dependencies {
            let targets = self
                .resolve_one(base, name, spec, visiting)
                .with_context(|| format!("dependency `{name}` of `{}`", manifest.package.name))?;
            links.extend(targets);
        }
        Ok(links)
    }

    fn resolve_one(&mut self, base: &Path, name: &str, spec: &DependencySpec, visiting: &mut Vec<PathBuf>) -> Result<Vec<String>> {
        match spec.source()? {
            Source::Registry { version } => {
                let entry = registry::find(name).with_context(|| {
                    format!("`{name}` is not one of kiln's built-in libraries (see `kiln list`), add it with `kiln add {name} --git <url>`")
                })?;
                let tag = format!("{}{version}", entry.tag_prefix);
                let checkout = fetch::ensure_source(entry.name, entry.git, &GitRef::Tag(tag), &format!("{} {version}", entry.name))?;
                let source_dir = match entry.subdir {
                    Some(subdir) => checkout.join(subdir),
                    None => checkout,
                };
                let targets = if spec.targets().is_empty() {
                    entry.targets.iter().map(|target| target.to_string()).collect()
                } else {
                    spec.targets().to_vec()
                };
                let mut options: Vec<(String, String)> =
                    entry.options.iter().map(|(key, value)| (key.to_string(), value.to_string())).collect();
                options.extend(spec.options());
                self.add_external(ExternalDep { name: name.to_owned(), source_dir, targets, options })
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
            Source::Path { path } => {
                let dir = canonical(&base.join(path))?;
                if dir.join(MANIFEST_NAME).is_file() {
                    self.add_local(&dir, visiting)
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

    fn add_local(&mut self, dir: &Path, visiting: &mut Vec<PathBuf>) -> Result<Vec<String>> {
        if let Some(existing) = self.local_libs.iter().find(|lib| lib.root == dir) {
            return Ok(vec![existing.manifest.package.name.clone()]);
        }
        if visiting.iter().any(|seen| seen == dir) {
            bail!("{} depends on itself through a chain of path dependencies", dir.display());
        }
        let manifest = manifest::load(dir)?;
        if manifest.package.kind != Kind::Lib {
            bail!("{} is not a library, set kind = \"lib\" in its {MANIFEST_NAME}", dir.display());
        }
        visiting.push(dir.to_path_buf());
        let links = self.resolve_dependencies(dir, &manifest, &manifest.dependencies, visiting)?;
        visiting.pop();
        let name = manifest.package.name.clone();
        self.local_libs.push(LocalLib { root: dir.to_path_buf(), manifest, links });
        Ok(vec![name])
    }

    fn add_external(&mut self, dep: ExternalDep) -> Result<Vec<String>> {
        if let Some(existing) = self.externals.iter().find(|existing| existing.name == dep.name) {
            if existing.source_dir != dep.source_dir {
                bail!(
                    "`{}` is required from two different sources ({} and {}), make every project use the same version",
                    dep.name,
                    existing.source_dir.display(),
                    dep.source_dir.display()
                );
            }
            return Ok(existing.targets.clone());
        }
        let targets = dep.targets.clone();
        self.externals.push(dep);
        Ok(targets)
    }
}
