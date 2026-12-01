mod builder;
mod cmake_gen;
mod commands;
mod fetch;
mod manifest;
mod msvc;
mod registry;
mod resolve;
mod scaffold;
mod ui;

use anyhow::Result;
use builder::Profile;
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
        #[arg(short, long, help = "Build with optimizations")]
        release: bool,
    },
    #[command(alias = "r", about = "Build and run the project's executable")]
    Run {
        #[arg(short, long, help = "Build with optimizations")]
        release: bool,
        #[arg(last = true, help = "Arguments passed to the program after --")]
        args: Vec<String>,
    },
    #[command(alias = "t", about = "Build and run every test program in tests/")]
    Test {
        #[arg(help = "Only run tests whose file name contains this")]
        filter: Option<String>,
        #[arg(short, long, help = "Build with optimizations")]
        release: bool,
        #[arg(last = true, help = "Arguments passed to each test program after --")]
        args: Vec<String>,
    },
    #[command(about = "Delete the target folder")]
    Clean,
    #[command(about = "Show the libraries kiln knows by name")]
    List,
    #[command(about = "Move built-in dependencies to their newest release")]
    Update { name: Option<String> },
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
        Command::Build { release } => commands::build(&cwd, Profile::from_release(release))?,
        Command::Run { release, args } => return commands::run(&cwd, Profile::from_release(release), &args),
        Command::Test { filter, release, args } => {
            return commands::test(&cwd, Profile::from_release(release), filter.as_deref(), &args)
        }
        Command::Clean => commands::clean(&cwd)?,
        Command::List => commands::list(),
        Command::Update { name } => commands::update(&cwd, name.as_deref())?,
    }
    Ok(ExitCode::SUCCESS)
}
