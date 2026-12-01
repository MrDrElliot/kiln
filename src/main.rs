mod builder;
mod cmake_gen;
mod codegen;
mod commands;
mod configure;
mod config;
mod fetch;
mod manifest;
mod msvc;
mod postbuild;
mod profile;
mod project;
mod registry;
mod report;
mod resolve;
mod scaffold;
mod sources;
mod toolchain;
mod tui;
mod ui;
mod warnings;

use anyhow::Result;
use builder::BuildOptions;
use clap::{Parser, Subcommand};
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "kiln", version, about = "Cargo-style project manager for C and C++")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Create a new project in a new folder")]
    New {
        name: String,
        #[command(flatten)]
        options: scaffold::NewOptions,
    },
    #[command(about = "Create a project in the current folder")]
    Init {
        #[arg(long, help = "Project name (defaults to the folder name)")]
        name: Option<String>,
        #[command(flatten)]
        options: scaffold::NewOptions,
    },
    #[command(about = "Add a dependency to kiln.toml")]
    Add(commands::AddArgs),
    #[command(alias = "rm", about = "Remove a dependency from kiln.toml")]
    Remove { name: String },
    #[command(alias = "b", about = "Compile the project")]
    Build {
        #[command(flatten)]
        options: BuildOptions,
    },
    #[command(alias = "r", about = "Build and run the project's executable")]
    Run {
        #[command(flatten)]
        options: BuildOptions,
        #[arg(last = true, help = "Arguments passed to the program after --")]
        args: Vec<String>,
    },
    #[command(alias = "t", about = "Build and run every test program in tests/")]
    Test {
        #[arg(help = "Only run tests whose file name contains this")]
        filter: Option<String>,
        #[command(flatten)]
        options: BuildOptions,
        #[arg(last = true, help = "Arguments passed to each test program after --")]
        args: Vec<String>,
    },
    #[command(about = "Format src/, include/ and tests/ with clang-format")]
    Fmt {
        #[arg(long, help = "Only report files that need formatting")]
        check: bool,
    },
    #[command(about = "Delete the target folder")]
    Clean,
    #[command(about = "Show the libraries kiln knows by name")]
    List {
        #[arg(long, help = "Print the list as JSON for editors and scripts")]
        json: bool,
    },
    #[command(about = "Move built-in dependencies to their newest release")]
    Update { name: Option<String> },
    #[command(about = "List, add or remove compilers, such as a GCC trunk build")]
    Toolchain {
        #[command(subcommand)]
        action: commands::ToolchainAction,
    },
    #[command(about = "Show the projects, profiles and features of this project or workspace")]
    Info {
        #[command(flatten)]
        options: BuildOptions,
        #[arg(long, help = "Print the details as JSON for editors and scripts")]
        json: bool,
    },
    #[command(about = "List, add, change or remove build profiles")]
    Profile {
        #[command(subcommand)]
        action: configure::ProfileAction,
    },
    #[command(about = "List, add, change or remove features")]
    Feature {
        #[command(subcommand)]
        action: configure::FeatureAction,
    },
    #[command(alias = "config", about = "Set up and change projects in an interactive terminal interface")]
    Ui,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(error) => {
            ui::error(&format!("{error:#}"));
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode> {
    let cwd = std::env::current_dir()?;
    match cli.command {
        Command::New { name, options } => scaffold::new_project(&cwd, &name, &options)?,
        Command::Init { name, options } => scaffold::init_project(&cwd, name.as_deref(), &options)?,
        Command::Add(args) => commands::add(&cwd, &args)?,
        Command::Remove { name } => commands::remove(&cwd, &name)?,
        Command::Build { options } => commands::build(&cwd, &options)?,
        Command::Run { options, args } => return commands::run(&cwd, &options, &args),
        Command::Test { filter, options, args } => return commands::test(&cwd, &options, filter.as_deref(), &args),
        Command::Fmt { check } => return commands::fmt(&cwd, check),
        Command::Clean => commands::clean(&cwd)?,
        Command::List { json: true } => println!("{}", report::libraries()?),
        Command::List { json: false } => commands::list(),
        Command::Update { name } => commands::update(&cwd, name.as_deref())?,
        Command::Toolchain { action } => commands::toolchain(&action)?,
        Command::Info { options, json: true } => println!("{}", report::info(&cwd, &options)?),
        Command::Info { options, json: false } => commands::info(&cwd, &options)?,
        Command::Profile { action } => configure::profile(&cwd, &action)?,
        Command::Feature { action } => configure::feature(&cwd, &action)?,
        Command::Ui => tui::run(&cwd)?,
    }
    Ok(ExitCode::SUCCESS)
}
