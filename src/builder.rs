use crate::cmake_gen::{self, Generated, Plan, TestLayout};
use crate::codegen::{self, Job};
use crate::manifest::{Kind, Manifest};
use crate::manifest::current_platform;
use crate::msvc;
use crate::postbuild::{self, PostContext, PostJob};
use crate::profile::{self, Profile};
use crate::project::{Member, Project};
use crate::resolve::{self, missing_features, Graph};
use crate::toolchain::{self, Toolchain};
use crate::ui;
use anyhow::{bail, Context, Result};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

const MINGW_RUNTIME_DLLS: &[&str] = &["libstdc++-6.dll", "libgcc_s_seh-1.dll", "libwinpthread-1.dll"];

#[derive(clap::Args, Debug, Clone, Default)]
pub struct BuildOptions {
    #[arg(short, long, conflicts_with = "profile", help = "Build with the release profile")]
    pub release: bool,
    #[arg(long, help = "Profile to build with, such as debug, release or one from [profile.*]")]
    pub profile: Option<String>,
    #[arg(short = 'F', long = "feature", value_delimiter = ',', help = "Turn a feature on (name), off (name=off) or back to its default (name=auto)")]
    pub features: Vec<String>,
    #[arg(long, help = "Compiler or toolchain to use for this build instead of the one in kiln.toml")]
    pub compiler: Option<String>,
    #[arg(short, long, help = "Only this project of the workspace")]
    pub package: Option<String>,
}

impl BuildOptions {
    pub fn profile_name(&self) -> &str {
        match (&self.profile, self.release) {
            (Some(name), _) => name,
            (None, true) => "release",
            (None, false) => "debug",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goal {
    Program,
    Tests,
}

fn require_tool(program: &str, install_hint: &str) -> Result<()> {
    if toolchain::runs(program) {
        Ok(())
    } else {
        bail!("`{program}` was not found on PATH, install it with {install_hint}")
    }
}

fn write_if_changed(path: &Path, contents: &str) -> Result<()> {
    if fs::read_to_string(path).is_ok_and(|existing| existing == contents) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("could not create {}", parent.display()))?;
    }
    fs::write(path, contents).with_context(|| format!("could not write {}", path.display()))
}

fn with_environment<'a>(command: &'a mut Command, environment: &[(String, String)]) -> &'a mut Command {
    command.envs(environment.iter().map(|(key, value)| (key.as_str(), value.as_str())))
}

pub struct BuildOutput {
    pub output_dir: PathBuf,
    pub base_output_dir: PathBuf,
    pub suffix: String,
    pub binary_dir: PathBuf,
    pub profile: String,
    pub executable_suffix: &'static str,
}

impl BuildOutput {
    pub fn expand(&self, argument: &str, root: &Path) -> Result<String> {
        let artifacts = postbuild::read_artifacts(&self.binary_dir);
        let context = PostContext {
            binary_dir: &self.binary_dir,
            output_dir: &self.output_dir,
            profile: &self.profile,
            suffix: &self.suffix,
            artifacts: &artifacts,
        };
        postbuild::expand_workspace(argument, root, &context)
    }

    pub fn executable(&self, member: &Member) -> PathBuf {
        let dir = if member.inherited { &self.base_output_dir } else { &self.output_dir };
        dir.join(format!("{}{}{}", member.name(), self.suffix, self.executable_suffix))
    }

    pub fn test_executable(&self, member: &Member, test: &Path) -> PathBuf {
        self.output_dir.join(format!("{}{}", cmake_gen::test_output_name(member.name(), test), self.executable_suffix))
    }
}

