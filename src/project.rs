use crate::manifest::{self, AnyManifest, FeatureDef, ForbidRule, Kind, Manifest, PostBuildStep, ProfileDef, WorkspaceManifest, MANIFEST_NAME};
use crate::resolve::canonical;
use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub struct Member {
    pub root: PathBuf,
    pub manifest: Manifest,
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
        let profiles = manifest.profile.clone();
        let features = manifest.features.clone();
        let output_dir = manifest.output.dir.clone();
        Project {
            root: root.clone(),
            is_workspace: false,
            members: vec![Member { root, manifest }],
            current: Some(0),
            compiler,
            profiles,
            features,
            forbid: Vec::new(),
            output_dir,
            post_build: Vec::new(),
            default_run: None,
        }
    }

    fn workspace(dir: &Path, workspace: WorkspaceManifest) -> Result<Self> {
        let root = canonical(dir)?;
        let mut members: Vec<Member> = Vec::new();
        for entry in &workspace.workspace.members {
            let context = || format!("workspace member `{entry}`");
            let member_root = canonical(&root.join(entry)).with_context(context)?;
            let manifest = manifest::load(&member_root).with_context(context)?;
            if members.iter().any(|member| member.name() == manifest.package.name) {
                bail!("two workspace members are named `{}`, every member needs its own name", manifest.package.name);
            }
            members.push(Member { root: member_root, manifest });
        }
        if members.is_empty() {
            bail!("the workspace in {} has no members yet, create one there with `kiln new <name>`", root.display());
        }
        Ok(Project {
            root,
            is_workspace: true,
            members,
            current: None,
            compiler: workspace.build.compiler,
            profiles: workspace.profile,
            features: workspace.features,
            forbid: workspace.workspace.forbid,
            output_dir: workspace.output.dir,
            post_build: workspace.post_build,
            default_run: workspace.workspace.default_run,
        })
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
            None => (0..self.members.len()).collect(),
        })
    }


    pub fn current_member(&self) -> Result<&Member> {
        match self.current {
            Some(index) => Ok(&self.members[index]),
            None => bail!("this is the workspace folder, run the command inside one of its members ({})", self.member_names()),
        }
    }

    pub fn runnable(&self, package: Option<&str>) -> Result<usize> {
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
        let programs: Vec<usize> = (0..self.members.len()).filter(|index| is_program(*index)).collect();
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
