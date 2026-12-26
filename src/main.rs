#![allow(clippy::result_large_err)]

use clap::{Parser, Subcommand};
use lust::guide::{guide_human, guide_json};
use std::path::PathBuf;
use std::process::ExitCode;

mod cli;
mod lsp_server;
mod mcp_server;

#[derive(Parser)]
#[command(name = "lust", version, about = "Lust: a Rust-native agentic Lisp", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Parse, macro-expand, type-check, and rustc-check a program
    Check {
        file: PathBuf,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        frontend_only: bool,
    },
    /// Print macro-expanded Lust source
    Expand {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Emit generated Rust source
    Emit {
        file: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Export pub Lust items as pub Rust items for library crates
        #[arg(long)]
        lib: bool,
        #[arg(long)]
        json: bool,
    },
    /// Build a native binary or Rust library through rustc
    Build {
        file: PathBuf,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long)]
        release: bool,
        /// Build a linkable Rust library (.rlib) exporting pub items
        #[arg(long)]
        lib: bool,
        #[arg(long)]
        json: bool,
    },
    /// Build and run a program
    Run {
        file: PathBuf,
        #[arg(long)]
        release: bool,
        #[arg(long)]
        json: bool,
        /// Arguments passed to the program, given after --
        #[arg(last = true)]
        program_args: Vec<String>,
    },
    /// Check or apply canonical formatting
    Fmt {
        file: PathBuf,
        #[arg(long)]
        check: bool,
        #[arg(long)]
        write: bool,
        #[arg(long)]
        json: bool,
    },
    /// Apply mechanical parser repairs, then report remaining diagnostics
    Fix {
        file: PathBuf,
        #[arg(long)]
        dry_run: bool,
        /// Also apply manual-review backend suggestions (for example clone insertion)
        #[arg(long)]
        apply_reviewed: bool,
        /// Apply only the named fix id, including a manual-review fix
        #[arg(long)]
        fix_id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Emit the resolved symbol and reference graph as structured JSON
    Inspect {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Apply a transactional JSON patch document to a source file
    Patch {
        file: PathBuf,
        /// Patch document path; omit or pass - to read from stdin
        #[arg(long)]
        ops: Option<PathBuf>,
        /// Validate and report without writing the file
        #[arg(long)]
        dry_run: bool,
        /// Refuse to write when the patched source has error diagnostics
        #[arg(long)]
        require_clean: bool,
        /// Skip rustc validation of the patched source
        #[arg(long)]
        frontend_only: bool,
        #[arg(long)]
        json: bool,
    },
    /// Start an interactive Lust REPL compiling forms against a warm session
    Repl {
        /// Optional .lust file to preload before prompting
        #[arg(long)]
        load: Option<PathBuf>,
        /// Emit one schemaVersion=1 JSON object per evaluated form
        #[arg(long)]
        json: bool,
    },
    /// Discover and execute (deftest ...) and fenced ```lust doc-test suites
    Test {
        /// File or directory to test (defaults to current directory)
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Only execute tests whose names contain this substring
        #[arg(long)]
        filter: Option<String>,
        /// Deterministic base seed for property-based test helpers (LUST_PROP_SEED)
        #[arg(long)]
        seed: Option<u64>,
        /// Skip fenced ```lust doc-tests extracted from comments
        #[arg(long)]
        no_doc: bool,
        #[arg(long)]
        json: bool,
    },
    /// Inspect, prune, clear, export, or import the compiler cache
    Cache {
        /// status | prune | clear | export | import (defaults to status)
        #[arg(default_value = "status")]
        action: String,
        /// Bundle file path for export or import
        bundle: Option<PathBuf>,
        /// Override the cache directory (defaults to LUST_CACHE_DIR or target/lust/.lust-cache)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Maximum entries to retain when running prune
        #[arg(long)]
        max_entries: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Run a Language Server Protocol (LSP) server over stdio
    Lsp,
    /// Run a Model Context Protocol server over stdio
    Mcp,
    /// Emit the versioned language guide for humans or agents
    Guide {
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::Check {
            file,
            json,
            frontend_only,
        } => cli::check_command(&file, json, frontend_only),
        Commands::Expand { file, json } => cli::expand_command(&file, json),
        Commands::Emit {
            file,
            output,
            lib,
            json,
        } => cli::emit_command(&file, output.as_deref(), lib, json),
        Commands::Build {
            file,
            output,
            release,
            lib,
            json,
        } => cli::build_command(&file, output.as_deref(), release, lib, json),
        Commands::Run {
            file,
            release,
            json,
            program_args,
        } => cli::run_command(&file, release, json, &program_args),
        Commands::Fmt {
            file,
            check,
            write,
            json,
        } => cli::fmt_command(&file, check, write, json),
        Commands::Fix {
            file,
            dry_run,
            apply_reviewed,
            fix_id,
            json,
        } => cli::fix::fix_command(&file, dry_run, apply_reviewed, fix_id.as_deref(), json),
        Commands::Inspect { file, json } => cli::inspect_command(&file, json),
        Commands::Patch {
            file,
            ops,
            dry_run,
            require_clean,
            frontend_only,
            json,
        } => cli::patch::patch_command(
            &file,
            ops.as_deref(),
            dry_run,
            require_clean,
            frontend_only,
            json,
        ),
        Commands::Repl { load, json } => cli::repl::repl_command(load.as_deref(), json),
        Commands::Test {
            path,
            filter,
            seed,
            no_doc,
            json,
        } => cli::test::test_command(&path, filter.as_deref(), seed, no_doc, json),
        Commands::Cache {
            action,
            bundle,
            dir,
            max_entries,
            json,
        } => cli::cache_command(
            &action,
            bundle.as_deref(),
            dir.as_deref(),
            max_entries,
            json,
        ),
        Commands::Lsp => lsp_server::serve(),
        Commands::Mcp => mcp_server::serve(),
        Commands::Guide { json } => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&guide_json()).expect("guide serializes")
                );
            } else {
                print!("{}", guide_human());
            }
            ExitCode::SUCCESS
        }
    }
}