fn sanitize_folder(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

fn expand_output(root: &Path, template: &str, project: &Project, profile: &Profile, options: &BuildOptions) -> PathBuf {
    let compiler = options.compiler.as_deref().or(project.compiler.as_deref()).unwrap_or("default");
    let expanded = template
        .replace("{profile}", &profile.name)
        .replace("{platform}", current_platform())
        .replace("{arch}", std::env::consts::ARCH)
        .replace("{compiler}", &sanitize_folder(compiler));
    let dir: PathBuf = root.join(expanded).components().collect();
    match &options.compiler {
        Some(chosen) if !template.contains("{compiler}") => dir.join(sanitize_folder(chosen)),
        _ => dir,
    }
}

pub fn output_dirs(project: &Project, profile: &Profile, options: &BuildOptions, binary_dir: &Path) -> (PathBuf, PathBuf) {
    let own_template = profile.output_dir.as_ref().or(project.output_dir.as_ref());
    let Some(base_root) = &project.base_root else {
        let dir = own_template.map_or_else(|| binary_dir.to_path_buf(), |template| expand_output(&project.root, template, project, profile, options));
        return (dir.clone(), dir);
    };
    let base = project
        .base_output_dir
        .as_ref()
        .map_or_else(|| binary_dir.to_path_buf(), |template| expand_output(base_root, template, project, profile, options));
    let own = own_template.map_or_else(
        || binary_dir_for(&project.root.join("target"), options, &profile.name),
        |template| expand_output(&project.root, template, project, profile, options),
    );
    (base, own)
}

pub fn build_folder_name(project: &Project, profile: &Profile, active: &std::collections::BTreeSet<String>) -> Result<String> {
    let defaults = profile::resolve_features(&project.features, profile, &[])?.active;
    let mut name = profile.name.clone();
    for feature in active.difference(&defaults) {
        name.push('+');
        name.push_str(&sanitize_folder(feature));
    }
    for feature in defaults.difference(active) {
        name.push('-');
        name.push_str(&sanitize_folder(feature));
    }
    Ok(name)
}

fn copy_into(dirs: &[&Path], copy: impl Fn(&Path) -> Result<()>) -> Result<()> {
    let mut done: Vec<&Path> = Vec::new();
    for dir in dirs {
        if !done.contains(dir) {
            copy(dir)?;
            done.push(dir);
        }
    }
    Ok(())
}

fn check_member(member: &Member, layout: &TestLayout) -> Result<()> {
    if let Some(pch) = &member.manifest.build.pch {
        if !member.root.join(pch).is_file() {
            bail!("the precompiled header {pch} set in [build] of `{}` does not exist", member.name());
        }
    }
    let mut seen = HashSet::new();
    for test in &layout.tests {
        let name = cmake_gen::test_name(test);
        if !seen.insert(name.clone()) {
            bail!("two files in {} are named `{name}`, rename one so each test program has its own name", member.root.join("tests").display());
        }
    }
    Ok(())
}

fn binary_dir_for(target_dir: &Path, options: &BuildOptions, profile: &str) -> PathBuf {
    match &options.compiler {
        Some(compiler) => target_dir.join(sanitize_folder(compiler)).join(profile),
        None => target_dir.join(profile),
    }
}

fn build_targets(project: &Project, selection: &[usize], layouts: &[TestLayout], goal: Goal, everything: bool) -> Result<Vec<String>> {
    match goal {
        Goal::Program if everything => Ok(Vec::new()),
        Goal::Program => Ok(selection.iter().map(|index| project.members[*index].name().to_owned()).collect()),
        Goal::Tests => {
            let with_tests: Vec<usize> = selection.iter().copied().filter(|index| !layouts[*index].tests.is_empty()).collect();
            if with_tests.is_empty() {
                let folder = match selection {
                    [only] => project.members[*only].root.join("tests").display().to_string(),
                    _ => "a project's tests folder".to_owned(),
                };
                bail!("there are no tests, add .cpp files to {folder} and each one becomes a test program");
            }
            if everything {
                return Ok(vec!["kiln_tests".to_owned()]);
            }
            Ok(with_tests.iter().map(|index| cmake_gen::tests_target(project.members[*index].name())).collect())
        }
    }
}

fn feature_hint(manifest: &Manifest, missing: &[&str]) -> String {
    let flags: Vec<String> = missing.iter().map(|feature| format!("-F {feature}")).collect();
    format!("`{}` needs the feature {} turned on, build with {}", manifest.package.name, missing.join(", "), flags.join(" "))
}

fn warn_ignored_member_settings(project: &Project) {
    if !project.is_workspace {
        return;
    }
    for member in &project.members {
        let own = member.manifest.build.compiler.as_deref();
        if own.is_some() && own != project.compiler.as_deref() {
            ui::warn(&format!("the compiler set in `{}` is ignored, a workspace builds with the compiler in its own kiln.toml", member.name()));
        }
        if member.manifest.build.freestanding.is_some_and(|own| own != project.freestanding) {
            ui::warn(&format!("`freestanding` in `{}` is ignored, a workspace sets it in its own kiln.toml under [build]", member.name()));
        }
        if !member.manifest.profile.is_empty() || !member.manifest.features.is_empty() {
            ui::warn(&format!(
                "[profile] and [features] in `{}` are ignored, a workspace defines them in its own kiln.toml",
                member.name()
            ));
        }
    }
}

fn copy_if_changed(source: &Path, destination: &Path) -> Result<()> {
    let source_metadata = fs::metadata(source).with_context(|| format!("could not read {}", source.display()))?;
    if let Ok(existing) = fs::metadata(destination) {
        let same_size = existing.len() == source_metadata.len();
        let same_time = existing.modified().ok() == source_metadata.modified().ok();
        if same_size && same_time {
            return Ok(());
        }
    }
    fs::copy(source, destination).with_context(|| format!("could not copy {} to {}", source.display(), destination.display()))?;
    if let Ok(modified) = source_metadata.modified() {
        if let Ok(file) = fs::File::options().write(true).open(destination) {
            let _ = file.set_modified(modified);
        }
    }
    Ok(())
}

struct UnitRef<'a> {
    root: &'a Path,
    manifest: &'a Manifest,
}

