use crate::registry::RegistryEntry;
use crate::ui;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const FETCHED_MARKER: &str = ".kiln-fetched";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitRef {
    Tag(String),
    Branch(String),
    Rev(String),
    DefaultBranch,
}

impl GitRef {
    fn label(&self) -> &str {
        match self {
            GitRef::Tag(name) | GitRef::Branch(name) | GitRef::Rev(name) => name,
            GitRef::DefaultBranch => "head",
        }
    }
}

pub fn kiln_home() -> Result<PathBuf> {
    if let Some(home) = std::env::var_os("KILN_HOME") {
        return Ok(PathBuf::from(home));
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .context("could not find your home folder, set KILN_HOME to choose where kiln keeps downloads")?;
    Ok(PathBuf::from(home).join(".kiln"))
}

pub fn parse_version(text: &str) -> Option<Vec<u64>> {
    let parts: Option<Vec<u64>> = text.split('.').map(|part| part.parse().ok()).collect();
    parts.filter(|parts| !parts.is_empty() && parts.len() <= 4)
}

pub fn remote_tags(url: &str) -> Result<Vec<String>> {
    let output = Command::new("git")
        .args(["ls-remote", "--tags", "--refs", url])
        .output()
        .context("failed to run git, is it installed and on PATH?")?;
    if !output.status.success() {
        bail!("could not list releases of {url}\n{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split("refs/tags/").nth(1))
        .map(str::to_owned)
        .collect())
}

pub fn versions_from_tags(tags: &[String], prefix: &str, major: Option<u64>) -> Vec<(Vec<u64>, String)> {
    let mut versions: Vec<(Vec<u64>, String)> = tags
        .iter()
        .filter_map(|tag| {
            let text = tag.strip_prefix(prefix)?;
            let parsed = parse_version(text)?;
            if major.is_some_and(|wanted| parsed[0] != wanted) {
                return None;
            }
            Some((parsed, text.to_owned()))
        })
        .collect();
    versions.sort();
    versions.dedup();
    versions
}

pub fn registry_versions(entry: &RegistryEntry) -> Result<Vec<String>> {
    let tags = remote_tags(entry.git)?;
    let versions = versions_from_tags(&tags, entry.tag_prefix, entry.major);
    if versions.is_empty() {
        bail!("found no releases of {} at {}", entry.name, entry.git);
    }
    Ok(versions.into_iter().map(|(_, text)| text).collect())
}

pub fn pick_version<'a>(versions: &'a [String], requested: Option<&str>) -> Option<&'a String> {
    match requested {
        None => versions.last(),
        Some(wanted) => versions
            .iter()
            .rev()
            .find(|version| *version == wanted || version.starts_with(&format!("{wanted}."))),
    }
}

fn short_hash(text: &str) -> u32 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (hash ^ (hash >> 32)) as u32
}

fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' })
        .collect()
}

fn run_git(args: &[&str], dir: Option<&Path>) -> Result<()> {
    let mut command = Command::new("git");
    if let Some(dir) = dir {
        command.arg("-C").arg(dir);
    }
    let output = command.args(args).output().context("failed to run git, is it installed and on PATH?")?;
    if !output.status.success() {
        bail!("git {} failed\n{}", args.join(" "), String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(())
}

fn clone_into(url: &str, reference: &GitRef, dir: &Path) -> Result<()> {
    let dir_text = dir.to_string_lossy();
    let quiet_clone = ["-c", "advice.detachedHead=false", "clone", "--quiet"];
    match reference {
        GitRef::Tag(name) | GitRef::Branch(name) => {
            let mut args = quiet_clone.to_vec();
            args.extend(["--depth", "1", "--recurse-submodules", "--shallow-submodules", "--branch", name, url, &dir_text]);
            run_git(&args, None)
        }
        GitRef::DefaultBranch => {
            let mut args = quiet_clone.to_vec();
            args.extend(["--depth", "1", "--recurse-submodules", "--shallow-submodules", url, &dir_text]);
            run_git(&args, None)
        }
        GitRef::Rev(rev) => {
            let mut args = quiet_clone.to_vec();
            args.extend(["--filter=blob:none", "--no-checkout", url, &dir_text]);
            run_git(&args, None)?;
            run_git(&["-c", "advice.detachedHead=false", "checkout", "--quiet", rev], Some(dir))?;
            run_git(&["submodule", "update", "--init", "--recursive", "--depth", "1"], Some(dir))
        }
    }
}

pub fn ensure_source(name: &str, url: &str, reference: &GitRef, display: &str) -> Result<PathBuf> {
    let folder = format!("{}-{}-{:08x}", sanitize(name), sanitize(reference.label()), short_hash(url));
    let src_root = kiln_home()?.join("src");
    let dir = src_root.join(&folder);
    if dir.join(FETCHED_MARKER).exists() {
        return Ok(dir);
    }

    fs::create_dir_all(&src_root).with_context(|| format!("could not create {}", src_root.display()))?;
    if dir.exists() {
        fs::remove_dir_all(&dir).with_context(|| format!("could not clear the unfinished download in {}", dir.display()))?;
    }
    let staging = src_root.join(format!("{folder}.partial-{}", std::process::id()));
    ui::status("Fetching", display);
    let fetched = clone_into(url, reference, &staging)
        .and_then(|()| fs::write(staging.join(FETCHED_MARKER), "").map_err(Into::into))
        .and_then(|()| fs::rename(&staging, &dir).map_err(Into::into));
    if let Err(error) = fetched {
        let _ = fs::remove_dir_all(&staging);
        return Err(error).with_context(|| format!("could not download {display} from {url}"));
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(list: &[&str]) -> Vec<String> {
        list.iter().map(|tag| tag.to_string()).collect()
    }

    #[test]
    fn picks_newest_numeric_tag_with_prefix() {
        let all = tags(&["v1.2.0", "v1.10.0", "v1.9.3", "v2.0.0-rc1", "nightly"]);
        let versions = versions_from_tags(&all, "v", None);
        assert_eq!(versions.last().unwrap().1, "1.10.0");
    }

    #[test]
    fn ignores_tags_without_the_prefix() {
        let all = tags(&["12.1.0", "v0.11.0", "11.2.0"]);
        let names: Vec<_> = versions_from_tags(&all, "", None).into_iter().map(|(_, text)| text).collect();
        assert_eq!(names, ["11.2.0", "12.1.0"]);
    }

    #[test]
    fn respects_major_version_limit() {
        let all = tags(&["release-2.32.10", "release-3.4.2", "release-3.10.0", "prerelease-3.11.1"]);
        let versions = versions_from_tags(&all, "release-", Some(3));
        assert_eq!(versions.last().unwrap().1, "3.10.0");
        assert!(versions.iter().all(|(parsed, _)| parsed[0] == 3));
    }

    #[test]
    fn partial_version_selects_newest_match() {
        let versions = tags(&["5.0", "5.5", "6.0", "6.2"]);
        assert_eq!(pick_version(&versions, Some("5")).unwrap(), "5.5");
        assert_eq!(pick_version(&versions, Some("6.0")).unwrap(), "6.0");
        assert_eq!(pick_version(&versions, None).unwrap(), "6.2");
        assert!(pick_version(&versions, Some("7")).is_none());
    }
}
