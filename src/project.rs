use crate::manifest::{self, AnyManifest, FeatureDef, ForbidRule, Kind, Manifest, PostBuildStep, ProfileDef, WorkspaceManifest, MANIFEST_NAME};
use crate::resolve::canonical;
use crate::sources;
use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct Member {
    pub root: PathBuf,
    pub manifest: Manifest,
    pub inherited: bool,
}

impl Member {
    pub fn name(&self) -> &str {
        &self.manifest.package.name
    }
}

#[derive(Clone)]
pub struct Project {
    pub root: PathBuf,
    pub is_workspace: bool,
    pub members: Vec<Member>,
    pub current: Option<usize>,
    pub compiler: Option<String>,
    pub profiles: BTreeMap<String, ProfileDef>,
    pub features: BTreeMap<String, FeatureDef>,
    pub forbid: Vec<ForbidRule>,
    pub output_dir: Option<String>,
    pub post_build: Vec<PostBuildStep>,
    pub base_root: Option<PathBuf>,
    pub base_output_dir: Option<String>,
    pub runner: Vec<String>,
    pub freestanding: bool,
    default_run: Option<String>,
}

impl Project {
    pub fn locate(cwd: &Path) -> Result<Self> {
        let mut package: Option<(PathBuf, Manifest)> = None;
        for dir in cwd.ancestors() {
            if !dir.join(MANIFEST_NAME).is_file() {
                continue;
            }
            match manifest::load_any(dir)? {
                AnyManifest::Workspace(workspace) => {
                    let mut project = Self::workspace(dir, workspace)?;
                    let Some((root, manifest)) = package else {
                        return Ok(project);
                    };
                    let root = canonical(&root)?;
                    return match project.members.iter().position(|member| member.root == root) {
                        Some(index) => {
                            project.current = Some(index);
                            Ok(project)
                        }
                        None => Ok(Self::single(root, manifest)),
                    };
                }
                AnyManifest::Package(manifest) => {
                    if package.is_none() {
                        package = Some((dir.to_path_buf(), manifest));
                    }
                }
            }
        }
        match package {
            Some((root, manifest)) => Ok(Self::single(canonical(&root)?, manifest)),
            None => bail!("could not find {MANIFEST_NAME} here or in any parent folder, run `kiln new` or `kiln init` first"),
        }
    }

    fn single(root: PathBuf, manifest: Manifest) -> Self {
        let compiler = manifest.build.compiler.clone();
        let freestanding = manifest.build.freestanding.unwrap_or(false);
        let profiles = manifest.profile.clone();
        let features = manifest.features.clone();
        let output_dir = manifest.output.dir.clone();
        Project {
            root: root.clone(),
            is_workspace: false,
            members: vec![Member { root, manifest, inherited: false }],
            current: Some(0),
            compiler,
            profiles,
            features,
            forbid: Vec::new(),
            output_dir,
            post_build: Vec::new(),
            base_root: None,
            base_output_dir: None,
            runner: Vec::new(),
            freestanding,
            default_run: None,
        }
    }

    fn workspace(dir: &Path, workspace: WorkspaceManifest) -> Result<Self> {
        let root = canonical(dir)?;
        let mut members: Vec<Member> = Vec::new();
        let mut profiles = BTreeMap::new();
        let mut features = BTreeMap::new();
        let mut forbid = Vec::new();
        let mut compiler = None;
        let mut freestanding = None;
        let mut base_root = None;
        let mut base_output_dir = None;
        if let Some(extends) = &workspace.workspace.extends {
            let base_dir = canonical(&root.join(extends)).with_context(|| format!("`extends = \"{extends}\"`"))?;
            let AnyManifest::Workspace(base_manifest) = manifest::load_any(&base_dir)? else {
                bail!("`extends = \"{extends}\"` must name a workspace folder, {} holds a single project", base_dir.display());
            };
            if base_manifest.workspace.extends.is_some() {
                bail!("{} extends another workspace itself, kiln supports one level of `extends`", base_dir.display());
            }
            let base = Self::workspace(&base_dir, base_manifest)?;
            members.extend(base.members.into_iter().map(|member| Member { inherited: true, ..member }));
            profiles = base.profiles;
            features = base.features;
            forbid = base.forbid;
            compiler = base.compiler;
            freestanding = Some(base.freestanding);
            base_output_dir = base.output_dir;
            base_root = Some(base.root);
        }
        for entry in &workspace.workspace.members {
            for member_root in expand_member(&root, entry)? {
                let manifest = manifest::load(&member_root).with_context(|| format!("workspace member `{entry}`"))?;
                if let Some(existing) = members.iter().find(|member| member.name() == manifest.package.name) {
                    let origin = if existing.inherited { " (one comes from the workspace this extends)" } else { "" };
                    bail!("two workspace members are named `{}`{origin}, every member needs its own name", manifest.package.name);
                }
                members.push(Member { root: member_root, manifest, inherited: false });
            }
        }
        profiles.extend(workspace.profile);
        features.extend(workspace.features);
        let runner = workspace.workspace.runner();
        forbid.extend(workspace.workspace.forbid);
        Ok(Project {
            root,
            is_workspace: true,
            members,
            current: None,
            compiler: workspace.build.compiler.or(compiler),
            profiles,
            features,
            forbid,
            output_dir: workspace.output.dir,
            post_build: workspace.post_build,
            base_root,
            base_output_dir,
            runner,
            freestanding: workspace.build.freestanding.or(freestanding).unwrap_or(false),
            default_run: workspace.workspace.default_run,
        })
    }