fn units<'a>(project: &'a Project, graph: &'a Graph, active: &[bool]) -> Vec<UnitRef<'a>> {
    let mut found: Vec<UnitRef<'a>> = graph.local_libs.iter().map(|lib| UnitRef { root: &lib.root, manifest: &lib.manifest }).collect();
    for (member, is_active) in project.members.iter().zip(active) {
        if *is_active && !member.manifest.package.kind.is_library() {
            found.push(UnitRef { root: &member.root, manifest: &member.manifest });
        }
    }
    found
}

fn copy_runtime_files(units: &[UnitRef<'_>], binary_dir: &Path) -> Result<()> {
    for unit in units {
        let build = &unit.manifest.build;
        let entries = build.runtime_files.iter().map(|file| (file, false)).chain(build.optional_runtime_files.iter().map(|file| (file, true)));
        for (file, optional) in entries {
            let source = unit.root.join(file);
            if !source.is_file() {
                if optional {
                    continue;
                }
                bail!("the runtime file {file} listed by `{}` does not exist at {}", unit.manifest.package.name, source.display());
            }
            let Some(name) = source.file_name() else { continue };
            copy_if_changed(&source, &binary_dir.join(name))?;
        }
    }
    Ok(())
}

fn copy_mingw_runtime(binary_dir: &Path, output_dir: &Path) -> Result<()> {
    let Ok(cache) = fs::read_to_string(binary_dir.join("CMakeCache.txt")) else {
        return Ok(());
    };
    let compiler = cache
        .lines()
        .find_map(|line| line.strip_prefix("CMAKE_CXX_COMPILER:").and_then(|rest| rest.split_once('=')).map(|(_, value)| value.trim().to_owned()));
    let Some(compiler_dir) = compiler.as_deref().map(Path::new).and_then(Path::parent) else {
        return Ok(());
    };
    for dll in MINGW_RUNTIME_DLLS {
        let source = compiler_dir.join(dll);
        if source.is_file() {
            copy_if_changed(&source, &output_dir.join(dll))?;
        }
    }
    Ok(())
}

struct Session<'a> {
    binary_dir: PathBuf,
    source_dir: PathBuf,
    environment: Vec<(String, String)>,
    toolchain: Toolchain,
    profile: &'a Profile,
    described: String,
}

