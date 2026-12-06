use crate::codegen::fingerprint;
use crate::manifest::PostBuildStep;
use crate::ui;
use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const ARTIFACTS_FILE: &str = "kiln-artifacts.txt";

pub struct PostJob<'a> {
    pub owner: Option<&'a str>,
    pub root: &'a Path,
    pub index: usize,
    pub step: &'a PostBuildStep,
}

impl PostJob<'_> {
    fn label(&self) -> String {
        self.step.name.clone().unwrap_or_else(|| self.index.to_string())
    }

    fn owner_label(&self) -> &str {
        self.owner.unwrap_or("workspace")
    }
}

pub struct PostContext<'a> {
    pub binary_dir: &'a Path,
    pub output_dir: &'a Path,
    pub profile: &'a str,
    pub suffix: &'a str,
    pub artifacts: &'a BTreeMap<String, PathBuf>,
}

pub fn read_artifacts(binary_dir: &Path) -> BTreeMap<String, PathBuf> {
    let Ok(text) = fs::read_to_string(binary_dir.join(ARTIFACTS_FILE)) else {
        return BTreeMap::new();
    };
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, path)| (name.trim().to_owned(), PathBuf::from(path.trim())))
        .collect()
}

fn forward(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn expand(argument: &str, job: &PostJob<'_>, context: &PostContext<'_>) -> Result<String> {
    expand_for(argument, job.owner, job.root, context)
}

pub fn expand_workspace(argument: &str, root: &Path, context: &PostContext<'_>) -> Result<String> {
    expand_for(argument, None, root, context)
}

pub fn command_path(root: &Path, command: &str) -> PathBuf {
    let local = root.join(command);
    if local.is_file() {
        local
    } else {
        PathBuf::from(command)
    }
}

fn expand_for(argument: &str, owner: Option<&str>, root: &Path, context: &PostContext<'_>) -> Result<String> {
    let mut text = argument
        .replace("{output_dir}", &forward(context.output_dir))
        .replace("{root}", &forward(root))
        .replace("{name}", owner.unwrap_or("workspace"))
        .replace("{profile}", context.profile)
        .replace("{suffix}", context.suffix);
    if text.contains("{output}") {
        let Some(owner) = owner else {
            bail!("{{output}} only works in a project's [[post-build]], use {{artifact:<project>}} in the workspace's");
        };
        let artifact = context.artifacts.get(owner).with_context(|| format!("`{owner}` produces no file for {{output}}"))?;
        text = text.replace("{output}", &forward(artifact));
    }
    while let Some(start) = text.find("{artifact:") {
        let end = text[start..].find('}').map(|offset| start + offset).with_context(|| format!("unclosed {{artifact:...}} in `{argument}`"))?;
        let name = &text[start + "{artifact:".len()..end];
        let artifact = context.artifacts.get(name).with_context(|| {
            let known: Vec<&str> = context.artifacts.keys().map(String::as_str).collect();
            format!("there is no built file for `{name}` in {{artifact:{name}}}, the projects with files are {}", known.join(", "))
        })?;
        text = format!("{}{}{}", &text[..start], forward(artifact), &text[end + 1..]);
    }
    Ok(text)
}

pub fn run(job: &PostJob<'_>, tool: &Path, context: &PostContext<'_>) -> Result<()> {
    if let Some(owner) = job.owner {
        if !context.artifacts.get(owner).is_some_and(|artifact| artifact.is_file()) {
            return Ok(());
        }
    }
    let arguments: Vec<String> = job.step.args.iter().map(|argument| expand(argument, job, context)).collect::<Result<_>>()?;
    let mut watched: Vec<PathBuf> = match job.owner {
        Some(owner) => context.artifacts.get(owner).cloned().into_iter().collect(),
        None => context.artifacts.values().cloned().collect(),
    };
    if tool.is_file() {
        watched.push(tool.to_path_buf());
    }
    let mut parts = vec![forward(tool)];
    parts.extend(arguments.iter().cloned());
    let stamp = fingerprint(&parts, &watched);
    let stamp_path = context.binary_dir.join("post-build").join(job.owner_label()).join(format!("{}.stamp", job.label()));
    if fs::read_to_string(&stamp_path).is_ok_and(|existing| existing == stamp) {
        return Ok(());
    }

    let tool_name = tool.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    ui::status("Post-build", &format!("{} ({tool_name})", job.owner_label()));
    let status = Command::new(tool)
        .args(&arguments)
        .current_dir(job.root)
        .status()
        .with_context(|| format!("could not start {}", tool.display()))?;
    if !status.success() {
        bail!("the [[post-build]] step `{}` of `{}` failed", job.label(), job.owner_label());
    }
    if let Some(parent) = stamp_path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("could not create {}", parent.display()))?;
    }
    fs::write(&stamp_path, stamp).with_context(|| format!("could not write {}", stamp_path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_placeholders() {
        let step = PostBuildStep { name: None, tool: None, command: Some("x".to_owned()), args: Vec::new(), platform: None };
        let artifacts: BTreeMap<String, PathBuf> =
            [("app".to_owned(), PathBuf::from("C:/out/app.exe")), ("core".to_owned(), PathBuf::from("C:/out/core.dll"))].into();
        let context = PostContext {
            binary_dir: Path::new("C:/build"),
            output_dir: Path::new("C:/out"),
            profile: "release",
            suffix: "-Release",
            artifacts: &artifacts,
        };
        let project_job = PostJob { owner: Some("app"), root: Path::new("C:/src/app"), index: 0, step: &step };
        assert_eq!(expand("{output}", &project_job, &context).unwrap(), "C:/out/app.exe");
        assert_eq!(expand("{name}{suffix} in {output_dir}", &project_job, &context).unwrap(), "app-Release in C:/out");
        let workspace_job = PostJob { owner: None, root: Path::new("C:/src"), index: 0, step: &step };
        assert_eq!(expand("--lib={artifact:core} --app={artifact:app}", &workspace_job, &context).unwrap(), "--lib=C:/out/core.dll --app=C:/out/app.exe");
        assert!(expand("{output}", &workspace_job, &context).is_err());
        assert!(expand("{artifact:missing}", &workspace_job, &context).is_err());
    }
}