    pub fn require_members(&self) -> Result<()> {
        if self.own_members().next().is_none() {
            bail!("the workspace in {} has no members yet, create one there with `kiln new <name>`", self.root.display());
        }
        Ok(())
    }

    pub fn build_root(&self) -> &Path {
        self.base_root.as_deref().unwrap_or(&self.root)
    }

    pub fn own_members(&self) -> impl Iterator<Item = (usize, &Member)> {
        self.members.iter().enumerate().filter(|(_, member)| !member.inherited)
    }

    pub fn check_feature_names(&self, manifest: &Manifest) -> Result<()> {
        for name in manifest.build.feature_names() {
            if !self.features.contains_key(name) {
                let known: Vec<&str> = self.features.keys().map(String::as_str).collect();
                bail!(
                    "[build.when] or [build.without] in `{}` names the feature `{name}`, which is not in [features] ({})",
                    manifest.package.name,
                    if known.is_empty() { "none are defined".to_owned() } else { known.join(", ") }
                );
            }
        }
        Ok(())
    }

    pub fn configured(&self, features: &BTreeSet<String>) -> Result<Project> {
        let mut project = self.clone();
        for member in &mut project.members {
            self.check_feature_names(&member.manifest)?;
            member.manifest.build.apply_features(features);
        }
        Ok(project)
    }

    fn member_names(&self) -> String {
        self.members.iter().map(Member::name).collect::<Vec<_>>().join(", ")
    }

    pub fn find_member(&self, name: &str) -> Result<usize> {
        self.members
            .iter()
            .position(|member| member.name() == name)
            .with_context(|| format!("there is no project named `{name}` here, the projects are {}", self.member_names()))
    }

    pub fn selection(&self, package: Option<&str>) -> Result<Vec<usize>> {
        if let Some(name) = package {
            return Ok(vec![self.find_member(name)?]);
        }
        Ok(match self.current {
            Some(index) => vec![index],
            None => self.own_members().map(|(index, _)| index).collect(),
        })
    }


    pub fn current_member(&self) -> Result<&Member> {
        match self.current {
            Some(index) => Ok(&self.members[index]),
            None => bail!("this is the workspace folder, run the command inside one of its members ({})", self.member_names()),
        }
    }

    pub fn runnable(&self, package: Option<&str>) -> Result<usize> {
        self.require_members()?;
        let is_program = |index: usize| self.members[index].manifest.package.kind == Kind::Bin;
        if let Some(name) = package {
            let index = self.find_member(name)?;
            if !is_program(index) {
                bail!("`{name}` is a library, there is nothing to run");
            }
            return Ok(index);
        }
        if let Some(index) = self.current {
            if is_program(index) {
                return Ok(index);
            }
            if !self.is_workspace {
                bail!("`{}` is a library, there is nothing to run (use `kiln build`)", self.members[index].name());
            }
        }
        if let Some(name) = &self.default_run {
            return self.runnable(Some(name));
        }
        let programs: Vec<usize> = self.own_members().map(|(index, _)| index).filter(|index| is_program(*index)).collect();
        match programs.as_slice() {
            [only] => Ok(*only),
            [] => bail!("no project in this workspace is a program, so there is nothing to run"),
            _ => {
                let names: Vec<&str> = programs.iter().map(|index| self.members[*index].name()).collect();
                bail!(
                    "this workspace has several programs ({}), pick one with `kiln run -p <name>` or set default-run under [workspace]",
                    names.join(", ")
                )
            }
        }
    }
}

fn expand_member(root: &Path, entry: &str) -> Result<Vec<PathBuf>> {
    if !entry.contains(['*', '?', '[']) {
        return Ok(vec![canonical(&root.join(entry)).with_context(|| format!("workspace member `{entry}`"))?]);
    }
    let mut found: Vec<PathBuf> = sources::files_under(root)
        .into_iter()
        .filter(|file| file.file_name().is_some_and(|name| name == MANIFEST_NAME))
        .filter_map(|file| file.parent().map(Path::to_path_buf))
        .filter(|dir| dir != root && sources::glob_match(entry, &sources::relative(root, dir)))
        .collect();
    found.sort();
    if found.is_empty() {
        bail!("the workspace member pattern `{entry}` matches no folder with a {MANIFEST_NAME}");
    }
    Ok(found)
}