impl Session<'_> {
    fn configure_if_needed(&self) -> Result<()> {
        if self.binary_dir.join("build.ninja").is_file() {
            return Ok(());
        }
        ui::status("Configuring", &format!("{} ({}, {})", self.described, self.profile.name, self.toolchain.name));
        let mut command = Command::new("cmake");
        command
            .arg("-S")
            .arg(&self.source_dir)
            .arg("-B")
            .arg(&self.binary_dir)
            .args(["-G", "Ninja"])
            .arg(format!("-DCMAKE_BUILD_TYPE={}", self.profile.cmake_build_type()));
        self.toolchain.apply(&mut command);
        let output = with_environment(&mut command, &self.environment).output().context("failed to run cmake")?;
        if !output.status.success() {
            eprint!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
            let _ = fs::remove_file(self.binary_dir.join("CMakeCache.txt"));
            bail!("CMake could not configure the project, see the output above");
        }
        let stamp_path = self.binary_dir.join("kiln-toolchain.txt");
        fs::write(&stamp_path, self.toolchain.stamp()).with_context(|| format!("could not write {}", stamp_path.display()))
    }

    fn compile(&self, targets: &[String], what: &str) -> Result<()> {
        ui::status("Compiling", what);
        let mut command = Command::new("cmake");
        command.arg("--build").arg(&self.binary_dir);
        if !targets.is_empty() {
            command.arg("--target").args(targets);
        }
        let status = with_environment(&mut command, &self.environment).status().context("failed to run cmake --build")?;
        if !status.success() {
            bail!("could not compile {what}");
        }
        Ok(())
    }
}

