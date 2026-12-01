pub mod doc;
mod draw;
pub mod schema;

use crate::commands::resolve_registry_version;
use crate::config;
use crate::configure;
use crate::fetch;
use crate::manifest::{self, Kind, DEPENDENCIES, DEV_DEPENDENCIES, MANIFEST_NAME};
use crate::profile;
use crate::project::Project;
use crate::registry::{self, REGISTRY};
use crate::toolchain::{self, Listing};
use anyhow::{bail, Context, Result};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::DefaultTerminal;
use schema::{Field, FieldKind, Source};
use std::fs;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::Command;
use toml_edit::Item;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Project,
    Dependencies,
    Build,
    Profiles,
    Features,
    Toolchains,
    Workspace,
}

impl Tab {
    pub fn title(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Project => "Project",
            Tab::Dependencies => "Dependencies",
            Tab::Build => "Build",
            Tab::Profiles => "Profiles",
            Tab::Features => "Features",
            Tab::Toolchains => "Toolchains",
            Tab::Workspace => "Workspace",
        }
    }

    pub fn has_list(self) -> bool {
        !matches!(self, Tab::Overview | Tab::Project)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    List,
    Form,
}

#[derive(Debug, Clone)]
pub struct Location {
    pub file: PathBuf,
    pub path: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PickOption {
    pub label: String,
    pub value: String,
    pub detail: String,
    pub checked: bool,
}

impl PickOption {
    fn new(label: impl Into<String>, value: impl Into<String>, detail: impl Into<String>) -> Self {
        PickOption { label: label.into(), value: value.into(), detail: detail.into(), checked: false }
    }
}

#[derive(Debug, Clone)]
pub enum PromptNext {
    NewProfile,
    NewFeature,
    GitUrl,
    GitTarget { url: String },
    PathDependency,
    ToolchainName,
    ToolchainPath { name: String },
    NewProjectName { kind: String },
    NewMemberName,
}

#[derive(Debug, Clone)]
pub enum PickNext {
    Field { field: Field, location: Location },
    FeatureDefaultProfiles { location: Location },
    ProfileInherits { name: String },
    DependencyKind,
    RegistryVersion { name: String },
    ActionTarget,
    ActionProfile,
    ActionFeatures,
    NewProjectKind,
    NewProjectLanguage { kind: String, name: Option<String> },
    NewProjectLibraries { kind: String, name: Option<String>, lang: String },
    NewMemberKind { name: String },
}

#[derive(Debug, Clone)]
pub enum Removal {
    Profile(String),
    Feature(String),
    Dependency(String),
    Toolchain(String),
}

pub enum Mode {
    Normal,
    Edit { field: Field, location: Location, buffer: String, cursor: usize },
    Prompt { title: String, hint: String, buffer: String, cursor: usize, next: PromptNext },
    Pick { title: String, options: Vec<PickOption>, selected: usize, multi: bool, next: PickNext },
    Confirm { message: String, next: Removal },
    Help,
}

pub enum Outcome {
    Continue,
    Quit,
    External { args: Vec<String>, dir: PathBuf, reload: PathBuf },
}

pub struct ListEntry {
    pub label: String,
    pub detail: String,
}

pub struct FormRow {
    pub label: String,
    pub value: Option<String>,
    pub placeholder: String,
    pub help: String,
}

pub struct App {
    pub cwd: PathBuf,
    pub project: Option<Project>,
    pub tab: Tab,
    pub focus: Focus,
    pub list_index: usize,
    pub field_index: usize,
    pub member: usize,
    pub mode: Mode,
    pub message: Option<(String, bool)>,
    pub action_target: Option<String>,
    pub action_profile: String,
    pub action_features: Vec<String>,
    pub toolchains: Option<Vec<Listing>>,
}

pub fn run(cwd: &Path) -> Result<()> {
    let mut app = App::new(cwd);
    let mut terminal = ratatui::init();
    let result = event_loop(&mut terminal, &mut app);
    ratatui::restore();
    result
}

fn event_loop(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    loop {
        terminal.draw(|frame| draw::draw(frame, app))?;
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        match app.handle_key(key) {
            Outcome::Continue => {}
            Outcome::Quit => return Ok(()),
            Outcome::External { args, dir, reload } => {
                ratatui::restore();
                let status = run_external(&args, &dir);
                println!("\nPress Enter to go back to kiln ui.");
                let mut line = String::new();
                let _ = std::io::stdin().lock().read_line(&mut line);
                *terminal = ratatui::init();
                terminal.clear()?;
                app.reload(&reload);
                match status {
                    Ok(true) => app.ok(format!("kiln {} finished", args[0])),
                    Ok(false) => app.fail(format!("kiln {} failed, see its output above the UI", args[0])),
                    Err(error) => app.fail(format!("{error:#}")),
                }
            }
        }
    }
}

fn run_external(args: &[String], dir: &Path) -> Result<bool> {
    let kiln = std::env::current_exe().context("could not find the kiln executable")?;
    println!("> kiln {}\n", args.join(" "));
    let status = Command::new(kiln).args(args).current_dir(dir).status().context("could not start kiln")?;
    Ok(status.success())
}

const WORKSPACE_CHOICE: &str = "workspace:";

pub fn has_manifest_above(dir: &Path) -> bool {
    dir.ancestors().any(|folder| folder.join(MANIFEST_NAME).is_file())
}

fn validate(root: &Path) -> Result<Project> {
    let project = Project::locate(root)?;
    for name in profile::profile_names(&project.profiles) {
        let resolved = profile::resolve_profile(&name, &project.profiles)?;
        profile::resolve_features(&project.features, &resolved, &[])?;
    }
    for member in &project.members {
        project.check_feature_names(&member.manifest)?;
    }
    Ok(project)
}

fn path_of(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| part.to_string()).collect()
}

impl App {
    fn new(cwd: &Path) -> Self {
        let mut app = App {
            cwd: cwd.to_path_buf(),
            project: None,
            tab: Tab::Overview,
            focus: Focus::List,
            list_index: 0,
            field_index: 0,
            member: 0,
            mode: Mode::Normal,
            message: None,
            action_target: None,
            action_profile: "debug".to_owned(),
            action_features: Vec::new(),
            toolchains: None,
        };
        app.reload(cwd);
        app
    }

    fn reload(&mut self, dir: &Path) {
        match Project::locate(dir) {
            Ok(project) => {
                self.member = project.current.unwrap_or(0).min(project.members.len().saturating_sub(1));
                self.cwd = dir.to_path_buf();
                if project.members.is_empty() {
                    self.tab = Tab::Workspace;
                    self.focus = Focus::List;
                }
                self.project = Some(project);
            }
            Err(_) if self.project.is_none() && !has_manifest_above(dir) => {}
            Err(error) => self.fail(format!("{error:#}")),
        }
        self.clamp();
    }