pub fn build(project: &Project, selection: &[usize], options: &BuildOptions, goal: Goal) -> Result<BuildOutput> {
    let started = Instant::now();
    project.require_members()?;
    require_tool("cmake", "`winget install Kitware.CMake` or your package manager")?;
    require_tool("ninja", "`winget install Ninja-build.Ninja` or your package manager")?;
    warn_ignored_member_settings(project);

    let profile = profile::resolve_profile(options.profile_name(), &project.profiles)?;
    let features = profile::resolve_features(&project.features, &profile, &options.features)?;
    let configured = project.configured(&features.active)?;
    let project = &configured;
    let output_suffix = format!("{}{}", features.suffix, profile.suffix.as_deref().unwrap_or_default());
    let active: Vec<bool> = project.members.iter().map(|member| missing_features(&member.manifest, &features.active).is_empty()).collect();
    let explicit = options.package.is_some() || project.current.is_some();
    for index in selection {
        let missing = missing_features(&project.members[*index].manifest, &features.active);
        if explicit && !missing.is_empty() {
            bail!("{}", feature_hint(&project.members[*index].manifest, &missing));
        }
    }
    let selection: Vec<usize> = selection.iter().copied().filter(|index| active[*index]).collect();
    let everything = project.base_root.is_none() && selection.len() == active.iter().filter(|is_active| **is_active).count();

    let layouts: Vec<TestLayout> = project.members.iter().map(|member| cmake_gen::test_layout(&member.root)).collect();
    for ((member, layout), is_active) in project.members.iter().zip(&layouts).zip(&active) {
        if *is_active {
            check_member(member, layout)?;
        }
    }
    let targets = build_targets(project, &selection, &layouts, goal, everything)?;

    let graph = resolve::resolve(&project.members, &active, &features.active)?;
    resolve::check_layering(&project.forbid, &graph, &project.members, &active)?;
    for lib in &graph.local_libs {
        project.check_feature_names(&lib.manifest)?;
    }

    let target_dir = project.build_root().join("target");
    let source_dir = target_dir.join("kiln");
    let binary_dir = binary_dir_for(&target_dir, options, &build_folder_name(project, &profile, &features.active)?);
    let (output_dir, own_output) = output_dirs(project, &profile, options, &binary_dir);
    for dir in [&output_dir, &own_output] {
        fs::create_dir_all(dir).with_context(|| format!("could not create {}", dir.display()))?;
    }
    let inherited_roots: Vec<PathBuf> = project.members.iter().filter(|member| member.inherited).map(|member| member.root.clone()).collect();
    let mut unit_outputs: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    if own_output != output_dir {
        for (_, member) in project.own_members() {
            unit_outputs.insert(member.root.clone(), own_output.clone());
        }
        for lib in &graph.local_libs {
            if !inherited_roots.contains(&lib.root) && lib.root.starts_with(&project.root) {
                unit_outputs.insert(lib.root.clone(), own_output.clone());
            }
        }
    }
    let program_dir = |name: &str| -> PathBuf {
        let inherited = project.find_member(name).is_ok_and(|index| project.members[index].inherited);
        if inherited { output_dir.clone() } else { own_output.clone() }
    };
    let shown = |dir: &Path| dir.strip_prefix(&project.root).unwrap_or(dir).to_string_lossy().replace('\\', "/");
    let shown_dir = shown(&binary_dir);
    let toolchain = Toolchain::select_for(options.compiler.as_deref(), project.compiler.as_deref(), project.freestanding)?;
    let stamp_path = binary_dir.join("kiln-toolchain.txt");
    if binary_dir.join("build.ninja").is_file() && fs::read_to_string(&stamp_path).ok().as_deref() != Some(toolchain.stamp().as_str()) {
        ui::status("Cleaning", &format!("{shown_dir} because the compiler changed"));
        fs::remove_dir_all(&binary_dir).with_context(|| format!("could not clear {}", binary_dir.display()))?;
    }
    let environment = if toolchain.needs_msvc_environment {
        msvc::developer_environment(&binary_dir.join("kiln-msvc-environment.txt"))?
    } else {
        Vec::new()
    };

    let names: Vec<&str> = selection.iter().map(|index| project.members[*index].name()).collect();
    let described = match selection.as_slice() {
        _ if everything && project.is_workspace => format!("workspace ({})", names.join(", ")),
        [only] => format!("{} v{}", project.members[*only].name(), project.members[*only].manifest.package.version),
        _ => names.join(", "),
    };
    let session = Session { binary_dir: binary_dir.clone(), source_dir: source_dir.clone(), environment, toolchain, profile: &profile, described };

    let unit_refs = units(project, &graph, &active);
    let jobs: Vec<Job<'_>> = unit_refs
        .iter()
        .flat_map(|unit| {
            unit.manifest.generate.iter().enumerate().map(|(index, step)| Job { root: unit.root, manifest: unit.manifest, index, step })
        })
        .collect();
    let collect_generated = || -> BTreeMap<PathBuf, Generated> {
        let mut map: BTreeMap<PathBuf, Generated> = BTreeMap::new();
        for job in &jobs {
            codegen::collect(job, &binary_dir, map.entry(job.root.to_path_buf()).or_default());
        }
        map
    };
    let write_cmake = |generated: &BTreeMap<PathBuf, Generated>| -> Result<bool> {
        let plan = Plan {
            project,
            graph: &graph,
            active: &active,
            layouts: &layouts,
            profile: &profile,
            feature_defines: &features.defines,
            output_suffix: &output_suffix,
            output_dir: &output_dir,
            unit_outputs: &unit_outputs,
            generated,
        };
        write_if_changed(&source_dir.join("CMakeLists.txt"), &cmake_gen::generate(&plan)?)?;
        Ok(plan.uses_shared_libraries())
    };

    let mut uses_shared = write_cmake(&collect_generated())?;
    session.configure_if_needed()?;

    if !jobs.is_empty() {
        let mut tools: Vec<String> = Vec::new();
        for job in &jobs {
            if let Some(tool) = &job.step.tool {
                let index = project.find_member(tool).with_context(|| format!("the [[generate]] tool of `{}`", job.manifest.package.name))?;
                if project.members[index].manifest.package.kind.is_library() || !active[index] {
                    bail!("the [[generate]] tool `{tool}` of `{}` must be a program in this workspace that is being built", job.manifest.package.name);
                }
                if !tools.contains(tool) {
                    tools.push(tool.clone());
                }
            }
        }
        if !tools.is_empty() {
            session.compile(&tools, &format!("{} (code generators)", tools.join(", ")))?;
            copy_into(&[&output_dir, &own_output], |dir| {
                copy_runtime_files(&unit_refs, dir)?;
                if uses_shared && cfg!(windows) {
                    copy_mingw_runtime(&binary_dir, dir)?;
                }
                Ok(())
            })?;
        }
        let global_defines: Vec<String> = profile.defines.iter().chain(&features.defines).cloned().collect();
        let context = codegen::GenerateContext {
            binary_dir: &binary_dir,
            profile: &profile.name,
            features: features.active.iter().cloned().collect(),
            global_defines,
        };
        for job in &jobs {
            let tool_path = match (&job.step.tool, &job.step.command) {
                (Some(tool), _) => program_dir(tool).join(format!("{tool}{output_suffix}{}", std::env::consts::EXE_SUFFIX)),
                (None, Some(command)) => {
                    let local = job.root.join(command);
                    if local.is_file() {
                        local
                    } else {
                        PathBuf::from(command)
                    }
                }
                (None, None) => unreachable!("checked when the manifest was loaded"),
            };
            codegen::run(job, &tool_path, &context)?;
        }
        uses_shared = write_cmake(&collect_generated())?;
    }

    let post_jobs: Vec<PostJob<'_>> = if goal == Goal::Program {
        let mut found: Vec<PostJob<'_>> = unit_refs
            .iter()
            .flat_map(|unit| {
                unit.manifest.post_build.iter().enumerate().filter(|(_, step)| step.is_active()).map(|(index, step)| PostJob {
                    owner: Some(unit.manifest.package.name.as_str()),
                    root: unit.root,
                    index,
                    step,
                })
            })
            .collect();
        found.extend(
            project.post_build.iter().enumerate().filter(|(_, step)| step.is_active()).map(|(index, step)| PostJob { owner: None, root: &project.root, index, step }),
        );
        found
    } else {
        Vec::new()
    };
    let mut targets = targets;
    for job in &post_jobs {
        if let Some(tool) = &job.step.tool {
            let index = project.find_member(tool).with_context(|| format!("the [[post-build]] tool of `{}`", job.owner.unwrap_or("the workspace")))?;
            if project.members[index].manifest.package.kind.is_library() || !active[index] {
                bail!("the [[post-build]] tool `{tool}` must be a program in this workspace that is being built");
            }
            if !targets.is_empty() && !targets.contains(tool) {
                targets.push(tool.clone());
            }
        }
    }

    let what = match goal {
        Goal::Program => session.described.clone(),
        Goal::Tests => format!("{} tests", session.described),
    };
    let compiled = session.compile(&targets, &what);
    if let Ok(contents) = fs::read_to_string(binary_dir.join("compile_commands.json")) {
        write_if_changed(&project.root.join("compile_commands.json"), &contents)?;
        if project.build_root() != project.root {
            write_if_changed(&project.build_root().join("compile_commands.json"), &contents)?;
        }
    }
    compiled?;

    copy_into(&[&output_dir, &own_output], |dir| {
        copy_runtime_files(&unit_refs, dir)?;
        if uses_shared && cfg!(windows) {
            copy_mingw_runtime(&binary_dir, dir)?;
        }
        Ok(())
    })?;
    if own_output != output_dir && uses_shared {
        let artifacts = postbuild::read_artifacts(&binary_dir);
        for lib in &graph.local_libs {
            if lib.manifest.package.kind != Kind::Shared || unit_outputs.contains_key(&lib.root) {
                continue;
            }
            let Some(artifact) = artifacts.get(&lib.manifest.package.name) else { continue };
            if !artifact.is_file() {
                continue;
            }
            for file in [artifact.clone(), artifact.with_extension("pdb")] {
                if let (true, Some(name)) = (file.is_file(), file.file_name()) {
                    copy_if_changed(&file, &own_output.join(name))?;
                }
            }
        }
    }

    if !post_jobs.is_empty() {
        let artifacts = postbuild::read_artifacts(&binary_dir);
        let context = PostContext {
            binary_dir: &binary_dir,
            output_dir: &own_output,
            profile: &profile.name,
            suffix: &output_suffix,
            artifacts: &artifacts,
        };
        for job in &post_jobs {
            let tool_path = match (&job.step.tool, &job.step.command) {
                (Some(tool), _) => program_dir(tool).join(format!("{tool}{output_suffix}{}", std::env::consts::EXE_SUFFIX)),
                (None, Some(command)) => {
                    let local = job.root.join(command);
                    if local.is_file() {
                        local
                    } else {
                        PathBuf::from(command)
                    }
                }
                (None, None) => unreachable!("checked when the manifest was loaded"),
            };
            postbuild::run(job, &tool_path, &context)?;
        }
    }

    let feature_note = if features.active.is_empty() {
        String::new()
    } else {
        format!(", features {}", features.active.iter().cloned().collect::<Vec<_>>().join(", "))
    };
    let location = if own_output == binary_dir { shown_dir } else { shown(&own_output) };
    ui::status("Finished", &format!("{location} in {:.1}s{feature_note}", started.elapsed().as_secs_f32()));
    Ok(BuildOutput { output_dir: own_output, base_output_dir: output_dir, suffix: output_suffix,
        binary_dir,
        profile: profile.name.clone(),
        executable_suffix: if project.freestanding { "" } else { std::env::consts::EXE_SUFFIX },
    })
}