    pub fn ok(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), false));
    }

    pub fn fail(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), true));
    }

    pub fn tabs(&self) -> Vec<Tab> {
        let Some(project) = &self.project else {
            return vec![Tab::Overview];
        };
        let mut tabs = if project.members.is_empty() {
            vec![Tab::Overview, Tab::Profiles, Tab::Features, Tab::Toolchains]
        } else {
            vec![Tab::Overview, Tab::Project, Tab::Dependencies, Tab::Build, Tab::Profiles, Tab::Features, Tab::Toolchains]
        };
        if project.is_workspace {
            tabs.push(Tab::Workspace);
        }
        tabs
    }

    pub fn root_file(&self) -> Option<PathBuf> {
        self.project.as_ref().map(|project| project.root.join(MANIFEST_NAME))
    }

    pub fn member_file(&self) -> Option<PathBuf> {
        let project = self.project.as_ref()?;
        project.members.get(self.member).map(|member| member.root.join(MANIFEST_NAME))
    }

    pub fn member_name(&self) -> String {
        self.project.as_ref().and_then(|project| project.members.get(self.member)).map(|member| member.name().to_owned()).unwrap_or_default()
    }

    fn clamp(&mut self) {
        let items = self.list_entries().len();
        if self.list_index >= items {
            self.list_index = items.saturating_sub(1);
        }
        let rows = self.form_rows().len();
        if self.field_index >= rows {
            self.field_index = rows.saturating_sub(1);
        }
        if !self.tab.has_list() {
            self.focus = Focus::Form;
        }
    }

    fn build_scopes(&self) -> Vec<(String, Vec<String>)> {
        let mut scopes = vec![
            ("All platforms".to_owned(), path_of(&["build"])),
            ("Windows only".to_owned(), path_of(&["build", "windows"])),
            ("Linux only".to_owned(), path_of(&["build", "linux"])),
            ("macOS only".to_owned(), path_of(&["build", "macos"])),
        ];
        if let Some(project) = &self.project {
            for feature in project.features.keys() {
                scopes.push((format!("While {feature} is on"), path_of(&["build", "when", feature])));
                scopes.push((format!("While {feature} is off"), path_of(&["build", "without", feature])));
            }
        }
        scopes
    }

    fn dependency_names(&self) -> Vec<(String, &'static str)> {
        let Some(member) = self.project.as_ref().and_then(|project| project.members.get(self.member)) else {
            return Vec::new();
        };
        let manifest = &member.manifest;
        let mut names: Vec<(String, &'static str)> = manifest.dependencies.keys().map(|name| (name.clone(), DEPENDENCIES)).collect();
        names.extend(manifest.dev_dependencies.keys().map(|name| (name.clone(), DEV_DEPENDENCIES)));
        names
    }

    pub fn list_entries(&self) -> Vec<ListEntry> {
        let Some(project) = &self.project else {
            return Vec::new();
        };
        let entry = |label: String, detail: String| ListEntry { label, detail };
        match self.tab {
            Tab::Overview | Tab::Project => Vec::new(),
            Tab::Dependencies => {
                let document = self.member_file().and_then(|file| doc::load(&file).ok());
                self.dependency_names()
                    .into_iter()
                    .map(|(name, section)| {
                        let spec = document
                            .as_ref()
                            .and_then(|document| doc::get(document, &[section.to_owned()], &name))
                            .and_then(|item| doc::display(Some(item)))
                            .unwrap_or_default();
                        let label = if section == DEV_DEPENDENCIES { format!("{name} (tests)") } else { name };
                        entry(label, spec)
                    })
                    .collect()
            }
            Tab::Build => {
                let document = self.member_file().and_then(|file| doc::load(&file).ok());
                self.build_scopes()
                    .into_iter()
                    .map(|(label, path)| {
                        let used = document.as_ref().is_some_and(|document| doc::exists(document, &path));
                        entry(label, if used { "has settings".to_owned() } else { String::new() })
                    })
                    .collect()
            }
            Tab::Profiles => profile::profile_names(&project.profiles)
                .into_iter()
                .map(|name| {
                    let detail = profile::resolve_profile(&name, &project.profiles)
                        .map(|resolved| resolved.cmake_build_type().to_owned())
                        .unwrap_or_else(|error| format!("{error:#}"));
                    entry(name, detail)
                })
                .collect(),
            Tab::Features => project
                .features
                .iter()
                .map(|(name, def)| entry(name.clone(), def.description.clone().unwrap_or_default()))
                .collect(),
            Tab::Toolchains => self
                .toolchains
                .as_ref()
                .map(|listings| {
                    listings
                        .iter()
                        .map(|listing| entry(listing.name.clone(), if listing.reflection { "reflection".to_owned() } else { String::new() }))
                        .collect()
                })
                .unwrap_or_default(),
            Tab::Workspace => project
                .members
                .iter()
                .map(|member| {
                    let kind = match member.manifest.package.kind {
                        Kind::Bin => "program",
                        Kind::Lib => "static library",
                        Kind::Shared => "shared library",
                    };
                    entry(member.name().to_owned(), kind.to_owned())
                })
                .collect(),
        }
    }

    pub fn form(&self) -> Option<(Vec<Field>, Location)> {
        let project = self.project.as_ref()?;
        let member_file = self.member_file();
        let root_file = self.root_file()?;
        match self.tab {
            Tab::Overview | Tab::Toolchains => None,
            Tab::Project => {
                let member_file = member_file?;
                let mut fields = schema::PACKAGE_FIELDS.to_vec();
                if !project.is_workspace {
                    fields.extend_from_slice(schema::SINGLE_PROJECT_EXTRA_FIELDS);
                }
                Some((fields, Location { file: member_file, path: path_of(&["package"]) }))
            }
            Tab::Dependencies => {
                let member_file = member_file?;
                let (name, section) = self.dependency_names().into_iter().nth(self.list_index)?;
                let document = doc::load(&member_file).ok()?;
                let path = vec![section.to_owned(), name];
                let fields = if doc::get(&document, &path, "git").is_some() {
                    schema::GIT_DEPENDENCY_FIELDS
                } else if doc::get(&document, &path, "path").is_some() {
                    schema::PATH_DEPENDENCY_FIELDS
                } else {
                    schema::REGISTRY_DEPENDENCY_FIELDS
                };
                Some((fields.to_vec(), Location { file: member_file, path }))
            }
            Tab::Build => {
                let member_file = member_file?;
                let (_, path) = self.build_scopes().into_iter().nth(self.list_index)?;
                let fields: Vec<Field> = schema::BUILD_FIELDS
                    .iter()
                    .copied()
                    .filter(|field| !(project.is_workspace && field.key == "compiler"))
                    .collect();
                Some((fields, Location { file: member_file, path }))
            }
            Tab::Profiles => {
                let name = profile::profile_names(&project.profiles).into_iter().nth(self.list_index)?;
                let built_in = profile::BUILT_IN_PROFILES.contains(&name.as_str());
                let fields: Vec<Field> =
                    schema::PROFILE_FIELDS.iter().copied().filter(|field| !(built_in && field.key == "inherits")).collect();
                Some((fields, Location { file: root_file, path: vec!["profile".to_owned(), name] }))
            }
            Tab::Features => {
                let name = project.features.keys().nth(self.list_index)?.clone();
                Some((schema::FEATURE_FIELDS.to_vec(), Location { file: root_file, path: vec!["features".to_owned(), name] }))
            }
            Tab::Workspace => Some((schema::WORKSPACE_FIELDS.to_vec(), Location { file: root_file, path: Vec::new() })),
        }
    }

    fn resolve(&self, field: &Field, location: &Location) -> Option<(PathBuf, Vec<String>)> {
        match field.table {
            Some(table) => Some((self.root_file()?, path_of(table))),
            None => Some((location.file.clone(), location.path.clone())),
        }
    }

    fn profile_placeholder(&self, field: &Field, location: &Location) -> Option<String> {
        let project = self.project.as_ref()?;
        let name = location.path.get(1)?;
        let built_in = profile::BUILT_IN_PROFILES.contains(&name.as_str());
        let origin = if built_in { "built in" } else { "inherited" };
        let mut parent_defs = project.profiles.clone();
        if let Some(def) = parent_defs.get_mut(name) {
            match field.key {
                "optimize" => def.optimize = None,
                "debug-info" => def.debug_info = None,
                "lto" => def.lto = None,
                "monolithic" => def.monolithic = None,
                "unity" => def.unity = None,
                "suffix" => def.suffix = None,
                "output-dir" => def.output_dir = None,
                _ => {}
            }
        }
        let resolved = profile::resolve_profile(name, &parent_defs).ok()?;
        let state = |on: bool| format!("{} ({origin})", if on { "on" } else { "off" });
        match field.key {
            "optimize" => Some(state(resolved.optimize)),
            "debug-info" => Some(state(resolved.debug_info)),
            "lto" => Some(state(resolved.lto)),
            "monolithic" => Some(state(resolved.monolithic)),
            "unity" => Some(resolved.unity.map(state).unwrap_or_else(|| "each project decides".to_owned())),
            "suffix" => resolved.suffix.map(|suffix| format!("{suffix} ({origin})")),
            "output-dir" => Some(match resolved.output_dir.or(project.output_dir.clone()) {
                Some(dir) => format!("{dir} ({origin})"),
                None => format!("target/{name} (default)"),
            }),
            _ => None,
        }
    }

    fn placeholder(&self, field: &Field, location: &Location) -> String {
        if self.tab == Tab::Profiles {
            if let Some(text) = self.profile_placeholder(field, location) {
                return text;
            }
        }
        let package = self.project.as_ref().and_then(|project| project.members.get(self.member)).map(|member| &member.manifest.package);
        let default = |text: &str| format!("{text} (default)");
        match field.key {
            "warnings" | "rtti" | "exceptions" => default("on"),
            "unity" | "reflection" | "private" | "default" => default("off"),
            "kind" => default("bin"),
            "lang" => default("cpp"),
            "version" if self.tab == Tab::Project => default("0.1.0"),
            "std" => default(if package.is_some_and(|package| package.lang == manifest::Lang::C) { "17" } else { "23" }),
            "sources" => default("src/**"),
            "include" => default("include"),
            "private-include" => default("src"),
            "unity-batch" => default("16"),
            "export-macro" => default(&package.map(|package| package.export_macro_default()).unwrap_or_else(|| "<NAME>_API".to_owned())),
            "compiler" => default(if cfg!(windows) { "gcc when on PATH" } else { "the system compiler" }),
            "dir" => default("target/<profile>"),
            "default-run" => "the only program, if there is one".to_owned(),
            _ => "not set".to_owned(),
        }
    }

    pub fn form_rows(&self) -> Vec<FormRow> {
        if self.tab == Tab::Overview {
            return self.overview_rows();
        }
        if self.tab == Tab::Toolchains {
            return self.toolchain_rows();
        }
        let Some((fields, location)) = self.form() else {
            return Vec::new();
        };
        let mut documents: Vec<(PathBuf, toml_edit::DocumentMut)> = Vec::new();
        fields
            .iter()
            .map(|field| {
                let value = self.resolve(field, &location).and_then(|(file, path)| {
                    if !documents.iter().any(|(loaded, _)| *loaded == file) {
                        documents.push((file.clone(), doc::load(&file).ok()?));
                    }
                    let (_, document) = documents.iter().find(|(loaded, _)| *loaded == file)?;
                    let item = doc::get(document, &path, field.key);
                    match (field.kind, item) {
                        (FieldKind::FeatureDefault, Some(item)) if item.is_array() => {
                            Some(format!("on in {}", doc::display(Some(item)).unwrap_or_default()))
                        }
                        (FieldKind::FeatureDefault, Some(item)) => {
                            Some(if item.as_bool() == Some(true) { "on by default".to_owned() } else { "off by default".to_owned() })
                        }
                        _ => doc::display(item),
                    }
                });
                FormRow { label: field.label.to_owned(), value, placeholder: self.placeholder(field, &location), help: field.help.to_owned() }
            })
            .collect()
    }

    fn overview_rows(&self) -> Vec<FormRow> {
        let mut rows = Vec::new();
        if self.project.as_ref().is_some_and(|project| project.is_workspace) {
            rows.push(FormRow {
                label: "Build target".to_owned(),
                value: Some(self.action_target.clone().unwrap_or_else(|| "whole workspace".to_owned())),
                placeholder: String::new(),
                help: "What b, r and t build, run and test.".to_owned(),
            });
        }
        rows.push(FormRow {
            label: "Profile".to_owned(),
            value: Some(self.action_profile.clone()),
            placeholder: String::new(),
            help: "The profile b, r and t use. Define profiles on the Profiles tab.".to_owned(),
        });
        rows.push(FormRow {
            label: "Features".to_owned(),
            value: (!self.action_features.is_empty()).then(|| self.action_features.join(", ")),
            placeholder: "the profile's defaults".to_owned(),
            help: "Features to turn on or off for b, r and t, on top of the profile's defaults.".to_owned(),
        });
        rows
    }

    fn toolchain_rows(&self) -> Vec<FormRow> {
        let Some(listing) = self.toolchains.as_ref().and_then(|listings| listings.get(self.list_index)) else {
            return Vec::new();
        };
        let row = |label: &str, value: String, help: &str| FormRow {
            label: label.to_owned(),
            value: Some(value),
            placeholder: String::new(),
            help: help.to_owned(),
        };
        vec![
            row("Name", listing.name.clone(), "Use it with compiler = \"<name>\" in [build], or --compiler <name>."),
            row("Version", listing.version.clone(), "What the compiler reports with --version."),
            row("C++26 reflection", if listing.reflection { "yes" } else { "no" }.to_owned(), "Whether it compiles ^^int with -freflection."),
            row("Location", listing.location.clone(), "Toolchains you add are stored in ~/.kiln/config.toml."),
        ]
    }

    fn options_for(&self, source: Source, location: &Location) -> Vec<PickOption> {
        let Some(project) = &self.project else {
            return Vec::new();
        };
        let plain = |items: &[&str]| -> Vec<PickOption> { items.iter().map(|item| PickOption::new(*item, *item, "")).collect() };
        match source {
            Source::Kinds => vec![
                PickOption::new("bin", "bin", "a program"),
                PickOption::new("lib", "lib", "a static library"),
                PickOption::new("shared", "shared", "a DLL or .so with an export macro"),
            ],
            Source::Languages => vec![PickOption::new("cpp", "cpp", "C++"), PickOption::new("c", "c", "C")],
            Source::Standards => {
                let is_c = project.members.get(self.member).is_some_and(|member| member.manifest.package.lang == manifest::Lang::C);
                plain(if is_c { schema::STANDARDS_C } else { schema::STANDARDS_CPP })
            }
            Source::Compilers => {
                let mut options = vec![
                    PickOption::new("gcc", "gcc", "GCC on PATH"),
                    PickOption::new("clang", "clang", "clang on PATH"),
                    PickOption::new("msvc", "msvc", "Visual Studio's compiler"),
                    PickOption::new("default", "default", "let CMake choose"),
                ];
                if let Ok(settings) = config::load() {
                    options.extend(settings.toolchains.iter().map(|(name, entry)| PickOption::new(name.clone(), name.clone(), entry.cxx.clone())));
                }
                options
            }
            Source::Profiles => {
                let current = location.path.get(1).cloned().unwrap_or_default();
                profile::profile_names(&project.profiles)
                    .into_iter()
                    .filter(|name| *name != current || location.path.first().map(String::as_str) != Some("profile"))
                    .map(|name| PickOption::new(name.clone(), name, ""))
                    .collect()
            }
            Source::Features => project
                .features
                .iter()
                .map(|(name, def)| PickOption::new(name.clone(), name.clone(), def.description.clone().unwrap_or_default()))
                .collect(),
            Source::Platforms => plain(&["windows", "linux", "macos"]),
            Source::Programs => project
                .members
                .iter()
                .filter(|member| member.manifest.package.kind == Kind::Bin)
                .map(|member| PickOption::new(member.name(), member.name(), ""))
                .collect(),
            Source::Components => location
                .path
                .get(1)
                .and_then(|name| registry::find(name))
                .map(|entry| entry.components.iter().map(|component| PickOption::new(component.name, component.name, component.description)).collect())
                .unwrap_or_default(),
        }
    }

    fn write(&mut self, file: &Path, edit: impl FnOnce(&mut toml_edit::DocumentMut) -> Result<()>, done: &str) {
        let result = (|| -> Result<()> {
            let original = fs::read_to_string(file).with_context(|| format!("could not read {}", file.display()))?;
            let mut document = doc::load(file)?;
            edit(&mut document)?;
            fs::write(file, document.to_string()).with_context(|| format!("could not write {}", file.display()))?;
            let root = self.project.as_ref().map(|project| project.root.clone()).unwrap_or_else(|| self.cwd.clone());
            match validate(&root) {
                Ok(project) => {
                    self.project = Some(project);
                    Ok(())
                }
                Err(error) => {
                    fs::write(file, original).with_context(|| format!("could not restore {}", file.display()))?;
                    Err(error.context("not saved"))
                }
            }
        })();
        match result {
            Ok(()) => self.ok(done.to_owned()),
            Err(error) => self.fail(format!("{error:#}")),
        }
        self.clamp();
    }

    fn write_field(&mut self, field: Field, location: &Location, value: Option<Item>) {
        let Some((file, path)) = self.resolve(&field, location) else {
            return;
        };
        let label = field.label;
        let done = if value.is_some() { format!("Saved {label}") } else { format!("Cleared {label}") };
        self.write(&file, |document| doc::set(document, &path, field.key, value), &done);
    }

    fn current_item(&self, field: &Field, location: &Location) -> Option<Item> {
        let (file, path) = self.resolve(field, location)?;
        let document = doc::load(&file).ok()?;
        doc::get(&document, &path, field.key).cloned()
    }

    fn activate_field(&mut self) {
        if self.tab == Tab::Overview {
            self.activate_overview();
            return;
        }
        let Some((fields, location)) = self.form() else {
            return;
        };
        let Some(field) = fields.get(self.field_index).copied() else {
            return;
        };
        let current = self.current_item(&field, &location);
        match field.kind {
            FieldKind::Bool => {
                let next = match current.as_ref().and_then(Item::as_bool) {
                    None => Some(toml_edit::value(true)),
                    Some(true) => Some(toml_edit::value(false)),
                    Some(false) => None,
                };
                self.write_field(field, &location, next);
            }
            FieldKind::Text | FieldKind::Number | FieldKind::List | FieldKind::ExportMacro => {
                let buffer = doc::display(current.as_ref()).unwrap_or_default();
                let cursor = buffer.chars().count();
                self.mode = Mode::Edit { field, location, buffer, cursor };
            }
            FieldKind::Choice(source) | FieldKind::NumberChoice(source) => {
                let mut options = vec![PickOption::new("(not set)", "", "use the default")];
                options.extend(self.options_for(source, &location));
                let shown = doc::display(current.as_ref()).unwrap_or_default();
                let selected = options.iter().position(|option| option.value == shown).unwrap_or(0);
                self.mode = Mode::Pick { title: field.label.to_owned(), options, selected, multi: false, next: PickNext::Field { field, location } };
            }
            FieldKind::Multi(source) => {
                let chosen = doc::list_of(current.as_ref());
                let mut options = self.options_for(source, &location);
                if options.is_empty() {
                    self.fail(format!("there is nothing to choose for {} yet", field.label));
                    return;
                }
                for option in &mut options {
                    option.checked = chosen.contains(&option.value);
                }
                self.mode = Mode::Pick { title: field.label.to_owned(), options, selected: 0, multi: true, next: PickNext::Field { field, location } };
            }
            FieldKind::FeatureDefault => {
                let options = vec![
                    PickOption::new("off by default", "off", ""),
                    PickOption::new("on by default", "on", ""),
                    PickOption::new("on in some profiles...", "profiles", "pick the profiles next"),
                ];
                let selected = match current.as_ref() {
                    Some(item) if item.as_bool() == Some(true) => 1,
                    Some(item) if item.is_array() => 2,
                    _ => 0,
                };
                self.mode = Mode::Pick { title: field.label.to_owned(), options, selected, multi: false, next: PickNext::Field { field, location } };
            }
        }
    }

    fn activate_overview(&mut self) {
        let Some(project) = &self.project else {
            return;
        };
        let offset = usize::from(!project.is_workspace);
        match self.field_index + offset {
            0 => {
                let mut options = vec![PickOption::new("whole workspace", "", "")];
                options.extend(project.members.iter().map(|member| PickOption::new(member.name(), member.name(), "")));
                self.mode = Mode::Pick { title: "Build target".to_owned(), options, selected: 0, multi: false, next: PickNext::ActionTarget };
            }
            1 => {
                let options: Vec<PickOption> =
                    profile::profile_names(&project.profiles).into_iter().map(|name| PickOption::new(name.clone(), name, "")).collect();
                let selected = options.iter().position(|option| option.value == self.action_profile).unwrap_or(0);
                self.mode = Mode::Pick { title: "Profile".to_owned(), options, selected, multi: false, next: PickNext::ActionProfile };
            }
            _ => {
                if project.features.is_empty() {
                    self.fail("there are no features yet, add some on the Features tab");
                    return;
                }
                let mut options = Vec::new();
                for name in project.features.keys() {
                    for (state, detail) in [("on", "turn on"), ("off", "turn off")] {
                        let value = format!("{name}={state}");
                        let mut option = PickOption::new(format!("{name} {state}"), value.clone(), detail);
                        option.checked = self.action_features.contains(&value);
                        options.push(option);
                    }
                }
                self.mode = Mode::Pick { title: "Features for this session".to_owned(), options, selected: 0, multi: true, next: PickNext::ActionFeatures };
            }
        }
    }

    fn commit_edit(&mut self, field: Field, location: Location, text: String) {
        let trimmed = text.trim();
        let value = match field.kind {
            _ if trimmed.is_empty() => None,
            FieldKind::Number => match trimmed.parse::<i64>() {
                Ok(number) => Some(toml_edit::value(number)),
                Err(_) => {
                    self.fail(format!("{} must be a whole number", field.label));
                    return;
                }
            },
            FieldKind::List => Some(doc::string_list(&doc::split_list(trimmed))),
            FieldKind::ExportMacro if trimmed.eq_ignore_ascii_case("false") || trimmed.eq_ignore_ascii_case("off") => {
                Some(toml_edit::value(false))
            }
            _ => Some(toml_edit::value(trimmed)),
        };
        self.write_field(field, &location, value);
    }

    fn commit_pick(&mut self, options: Vec<PickOption>, selected: usize, next: PickNext) -> Outcome {
        let choice = options.get(selected).cloned();
        let checked: Vec<String> = options.iter().filter(|option| option.checked).map(|option| option.value.clone()).collect();
        match next {
            PickNext::Field { field, location } => match field.kind {
                FieldKind::Multi(_) => {
                    let value = (!checked.is_empty()).then(|| doc::string_list(&checked));
                    self.write_field(field, &location, value);
                }
                FieldKind::FeatureDefault => match choice.map(|option| option.value).as_deref() {
                    Some("on") => self.write_field(field, &location, Some(toml_edit::value(true))),
                    Some("profiles") => {
                        let current = doc::list_of(self.current_item(&field, &location).as_ref());
                        let mut profiles = self.options_for(Source::Profiles, &location);
                        for option in &mut profiles {
                            option.checked = current.contains(&option.value);
                        }
                        self.mode = Mode::Pick {
                            title: "Profiles that turn it on".to_owned(),
                            options: profiles,
                            selected: 0,
                            multi: true,
                            next: PickNext::FeatureDefaultProfiles { location },
                        };
                    }
                    _ => self.write_field(field, &location, None),
                },
                FieldKind::NumberChoice(_) => {
                    let value = choice.and_then(|option| option.value.parse::<i64>().ok()).map(toml_edit::value);
                    self.write_field(field, &location, value);
                }
                _ => {
                    let value = choice.filter(|option| !option.value.is_empty()).map(|option| toml_edit::value(option.value));
                    self.write_field(field, &location, value);
                }
            },
            PickNext::FeatureDefaultProfiles { location } => {
                let field = schema::FEATURE_FIELDS[0];
                let value = if checked.is_empty() { None } else { Some(doc::string_list(&checked)) };
                self.write_field(field, &location, value);
            }
            PickNext::ProfileInherits { name } => {
                let parent = choice.map(|option| option.value).unwrap_or_else(|| "debug".to_owned());
                let Some(file) = self.root_file() else { return Outcome::Continue };
                let path = vec!["profile".to_owned(), name.clone()];
                self.write(&file, |document| doc::set(document, &path, "inherits", Some(toml_edit::value(parent.as_str()))), &format!("Added profile {name}"));
                self.select_named(&name);
            }
            PickNext::DependencyKind => match choice.map(|option| option.value).as_deref() {
                Some("git") => self.prompt("Git repository URL", "such as https://github.com/owner/library", PromptNext::GitUrl),
                Some("path") => self.prompt("Folder", "relative to this project, holding a kiln.toml or a CMakeLists.txt", PromptNext::PathDependency),
                Some(value) => match value.strip_prefix(WORKSPACE_CHOICE) {
                    Some(member) => self.add_workspace_dependency(member),
                    None => self.pick_registry_version(value.to_owned()),
                },
                None => {}
            },
            PickNext::RegistryVersion { name } => {
                if let Some(version) = choice.map(|option| option.value) {
                    self.add_registry_dependency(&name, &version);
                }
            }
            PickNext::ActionTarget => self.action_target = choice.map(|option| option.value).filter(|value| !value.is_empty()),
            PickNext::ActionProfile => {
                if let Some(option) = choice {
                    self.action_profile = option.value;
                }
            }
            PickNext::ActionFeatures => {
                let mut unique: Vec<String> = Vec::new();
                for value in checked {
                    let name = value.split('=').next().unwrap_or_default().to_owned();
                    unique.retain(|existing| !existing.starts_with(&format!("{name}=")));
                    unique.push(value);
                }
                self.action_features = unique;
            }
            PickNext::NewProjectKind => {
                let Some(kind) = choice.map(|option| option.value) else { return Outcome::Continue };
                self.prompt("Project name", "letters, digits, - and _, leave empty to use this folder", PromptNext::NewProjectName { kind });
            }
            PickNext::NewProjectLanguage { kind, name } => {
                let lang = choice.map(|option| option.value).unwrap_or_else(|| "cpp".to_owned());
                let options: Vec<PickOption> = REGISTRY
                    .iter()
                    .filter(|entry| !entry.hidden)
                    .map(|entry| PickOption::new(entry.name, entry.name, entry.description))
                    .collect();
                self.mode = Mode::Pick {
                    title: "Libraries to add (space to pick, enter when done)".to_owned(),
                    options,
                    selected: 0,
                    multi: true,
                    next: PickNext::NewProjectLibraries { kind, name, lang },
                };
            }
            PickNext::NewProjectLibraries { kind, name, lang } => return self.create_project(&kind, name, &lang, &checked),
            PickNext::NewMemberKind { name } => {
                let Some(project) = &self.project else { return Outcome::Continue };
                let mut args = vec!["new".to_owned(), name];
                match choice.map(|option| option.value).as_deref() {
                    Some("lib") => args.push("--lib".to_owned()),
                    Some("shared") => args.push("--shared".to_owned()),
                    _ => {}
                }
                let root = project.root.clone();
                return Outcome::External { args, dir: root.clone(), reload: root };
            }
        }
        Outcome::Continue
    }

    fn create_project(&mut self, kind: &str, name: Option<String>, lang: &str, libraries: &[String]) -> Outcome {
        let mut args = match &name {
            Some(name) => vec!["new".to_owned(), name.clone()],
            None => vec!["init".to_owned()],
        };
        match kind {
            "lib" => args.push("--lib".to_owned()),
            "shared" => args.push("--shared".to_owned()),
            "workspace" => args.push("--workspace".to_owned()),
            _ => {}
        }
        if lang == "c" {
            args.push("--c".to_owned());
        }
        if !libraries.is_empty() {
            args.push("--with".to_owned());
            args.push(libraries.join(","));
        }
        let reload = match &name {
            Some(name) => self.cwd.join(name),
            None => self.cwd.clone(),
        };
        Outcome::External { args, dir: self.cwd.clone(), reload }
    }

    fn select_named(&mut self, name: &str) {
        if let Some(index) = self.list_entries().iter().position(|entry| entry.label == name) {
            self.list_index = index;
        }
    }

    fn prompt(&mut self, title: &str, hint: &str, next: PromptNext) {
        self.mode = Mode::Prompt { title: title.to_owned(), hint: hint.to_owned(), buffer: String::new(), cursor: 0, next };
    }

    fn pick_registry_version(&mut self, name: String) {
        let versions = registry::find(&name).context("not a built-in library").and_then(fetch::registry_versions);
        match versions {
            Ok(versions) => {
                let options: Vec<PickOption> = versions
                    .iter()
                    .rev()
                    .enumerate()
                    .map(|(index, version)| PickOption::new(version.clone(), version.clone(), if index == 0 { "newest" } else { "" }))
                    .collect();
                self.mode = Mode::Pick { title: format!("{name} version"), options, selected: 0, multi: false, next: PickNext::RegistryVersion { name } };
            }
            Err(error) => self.fail(format!("could not list the releases of {name}: {error:#}")),
        }
    }

    fn add_registry_dependency(&mut self, name: &str, version: &str) {
        let Some(member) = self.project.as_ref().and_then(|project| project.members.get(self.member)).map(|member| member.root.clone()) else {
            return;
        };
        let result = resolve_registry_version(name, Some(version)).and_then(|(entry, resolved)| {
            let section = if entry.dev { DEV_DEPENDENCIES } else { DEPENDENCIES };
            manifest::set_dependency(&member, section, entry.name, toml_edit::value(resolved.as_str()))?;
            Ok(format!("Added {} {resolved}{}", entry.name, if entry.dev { " for tests" } else { "" }))
        });
        self.after_member_change(result);
        self.select_named(name);
    }

    fn after_member_change(&mut self, result: Result<String>) {
        match result {
            Ok(done) => {
                let root = self.project.as_ref().map(|project| project.root.clone()).unwrap_or_else(|| self.cwd.clone());
                match validate(&root) {
                    Ok(project) => {
                        self.project = Some(project);
                        self.ok(done);
                    }
                    Err(error) => self.fail(format!("{error:#}")),
                }
            }
            Err(error) => self.fail(format!("{error:#}")),
        }
        self.clamp();
    }

    fn add_inline_dependency(&mut self, name: &str, pairs: &[(&str, Item)]) {
        let Some(member) = self.project.as_ref().and_then(|project| project.members.get(self.member)).map(|member| member.root.clone()) else {
            return;
        };
        let mut table = toml_edit::InlineTable::new();
        for (key, item) in pairs {
            if let Some(value) = item.as_value() {
                table.insert(*key, value.clone());
            }
        }
        let result = manifest::set_dependency(&member, DEPENDENCIES, name, Item::Value(table.into())).map(|()| format!("Added {name}"));
        self.after_member_change(result);
        self.select_named(name);
    }

    fn commit_prompt(&mut self, text: String, next: PromptNext) -> Outcome {
        let text = text.trim().to_owned();
        match next {
            PromptNext::NewProfile => {
                if let Err(error) = configure::validate_name("profile", &text) {
                    self.fail(format!("{error:#}"));
                    return Outcome::Continue;
                }
                let Some(project) = &self.project else { return Outcome::Continue };
                if profile::profile_names(&project.profiles).contains(&text) {
                    self.select_named(&text);
                    self.fail(format!("profile {text} already exists"));
                    return Outcome::Continue;
                }
                let options: Vec<PickOption> = profile::profile_names(&project.profiles)
                    .into_iter()
                    .map(|name| PickOption::new(name.clone(), name, ""))
                    .collect();
                self.mode = Mode::Pick { title: format!("{text} starts from"), options, selected: 0, multi: false, next: PickNext::ProfileInherits { name: text } };
            }
            PromptNext::NewFeature => {
                if let Err(error) = configure::validate_name("feature", &text) {
                    self.fail(format!("{error:#}"));
                    return Outcome::Continue;
                }
                let Some(file) = self.root_file() else { return Outcome::Continue };
                let path = vec!["features".to_owned(), text.clone()];
                self.write(&file, |document| doc::set(document, &path, "default", Some(toml_edit::value(false))), &format!("Added feature {text}"));
                self.select_named(&text);
                self.focus = Focus::Form;
            }
            PromptNext::GitUrl => {
                if text.is_empty() {
                    return Outcome::Continue;
                }
                self.prompt("CMake target to link", "leave empty to use the repository name", PromptNext::GitTarget { url: text });
            }
            PromptNext::GitTarget { url } => {
                let name = url.trim_end_matches('/').rsplit('/').next().unwrap_or("library").trim_end_matches(".git").to_owned();
                let mut pairs = vec![("git", toml_edit::value(url.as_str()))];
                if !text.is_empty() {
                    pairs.push(("targets", doc::string_list(&[text])));
                }
                self.add_inline_dependency(&name, &pairs);
            }
            PromptNext::PathDependency => {
                let Some(member) = self.project.as_ref().and_then(|project| project.members.get(self.member)).map(|member| member.root.clone()) else {
                    return Outcome::Continue;
                };
                let folder = member.join(&text);
                if !folder.join(MANIFEST_NAME).is_file() && !folder.join("CMakeLists.txt").is_file() {
                    self.fail(format!("{} has neither a kiln.toml nor a CMakeLists.txt", folder.display()));
                    return Outcome::Continue;
                }
                let name = manifest::load(&folder)
                    .map(|manifest| manifest.package.name)
                    .unwrap_or_else(|_| folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default());
                self.add_inline_dependency(&name, &[("path", toml_edit::value(text.as_str()))]);
            }
            PromptNext::ToolchainName => {
                if let Err(error) = configure::validate_name("toolchain", &text) {
                    self.fail(format!("{error:#}"));
                    return Outcome::Continue;
                }
                if toolchain::BUILT_IN_NAMES.contains(&text.as_str()) {
                    self.fail(format!("{text} is a built-in compiler name, pick another"));
                    return Outcome::Continue;
                }
                self.prompt("Compiler location", "g++ or clang++, or the folder holding it", PromptNext::ToolchainPath { name: text });
            }
            PromptNext::ToolchainPath { name } => {
                let result = toolchain::detect(Path::new(&text)).and_then(|(entry, version)| {
                    config::add_toolchain(&name, &entry)?;
                    Ok(version)
                });
                match result {
                    Ok(version) => {
                        self.toolchains = toolchain::listings().ok();
                        self.select_named(&name);
                        self.ok(format!("Added toolchain {name}: {version}"));
                    }
                    Err(error) => self.fail(format!("{error:#}")),
                }
            }
            PromptNext::NewProjectName { kind } => {
                let name = (!text.is_empty()).then_some(text);
                if let Some(name) = &name {
                    if let Err(error) = manifest::validate_name(name) {
                        self.fail(format!("{error:#}"));
                        return Outcome::Continue;
                    }
                }
                if kind == "workspace" {
                    return self.create_project(&kind, name, "cpp", &[]);
                }
                let options = vec![PickOption::new("C++", "cpp", ""), PickOption::new("C", "c", "")];
                self.mode = Mode::Pick { title: "Language".to_owned(), options, selected: 0, multi: false, next: PickNext::NewProjectLanguage { kind, name } };
            }
            PromptNext::NewMemberName => {
                if let Err(error) = manifest::validate_name(&text) {
                    self.fail(format!("{error:#}"));
                    return Outcome::Continue;
                }
                let options = vec![
                    PickOption::new("program", "bin", ""),
                    PickOption::new("static library", "lib", ""),
                    PickOption::new("shared library", "shared", ""),
                ];
                self.mode = Mode::Pick { title: format!("What is {text}?"), options, selected: 0, multi: false, next: PickNext::NewMemberKind { name: text } };
            }
        }
        Outcome::Continue
    }

    fn commit_confirm(&mut self, next: Removal) {
        let Some(project) = self.project.clone() else { return };
        let Some(root_file) = self.root_file() else { return };
        match next {
            Removal::Profile(name) => {
                if let Err(error) = configure::check_profile_removal(&project, &name) {
                    self.fail(format!("{error:#}"));
                    return;
                }
                let path = vec!["profile".to_owned(), name.clone()];
                self.write(&root_file, |document| doc::remove_table(document, &path), &format!("Removed profile {name}"));
            }
            Removal::Feature(name) => {
                if let Err(error) = configure::check_feature_removal(&project, &name) {
                    self.fail(format!("{error:#}"));
                    return;
                }
                let path = vec!["features".to_owned(), name.clone()];
                self.write(&root_file, |document| doc::remove_table(document, &path), &format!("Removed feature {name}"));
            }
            Removal::Dependency(name) => {
                let Some(member) = project.members.get(self.member) else { return };
                let result = manifest::remove_dependency(&member.root, &name).and_then(|removed| match removed {
                    Some(_) => Ok(format!("Removed {name}")),
                    None => bail!("{name} is not a dependency"),
                });
                self.after_member_change(result);
            }
            Removal::Toolchain(name) => match config::remove_toolchain(&name) {
                Ok(true) => {
                    self.toolchains = toolchain::listings().ok();
                    self.ok(format!("Removed toolchain {name}"));
                }
                Ok(false) => self.fail(format!("{name} is not a registered toolchain")),
                Err(error) => self.fail(format!("{error:#}")),
            },
        }
        self.clamp();
    }

    fn prompt_new_member(&mut self) {
        self.prompt("New project name", "it is created inside the workspace and added to its members", PromptNext::NewMemberName);
    }

    fn workspace_library_options(&self) -> Vec<PickOption> {
        let Some(project) = &self.project else { return Vec::new() };
        let current = project.members.get(self.member);
        project
            .members
            .iter()
            .filter(|member| member.manifest.package.kind.is_library() && current.is_none_or(|current| current.root != member.root))
            .filter(|member| current.is_none_or(|current| current.manifest.find_dependency(member.name()).is_none()))
            .map(|member| {
                let origin = if member.inherited { "from the extended workspace" } else { "in this workspace" };
                PickOption::new(member.name(), format!("{WORKSPACE_CHOICE}{}", member.name()), format!("project {origin}"))
            })
            .collect()
    }

    fn add_workspace_dependency(&mut self, name: &str) {
        let Some(member) = self.project.as_ref().and_then(|project| project.members.get(self.member)).map(|member| member.root.clone()) else {
            return;
        };
        let mut table = toml_edit::InlineTable::new();
        table.insert("workspace", true.into());
        let result = manifest::set_dependency(&member, DEPENDENCIES, name, toml_edit::Item::Value(table.into()))
            .map(|()| format!("Added {name} from the workspace"));
        self.after_member_change(result);
        self.select_named(name);
    }

    fn add_item(&mut self) -> Outcome {
        match self.tab {
            Tab::Dependencies => {
                let mut options = self.workspace_library_options();
                options.extend(REGISTRY.iter().filter(|entry| !entry.hidden).map(|entry| PickOption::new(entry.name, entry.name, entry.description)));
                options.push(PickOption::new("Git repository...", "git", "any CMake project from git"));
                options.push(PickOption::new("Local folder...", "path", "a kiln library or CMake project on disk"));
                self.mode = Mode::Pick { title: format!("Add a dependency to {}", self.member_name()), options, selected: 0, multi: false, next: PickNext::DependencyKind };
            }
            Tab::Profiles => self.prompt("New profile name", "such as profiling or final", PromptNext::NewProfile),
            Tab::Features => self.prompt("New feature name", "such as logging or tools", PromptNext::NewFeature),
            Tab::Toolchains => self.prompt("Toolchain name", "such as gcc-trunk", PromptNext::ToolchainName),
            Tab::Workspace => self.prompt_new_member(),
            Tab::Overview if self.project.as_ref().is_some_and(|project| project.is_workspace) => self.prompt_new_member(),
            _ => {}
        }
        Outcome::Continue
    }

    fn remove_item(&mut self) {
        let Some(label) = self.list_entries().get(self.list_index).map(|entry| entry.label.clone()) else {
            return;
        };
        let next = match self.tab {
            Tab::Dependencies => {
                let Some((name, _)) = self.dependency_names().into_iter().nth(self.list_index) else { return };
                Removal::Dependency(name)
            }
            Tab::Profiles => Removal::Profile(label.clone()),
            Tab::Features => Removal::Feature(label.clone()),
            Tab::Toolchains => {
                let registered = self.toolchains.as_ref().and_then(|listings| listings.get(self.list_index)).is_some_and(|listing| {
                    listing.location != "PATH" && listing.location != "Visual Studio"
                });
                if !registered {
                    self.fail(format!("{label} is not a registered toolchain, only ones you added can be removed"));
                    return;
                }
                Removal::Toolchain(label.clone())
            }
            _ => return,
        };
        self.mode = Mode::Confirm { message: format!("Remove {label}?"), next };
    }

    fn clear_field(&mut self) {
        if matches!(self.tab, Tab::Overview | Tab::Toolchains) {
            return;
        }
        let Some((fields, location)) = self.form() else { return };
        if let Some(field) = fields.get(self.field_index).copied() {
            self.write_field(field, &location, None);
        }
    }

    fn toggle_dev(&mut self) {
        let Some((name, section)) = self.dependency_names().into_iter().nth(self.list_index) else { return };
        let Some(member) = self.project.as_ref().and_then(|project| project.members.get(self.member)).map(|member| member.root.clone()) else {
            return;
        };
        let other = if section == DEPENDENCIES { DEV_DEPENDENCIES } else { DEPENDENCIES };
        let result = doc::load(&member.join(MANIFEST_NAME)).and_then(|document| {
            let item = doc::get(&document, &[section.to_owned()], &name).cloned().context("the dependency vanished")?;
            manifest::set_dependency(&member, other, &name, item)?;
            Ok(if other == DEV_DEPENDENCIES { format!("{name} is now only for tests") } else { format!("{name} is now a normal dependency") })
        });
        self.after_member_change(result);
        self.select_named(&if other == DEV_DEPENDENCIES { format!("{name} (tests)") } else { name });
    }

    fn action(&mut self, command: &str) -> Outcome {
        let Some(project) = &self.project else {
            return Outcome::Continue;
        };
        let mut args = vec![command.to_owned()];
        if matches!(command, "build" | "run" | "test") {
            args.push("--profile".to_owned());
            args.push(self.action_profile.clone());
            if !self.action_features.is_empty() {
                args.push("-F".to_owned());
                args.push(self.action_features.join(","));
            }
            if let Some(target) = &self.action_target {
                args.push("-p".to_owned());
                args.push(target.clone());
            }
        }
        let root = project.root.clone();
        Outcome::External { args, dir: root.clone(), reload: root }
    }

    fn switch_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.list_index = 0;
        self.field_index = 0;
        self.focus = if tab.has_list() { Focus::List } else { Focus::Form };
        if tab == Tab::Toolchains && self.toolchains.is_none() {
            match toolchain::listings() {
                Ok(listings) => self.toolchains = Some(listings),
                Err(error) => self.fail(format!("{error:#}")),
            }
        }
        self.clamp();
    }

    fn cycle_tab(&mut self, forward: bool) {
        let tabs = self.tabs();
        let index = tabs.iter().position(|tab| *tab == self.tab).unwrap_or(0);
        let next = if forward { (index + 1) % tabs.len() } else { (index + tabs.len() - 1) % tabs.len() };
        self.switch_tab(tabs[next]);
    }

    fn open_member(&mut self, index: usize) {
        if self.project.as_ref().is_none_or(|project| index >= project.members.len()) {
            return;
        }
        self.member = index;
        self.switch_tab(Tab::Project);
        let name = self.member_name();
        self.ok(format!("Editing {name}, [ and ] switch to another project"));
        self.clamp();
    }

    fn cycle_member(&mut self, forward: bool) {
        let Some(project) = &self.project else { return };
        let count = project.members.len();
        if count < 2 {
            return;
        }
        self.member = if forward { (self.member + 1) % count } else { (self.member + count - 1) % count };
        self.list_index = 0;
        self.field_index = 0;
        let name = self.member_name();
        self.ok(format!("Editing {name}"));
        self.clamp();
    }

    fn move_selection(&mut self, down: bool) {
        let count = match self.focus {
            Focus::List => self.list_entries().len(),
            Focus::Form => self.form_rows().len(),
        };
        let index = match self.focus {
            Focus::List => &mut self.list_index,
            Focus::Form => &mut self.field_index,
        };
        if count == 0 {
            return;
        }
        *index = if down { (*index + 1).min(count - 1) } else { index.saturating_sub(1) };
        if self.focus == Focus::List {
            self.field_index = 0;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Outcome::Quit;
        }
        let mode = std::mem::replace(&mut self.mode, Mode::Normal);
        match mode {
            Mode::Normal => self.handle_normal(key),
            Mode::Help => Outcome::Continue,
            Mode::Edit { field, location, mut buffer, mut cursor } => {
                match edit_text(&mut buffer, &mut cursor, key) {
                    TextResult::Commit => self.commit_edit(field, location, buffer),
                    TextResult::Cancel => {}
                    TextResult::Editing => self.mode = Mode::Edit { field, location, buffer, cursor },
                }
                Outcome::Continue
            }
            Mode::Prompt { title, hint, mut buffer, mut cursor, next } => match edit_text(&mut buffer, &mut cursor, key) {
                TextResult::Commit => self.commit_prompt(buffer, next),
                TextResult::Cancel => Outcome::Continue,
                TextResult::Editing => {
                    self.mode = Mode::Prompt { title, hint, buffer, cursor, next };
                    Outcome::Continue
                }
            },
            Mode::Pick { title, mut options, mut selected, multi, next } => match key.code {
                KeyCode::Esc => Outcome::Continue,
                KeyCode::Enter => self.commit_pick(options, selected, next),
                code => {
                    match code {
                        KeyCode::Up | KeyCode::Char('k') => selected = selected.saturating_sub(1),
                        KeyCode::Down | KeyCode::Char('j') => selected = (selected + 1).min(options.len().saturating_sub(1)),
                        KeyCode::Home => selected = 0,
                        KeyCode::End => selected = options.len().saturating_sub(1),
                        KeyCode::PageUp => selected = selected.saturating_sub(10),
                        KeyCode::PageDown => selected = (selected + 10).min(options.len().saturating_sub(1)),
                        KeyCode::Char(' ') if multi => {
                            if let Some(option) = options.get_mut(selected) {
                                option.checked = !option.checked;
                            }
                        }
                        _ => {}
                    }
                    self.mode = Mode::Pick { title, options, selected, multi, next };
                    Outcome::Continue
                }
            },
            Mode::Confirm { message, next } => {
                match key.code {
                    KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => self.commit_confirm(next),
                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {}
                    _ => self.mode = Mode::Confirm { message, next },
                }
                Outcome::Continue
            }
        }
    }

    fn handle_normal(&mut self, key: KeyEvent) -> Outcome {
        if self.project.is_none() {
            return match key.code {
                KeyCode::Char('q') | KeyCode::Esc => Outcome::Quit,
                KeyCode::Char('n') | KeyCode::Char('i') | KeyCode::Enter => {
                    let init = key.code == KeyCode::Char('i');
                    let options = vec![
                        PickOption::new("Program", "bin", "an executable"),
                        PickOption::new("Static library", "lib", ""),
                        PickOption::new("Shared library", "shared", "a DLL or .so"),
                        PickOption::new("Workspace", "workspace", "several projects built together"),
                    ];
                    if init {
                        self.message = Some(("leave the name empty to set up this folder".to_owned(), false));
                    }
                    self.mode = Mode::Pick { title: "What do you want to make?".to_owned(), options, selected: 0, multi: false, next: PickNext::NewProjectKind };
                    Outcome::Continue
                }
                _ => Outcome::Continue,
            };
        }
        self.message = None;
        match key.code {
            KeyCode::Char('q') => return Outcome::Quit,
            KeyCode::Esc => {
                if self.focus == Focus::Form && self.tab.has_list() {
                    self.focus = Focus::List;
                }
            }
            KeyCode::Tab => self.cycle_tab(true),
            KeyCode::BackTab => self.cycle_tab(false),
            KeyCode::Char(digit @ '1'..='9') => {
                let tabs = self.tabs();
                if let Some(tab) = tabs.get(digit as usize - '1' as usize) {
                    self.switch_tab(*tab);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(false),
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(true),
            KeyCode::Left | KeyCode::Char('h') if self.tab.has_list() => self.focus = Focus::List,
            KeyCode::Right | KeyCode::Char('l') if self.tab.has_list() => {
                if !self.form_rows().is_empty() {
                    self.focus = Focus::Form;
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') if self.tab == Tab::Workspace && self.focus == Focus::List => self.open_member(self.list_index),
            KeyCode::Enter | KeyCode::Char(' ') => {
                if self.focus == Focus::List && self.tab.has_list() {
                    if !self.form_rows().is_empty() {
                        self.focus = Focus::Form;
                    }
                } else {
                    self.activate_field();
                }
            }
            KeyCode::Char('a') => return self.add_item(),
            KeyCode::Char('d') if self.focus == Focus::List => self.remove_item(),
            KeyCode::Delete | KeyCode::Char('x') if self.focus == Focus::Form => self.clear_field(),
            KeyCode::Char('v') if self.tab == Tab::Dependencies => self.toggle_dev(),
            KeyCode::Char('[') => self.cycle_member(false),
            KeyCode::Char(']') => self.cycle_member(true),
            KeyCode::Char('b') => return self.action("build"),
            KeyCode::Char('r') => return self.action("run"),
            KeyCode::Char('t') => return self.action("test"),
            KeyCode::Char('f') => return self.action("fmt"),
            KeyCode::Char('u') => return self.action("update"),
            KeyCode::Char('?') => self.mode = Mode::Help,
            _ => {}
        }
        Outcome::Continue
    }
}

enum TextResult {
    Editing,
    Commit,
    Cancel,
}

fn byte_index(text: &str, chars: usize) -> usize {
    text.char_indices().nth(chars).map_or(text.len(), |(index, _)| index)
}

fn edit_text(buffer: &mut String, cursor: &mut usize, key: KeyEvent) -> TextResult {
    let length = buffer.chars().count();
    match key.code {
        KeyCode::Enter => return TextResult::Commit,
        KeyCode::Esc => return TextResult::Cancel,
        KeyCode::Char(c) => {
            buffer.insert(byte_index(buffer, *cursor), c);
            *cursor += 1;
        }
        KeyCode::Backspace if *cursor > 0 => {
            *cursor -= 1;
            buffer.remove(byte_index(buffer, *cursor));
        }
        KeyCode::Delete if *cursor < length => {
            buffer.remove(byte_index(buffer, *cursor));
        }
        KeyCode::Left => *cursor = cursor.saturating_sub(1),
        KeyCode::Right => *cursor = (*cursor + 1).min(length),
        KeyCode::Home => *cursor = 0,
        KeyCode::End => *cursor = length,
        _ => {}
    }
    TextResult::Editing
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn screen(app: &App, width: u16, height: u16) -> String {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw::draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol().to_owned()).collect::<String>().trim_end().to_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn press(app: &mut App, codes: &[KeyCode]) {
        for code in codes {
            assert!(matches!(app.handle_key(key(*code)), Outcome::Continue));
        }
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, &[KeyCode::Char(c)]);
        }
    }

    fn temp_project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kiln-tui-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join(MANIFEST_NAME), "[package]\nname = \"demo\"\nstd = 23\n\n[dependencies]\n").unwrap();
        fs::write(dir.join("src/main.cpp"), "int main() {}\n").unwrap();
        dir
    }

    #[test]
    fn renders_every_tab() {
        let dir = temp_project("render");
        let manifest = "[package]
name = \"demo\"
std = 23

[dependencies]
fmt = \"12.2.1\"

[profile.fast]
inherits = \"release\"
lto = true
suffix = \"-Fast\"

[features.logging]
default = [\"debug\"]
defines = [\"APP_LOGGING\"]
description = \"verbose logs\"
";
        fs::write(dir.join(MANIFEST_NAME), manifest).unwrap();
        let mut app = App::new(&dir);
        for tab in app.tabs() {
            app.switch_tab(tab);
            if tab.has_list() {
                app.list_index = app.list_entries().len().saturating_sub(1);
                app.focus = Focus::Form;
            }
            let text = screen(&app, 110, 30);
            assert!(text.contains(tab.title()), "{text}");
            if std::env::var_os("KILN_SHOW_UI").is_some() {
                println!("{text}\n");
            }
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn adds_a_profile_and_changes_its_settings() {
        let dir = temp_project("profile");
        let mut app = App::new(&dir);
        app.switch_tab(Tab::Profiles);
        press(&mut app, &[KeyCode::Char('a')]);
        type_text(&mut app, "fast");
        press(&mut app, &[KeyCode::Enter, KeyCode::Down, KeyCode::Enter]);
        let text = fs::read_to_string(dir.join(MANIFEST_NAME)).unwrap();
        assert!(text.contains("[profile.fast]\ninherits = \"release\""), "{text}");
        assert_eq!(app.list_entries()[app.list_index].label, "fast");

        press(&mut app, &[KeyCode::Right, KeyCode::Down, KeyCode::Down, KeyCode::Down, KeyCode::Enter]);
        assert!(fs::read_to_string(dir.join(MANIFEST_NAME)).unwrap().contains("lto = true"));
        press(&mut app, &[KeyCode::Char('x')]);
        assert!(!fs::read_to_string(dir.join(MANIFEST_NAME)).unwrap().contains("lto"));
        assert!(screen(&app, 110, 30).contains("Profile fast"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn edits_lists_and_rejects_invalid_values() {
        let dir = temp_project("lists");
        let mut app = App::new(&dir);
        app.switch_tab(Tab::Build);
        press(&mut app, &[KeyCode::Right]);
        let defines = app.form().unwrap().0.iter().position(|field| field.key == "defines").unwrap();
        for _ in 0..defines {
            press(&mut app, &[KeyCode::Down]);
        }
        press(&mut app, &[KeyCode::Enter]);
        type_text(&mut app, "APP_A, LEVEL=2");
        press(&mut app, &[KeyCode::Enter]);
        assert!(fs::read_to_string(dir.join(MANIFEST_NAME)).unwrap().contains("defines = [\"APP_A\", \"LEVEL=2\"]"));

        app.switch_tab(Tab::Project);
        let standard = app.form().unwrap().0.iter().position(|field| field.key == "std").unwrap();
        app.field_index = standard;
        let before = fs::read_to_string(dir.join(MANIFEST_NAME)).unwrap();
        app.write_field(schema::PACKAGE_FIELDS[standard], &app.form().unwrap().1, Some(toml_edit::value(19)));
        assert_eq!(fs::read_to_string(dir.join(MANIFEST_NAME)).unwrap(), before);
        assert!(app.message.as_ref().is_some_and(|(text, error)| *error && text.contains("not saved")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn features_get_defaults_and_cannot_be_removed_while_used() {
        let dir = temp_project("features");
        let mut app = App::new(&dir);
        app.switch_tab(Tab::Features);
        press(&mut app, &[KeyCode::Char('a')]);
        type_text(&mut app, "logging");
        press(&mut app, &[KeyCode::Enter]);
        assert_eq!(app.focus, Focus::Form);
        press(&mut app, &[KeyCode::Enter, KeyCode::Down, KeyCode::Down, KeyCode::Enter, KeyCode::Char(' '), KeyCode::Enter]);
        let text = fs::read_to_string(dir.join(MANIFEST_NAME)).unwrap();
        assert!(text.contains("[features.logging]\ndefault = [\"debug\"]"), "{text}");

        app.switch_tab(Tab::Profiles);
        app.list_index = 1;
        app.focus = Focus::Form;
        let features = app.form().unwrap().0.iter().position(|field| field.key == "features").unwrap();
        app.field_index = features;
        press(&mut app, &[KeyCode::Enter, KeyCode::Char(' '), KeyCode::Enter]);
        assert!(fs::read_to_string(dir.join(MANIFEST_NAME)).unwrap().contains("features = [\"logging\"]"));

        app.switch_tab(Tab::Features);
        press(&mut app, &[KeyCode::Char('d'), KeyCode::Char('y')]);
        assert!(app.message.as_ref().is_some_and(|(text, error)| *error && text.contains("still used")));
        assert!(fs::read_to_string(dir.join(MANIFEST_NAME)).unwrap().contains("[features.logging]"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn picks_components_of_a_built_in_library() {
        let dir = temp_project("components");
        fs::write(dir.join(MANIFEST_NAME), "[package]\nname = \"demo\"\n\n[dependencies]\nimgui = \"1.93.1\"\n").unwrap();
        let mut app = App::new(&dir);
        app.switch_tab(Tab::Dependencies);
        app.focus = Focus::Form;
        app.field_index = app.form().unwrap().0.iter().position(|field| field.key == "components").unwrap();
        press(&mut app, &[KeyCode::Enter]);
        assert!(screen(&app, 110, 30).contains("the docking branch"));
        press(&mut app, &[KeyCode::Char(' '), KeyCode::Down, KeyCode::Char(' '), KeyCode::Enter]);
        let text = fs::read_to_string(dir.join(MANIFEST_NAME)).unwrap();
        assert!(text.contains("imgui = { version = \"1.93.1\", components = [\"docking\", \"glfw\"] }"), "{text}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn empty_workspace_opens_and_offers_a_first_project() {
        let dir = std::env::temp_dir().join(format!("kiln-tui-empty-workspace-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(MANIFEST_NAME), "[workspace]\nmembers = []\n").unwrap();
        let mut app = App::new(&dir);
        assert_eq!(app.tab, Tab::Workspace);
        assert_eq!(app.tabs(), [Tab::Overview, Tab::Profiles, Tab::Features, Tab::Toolchains, Tab::Workspace]);
        let text = screen(&app, 110, 30);
        assert!(text.contains("No projects yet. Press a to") && text.contains("Default program"), "{text}");
        press(&mut app, &[KeyCode::Char('a')]);
        type_text(&mut app, "chip8");
        let mut outcome = app.handle_key(key(KeyCode::Enter));
        while matches!(outcome, Outcome::Continue) && !matches!(app.mode, Mode::Normal) {
            outcome = app.handle_key(key(KeyCode::Enter));
        }
        match outcome {
            Outcome::External { args, .. } => assert_eq!(&args[..2], ["new", "chip8"]),
            _ => panic!("creating the first project should hand off to kiln new"),
        }

        fs::write(dir.join(MANIFEST_NAME), "[workspace\n").unwrap();
        let app = App::new(&dir);
        let text = screen(&app, 110, 30);
        assert!(text.contains("could not be loaded") && !text.contains("no kiln.toml here"), "{text}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn overview_adds_projects_and_dependencies_offer_workspace_libraries() {
        let dir = std::env::temp_dir().join(format!("kiln-tui-workspace-libs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for (name, kind) in [("emulator", "lib"), ("app", "bin")] {
            fs::create_dir_all(dir.join(name).join("src")).unwrap();
            fs::write(dir.join(name).join(MANIFEST_NAME), format!("[package]\nname = \"{name}\"\nkind = \"{kind}\"\n\n[dependencies]\n")).unwrap();
        }
        fs::write(dir.join(MANIFEST_NAME), "[workspace]\nmembers = [\"emulator\", \"app\"]\n").unwrap();
        let mut app = App::new(&dir);
        assert_eq!(app.tab, Tab::Overview);
        assert!(screen(&app, 110, 30).contains("Press a to add a project."));
        press(&mut app, &[KeyCode::Char('a')]);
        type_text(&mut app, "tools");
        press(&mut app, &[KeyCode::Enter]);
        match app.handle_key(key(KeyCode::Enter)) {
            Outcome::External { args, .. } => assert_eq!(args, ["new", "tools"]),
            _ => panic!("adding a project from the overview should hand off to kiln new"),
        }

        app.switch_tab(Tab::Dependencies);
        app.member = 1;
        press(&mut app, &[KeyCode::Char('a')]);
        assert!(screen(&app, 110, 30).contains("project in this workspace"));
        press(&mut app, &[KeyCode::Enter]);
        let text = fs::read_to_string(dir.join("app").join(MANIFEST_NAME)).unwrap();
        assert!(text.contains("emulator = { workspace = true }"), "{text}");
        press(&mut app, &[KeyCode::Char('a')]);
        assert!(!screen(&app, 110, 30).contains("project in this workspace"), "a library already linked is not offered again");
        press(&mut app, &[KeyCode::Esc]);

        app.switch_tab(Tab::Workspace);
        press(&mut app, &[KeyCode::Right]);
        assert_eq!((app.tab, app.focus), (Tab::Workspace, Focus::Form));
        press(&mut app, &[KeyCode::Left, KeyCode::Down, KeyCode::Enter]);
        assert_eq!((app.tab, app.member), (Tab::Project, 1));
        assert!(screen(&app, 110, 30).contains("editing app"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn welcome_screen_offers_a_new_project() {
        let dir = std::env::temp_dir().join(format!("kiln-tui-empty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut app = App::new(&dir);
        assert!(screen(&app, 100, 24).contains("There is no kiln.toml here yet."));
        press(&mut app, &[KeyCode::Char('n'), KeyCode::Enter]);
        type_text(&mut app, "game");
        press(&mut app, &[KeyCode::Enter, KeyCode::Enter, KeyCode::Char(' ')]);
        match app.handle_key(key(KeyCode::Enter)) {
            Outcome::External { args, reload, .. } => {
                assert_eq!(args, ["new", "game", "--with", "raylib"]);
                assert_eq!(reload, dir.join("game"));
            }
            _ => panic!("the wizard should hand off to kiln new"),
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn text_editing_handles_cursor_moves() {
        let mut buffer = "ac".to_owned();
        let mut cursor = 1;
        edit_text(&mut buffer, &mut cursor, key(KeyCode::Char('b')));
        assert_eq!((buffer.as_str(), cursor), ("abc", 2));
        edit_text(&mut buffer, &mut cursor, key(KeyCode::End));
        edit_text(&mut buffer, &mut cursor, key(KeyCode::Backspace));
        assert_eq!(buffer, "ab");
        edit_text(&mut buffer, &mut cursor, key(KeyCode::Home));
        edit_text(&mut buffer, &mut cursor, key(KeyCode::Delete));
        assert_eq!(buffer, "b");
        assert!(matches!(edit_text(&mut buffer, &mut cursor, key(KeyCode::Enter)), TextResult::Commit));
    }
}
