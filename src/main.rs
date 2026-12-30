#![allow(clippy::result_large_err)]

use clap::{Args, Parser, Subcommand};
use lust::guide::guide_human;
use std::path::PathBuf;
use std::process::ExitCode;

mod cli;
mod lsp_server;
mod mcp_server;

#[derive(Parser)]
#[command(name = "lust", version, about = "lust❤️‍🔥: a Rust-native agentic Lisp", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Args)]
struct CheckArgs {
    file: PathBuf,
    /// Target triple (for example wasm32-unknown-unknown)
    #[arg(long)]
    target: Option<String>,
    /// Check only the named member when targeting a [workspace]
    #[arg(long)]
    member: Option<String>,
    #[arg(long)]
    json: bool,
    /// Stop after Lust frontend checking (skip rustc validation)
    #[arg(long)]
    frontend_only: bool,
    /// Omit warnings and notes from check diagnostics
    #[arg(long)]
    errors_only: bool,
    /// Cap serialized JSON output size in bytes (adds truncated/omittedCount/nextCursor)
    #[arg(long)]
    max_bytes: Option<usize>,
    /// Starting offset for paginated JSON slices
    #[arg(long)]
    cursor: Option<usize>,
}

#[derive(Args)]
struct EmitArgs {
    file: PathBuf,
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Write a schemaVersion=1 .rs -> .lust source map JSON file
    #[arg(long)]
    source_map: Option<PathBuf>,
    /// Target triple (for example wasm32-unknown-unknown)
    #[arg(long)]
    target: Option<String>,
    /// Export pub Lust items as pub Rust items for library crates
    #[arg(long)]
    lib: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct BuildArgs {
    file: PathBuf,
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Write a schemaVersion=1 .rs -> .lust source map JSON file
    #[arg(long)]
    source_map: Option<PathBuf>,
    /// Target triple (for example wasm32-unknown-unknown)
    #[arg(long)]
    target: Option<String>,
    /// Build only the named member when targeting a [workspace]
    #[arg(long)]
    member: Option<String>,
    #[arg(long)]
    release: bool,
    /// Force the dev profile: fast iteration codegen even when lust.toml pins release = true
    #[arg(long, conflicts_with = "release")]
    dev: bool,
    /// Build a linkable Rust library (.rlib) exporting pub items
    #[arg(long)]
    lib: bool,
    /// Emit a self-contained browser bundle (index.html, loader.js, .lustmap.json, wasm)
    #[arg(long)]
    web: bool,
    /// Production web bundle: omit .lustmap.json and precompress the wasm (.br/.gz) when compressors are installed
    #[arg(long, requires = "web")]
    prod: bool,
    /// Enforce optional [web].max_wasm_bytes and [web].max_wasm_br_bytes ceilings from lust.toml
    #[arg(long, requires = "web")]
    verify_budgets: bool,
    /// Require lust.lock and the Cargo.lock seed to match the resolved graph exactly
    #[arg(long)]
    locked: bool,
    /// Link the root binary against cached lust_prelude, lust_runtime, and sibling .rlib artifacts
    #[arg(long)]
    separate: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct RunArgs {
    file: PathBuf,
    #[arg(long)]
    release: bool,
    /// Force the dev profile: fast iteration codegen even when lust.toml pins release = true
    #[arg(long, conflicts_with = "release")]
    dev: bool,
    /// Automatically remap Rust panic/stack frames on stderr to .lust:LINE:COL
    #[arg(long)]
    map_trace: bool,
    #[arg(long)]
    json: bool,
    /// Arguments passed to the program, given after --
    #[arg(last = true)]
    program_args: Vec<String>,
}

#[derive(Args)]
struct FmtArgs {
    /// File, directory, or `-` for stdin (defaults to stdin when --stdin is set)
    file: Option<PathBuf>,
    #[arg(long)]
    check: bool,
    #[arg(long)]
    write: bool,
    /// Read Lust source from stdin and write formatted output to stdout
    #[arg(long)]
    stdin: bool,
    /// Optional UTF-8 byte range `START:END` (or `START..END`) to format
    #[arg(long)]
    range: Option<String>,
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct FixArgs {
    file: PathBuf,
    #[arg(long)]
    dry_run: bool,
    /// Also apply manual-review backend suggestions (for example clone insertion)
    #[arg(long)]
    apply_reviewed: bool,
    /// Apply only the named fix id, including a manual-review fix
    #[arg(long)]
    fix_id: Option<String>,
    /// Apply an ownershipHints fixId directly through the transactional patch engine
    #[arg(long)]
    hint: Option<String>,
    /// Optional owning function id (e.g. function/main) to disambiguate --hint
    #[arg(long)]
    function: Option<String>,
    /// Apply all non-overlapping safe ownership hints transactionally
    #[arg(long)]
    all_hints: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct InspectArgs {
    file: PathBuf,
    /// Top-level definitions, signatures, effects, and hints (omits raw references)
    #[arg(long)]
    summary: bool,
    /// Omit the references array
    #[arg(long)]
    no_refs: bool,
    /// Filter definitions by kind (e.g. function, struct, enum, trait)
    #[arg(long)]
    kind: Option<String>,
    /// Filter definitions and references by file path substring
    #[arg(long)]
    file_filter: Option<String>,
    /// Filter to a single symbol by id, persistentId, or name
    #[arg(long)]
    symbol: Option<String>,
    /// Return definitions that call the given id, persistentId, or name
    #[arg(long)]
    callers: Option<String>,
    /// Return definitions called by the given id, persistentId, or name
    #[arg(long)]
    callees: Option<String>,
    /// Return only inferred effects
    #[arg(long)]
    effects_only: bool,
    /// Return only ownershipHints
    #[arg(long)]
    hints_only: bool,
    /// Cap definitions/references arrays to N items (reports total/truncated)
    #[arg(long)]
    max_items: Option<usize>,
    /// Cap serialized JSON output size in bytes (adds truncated/omittedCount/nextCursor)
    #[arg(long)]
    max_bytes: Option<usize>,
    /// Starting offset for paginated JSON slices
    #[arg(long)]
    cursor: Option<usize>,
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct PatchArgs {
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
}

#[derive(Args)]
struct TestArgs {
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
    /// Target triple (for example wasm32-unknown-unknown)
    #[arg(long)]
    target: Option<String>,
    /// Test only the named member when targeting a [workspace]
    #[arg(long)]
    member: Option<String>,
    /// Run discovered test files in parallel (defaults to CPU count)
    #[arg(long)]
    parallel: bool,
    /// Maximum parallel test worker threads
    #[arg(long)]
    jobs: Option<usize>,
    /// Compile tests in release mode and measure best-of-N duration
    #[arg(long)]
    bench: bool,
    /// Number of iterations per test file in --bench mode
    #[arg(long, default_value_t = 5)]
    bench_iters: usize,
    /// Verify test stdout against snapshot files under __snapshots__/
    #[arg(long)]
    snapshot: bool,
    /// Create or update snapshot files under __snapshots__/
    #[arg(long)]
    update_snapshots: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct RegistryArgs {
    /// index | fetch
    action: String,
    /// Local registry directory (for `index`) or URL/path (for `fetch`)
    dir: String,
    /// Write generated/fetched index.json atomically to this path
    #[arg(short, long)]
    output: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct CacheArgs {
    /// status | stats | prune | clear | export | import (defaults to status)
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
}

#[derive(Args)]
struct WatchArgs {
    #[arg(default_value = ".")]
    path: PathBuf,
    /// Run `lust test` instead of `lust check` on each change
    #[arg(long)]
    test: bool,
    /// Poll interval in milliseconds
    #[arg(long, default_value_t = 300)]
    interval_ms: u64,
    /// Run a single check/test pass and exit (useful for CI/tests)
    #[arg(long)]
    once: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct SchemaArgs {
    /// Optional command name (check | inspect | patch | fix | test | explain | guide)
    command: Option<String>,
    /// Write <command>.schema.json files into this directory
    #[arg(long)]
    write_dir: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct GuideArgs {
    /// Optional top-level section name (e.g. grammar, forms, types, patching, mcp)
    #[arg(long)]
    section: Option<String>,
    /// Case-insensitive term lookup across grammar, forms, types, patching, and diagnostics
    #[arg(long)]
    lookup: Option<String>,
    /// Cap serialized JSON output size in bytes (adds truncated/omittedCount/nextCursor)
    #[arg(long)]
    max_bytes: Option<usize>,
    /// Starting offset for paginated JSON slices
    #[arg(long)]
    cursor: Option<usize>,
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand)]
enum Commands {
    /// Scaffold a new Lust binary, library, or WebGPU project
    New {
        /// Directory (and package name) to create
        dir: PathBuf,
        /// Create a library package (src/lib.lust)
        #[arg(long)]
        lib: bool,
        /// Create a browser WebGPU starter package with WGSL shader and repr(C) Vertex
        #[arg(long)]
        webgpu: bool,
        #[arg(long)]
        json: bool,
    },
    /// Parse, macro-expand, type-check, and rustc-check a program
    Check(Box<CheckArgs>),
    /// Print macro-expanded Lust source
    Expand {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Emit generated Rust source
    Emit(Box<EmitArgs>),
    /// Build a native binary or Rust library through rustc
    Build(Box<BuildArgs>),
    /// Serve a built web bundle locally with COOP/COEP, application/wasm, and live reload
    Serve {
        /// Directory containing index.html and .wasm assets
        #[arg(default_value = "target/lust/web")]
        dir: PathBuf,
        #[arg(long, default_value_t = 8080)]
        port: u16,
        /// Optional TLS certificate PEM path (requires --features serve-tls and --tls-key)
        #[arg(long)]
        tls_cert: Option<PathBuf>,
        /// Optional TLS private key PEM path (requires --features serve-tls and --tls-cert)
        #[arg(long)]
        tls_key: Option<PathBuf>,
    },
    /// Remap Rust panic/DWARF/PDB stack frames back to .lust lines via a source map
    MapTrace {
        /// Source map JSON generated by `lust emit --source-map` or `lust build --source-map`
        #[arg(long)]
        map: PathBuf,
        /// Trace file to remap (reads stdin when omitted)
        #[arg(long)]
        trace: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Build and run a program
    Run(Box<RunArgs>),
    /// Check or apply canonical formatting (supports files, directories, and --stdin)
    Fmt(Box<FmtArgs>),
    /// Apply mechanical parser repairs, then report remaining diagnostics
    Fix(Box<FixArgs>),
    /// Emit the resolved symbol and reference graph (or a compact slice) as structured JSON
    Inspect(Box<InspectArgs>),
    /// Explain a Lust LSTxxxx diagnostic code or common remapped rustc E-code
    Explain {
        code: String,
        #[arg(long)]
        json: bool,
    },
    /// Apply a transactional JSON patch document to a source file
    Patch(Box<PatchArgs>),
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
    Test(Box<TestArgs>),
    /// Manage local/static package registry catalogs (`lust registry index|fetch ...`)
    Registry(Box<RegistryArgs>),
    /// Print the resolved dependency tree for a package or workspace
    Tree {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Report registry dependencies with newer non-yanked versions available
    Outdated {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Audit lust.lock hashes, yanked registry packages, and dependency pins
    Audit {
        #[arg(default_value = ".")]
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Inspect, prune, clear, export, or import the compiler cache
    Cache(Box<CacheArgs>),
    /// Run a shared local warm workspace daemon (loopback TCP or Unix socket)
    Daemon {
        /// Loopback TCP port (defaults to an ephemeral port with 0)
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Optional Unix domain socket path instead of loopback TCP
        #[cfg(unix)]
        #[arg(long)]
        unix: Option<PathBuf>,
        /// Emit machine-readable startup JSON
        #[arg(long)]
        json: bool,
    },
    /// Run a Language Server Protocol (LSP) server over stdio
    Lsp,
    /// Run a Model Context Protocol server over stdio
    Mcp,
    /// Generate concise Markdown API documentation (signatures, effects, doc-comments)
    Doc {
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Optional output directory or Markdown file path
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Cap serialized JSON output size in bytes (adds truncated/omittedCount/nextCursor)
        #[arg(long)]
        max_bytes: Option<usize>,
        /// Starting offset for paginated JSON slices
        #[arg(long)]
        cursor: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Watch .lust/.wgsl/lust.toml files and re-run check or test on change
    Watch(Box<WatchArgs>),
    /// Emit Draft 2020-12 JSON Schemas for CLI and MCP envelopes
    Schema(Box<SchemaArgs>),
    /// Emit the versioned language guide (or a targeted section/lookup) for humans or agents
    Guide(Box<GuideArgs>),
    /// Emit shell completion scripts (bash, zsh, or fish)
    Completions {
        /// Target shell: bash | zsh | fish
        shell: String,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::New {
            dir,
            lib,
            webgpu,
            json,
        } => cli::new::new_command(&dir, lib, webgpu, json),
        Commands::Check(args) => cli::check_command(
            &args.file,
            args.target.as_deref(),
            args.member.as_deref(),
            args.json,
            args.frontend_only,
            args.errors_only,
            lust::schema::JsonBudget {
                max_bytes: args.max_bytes,
                cursor: args.cursor,
            },
        ),
        Commands::Expand { file, json } => cli::expand_command(&file, json),
        Commands::Emit(args) => cli::emit_command(
            &args.file,
            args.output.as_deref(),
            args.source_map.as_deref(),
            args.target.as_deref(),
            args.lib,
            args.json,
        ),
        Commands::Build(args) => cli::build_command(
            &args.file,
            args.output.as_deref(),
            args.source_map.as_deref(),
            args.target.as_deref(),
            args.member.as_deref(),
            args.release,
            args.dev,
            args.lib,
            args.web,
            args.prod,
            args.verify_budgets,
            args.locked,
            args.separate,
            args.json,
        ),
        Commands::Serve {
            dir,
            port,
            tls_cert,
            tls_key,
        } => cli::serve::serve_command(&dir, port, tls_cert.as_deref(), tls_key.as_deref()),
        Commands::MapTrace { map, trace, json } => {
            cli::map_trace_command(&map, trace.as_deref(), json)
        }
        Commands::Run(args) => cli::run_command(
            &args.file,
            args.release,
            args.dev,
            args.map_trace,
            args.json,
            &args.program_args,
        ),
        Commands::Fmt(args) => {
            if args.stdin || args.file.as_deref() == Some(std::path::Path::new("-")) {
                cli::fmt_stdin_command(args.range.as_deref(), args.json)
            } else {
                let target = args.file.unwrap_or_else(|| PathBuf::from("."));
                cli::fmt_command(
                    &target,
                    args.check,
                    args.write,
                    args.range.as_deref(),
                    args.json,
                )
            }
        }
        Commands::Fix(args) => {
            if args.all_hints {
                cli::fix::fix_all_hints_command(&args.file, args.dry_run, args.json)
            } else if let Some(hint_id) = args.hint.as_deref() {
                cli::fix::fix_hint_command(
                    &args.file,
                    hint_id,
                    args.function.as_deref(),
                    args.dry_run,
                    args.json,
                )
            } else {
                cli::fix::fix_command(
                    &args.file,
                    args.dry_run,
                    args.apply_reviewed,
                    args.fix_id.as_deref(),
                    args.json,
                )
            }
        }
        Commands::Inspect(args) => cli::inspect_command(
            &args.file,
            lust::inspect::InspectFilter {
                summary: args.summary,
                no_refs: args.no_refs,
                kind: args.kind,
                file: args.file_filter,
                symbol: args.symbol,
                callers: args.callers,
                callees: args.callees,
                effects_only: args.effects_only,
                hints_only: args.hints_only,
                max_items: args.max_items,
            },
            lust::schema::JsonBudget {
                max_bytes: args.max_bytes,
                cursor: args.cursor,
            },
            args.json,
        ),
        Commands::Explain { code, json } => cli::explain_command(&code, json),
        Commands::Patch(args) => cli::patch::patch_command(
            &args.file,
            args.ops.as_deref(),
            args.dry_run,
            args.require_clean,
            args.frontend_only,
            args.json,
        ),
        Commands::Repl { load, json } => cli::repl::repl_command(load.as_deref(), json),
        Commands::Test(args) => {
            let workers = args.jobs.unwrap_or_else(|| {
                if args.parallel {
                    std::thread::available_parallelism()
                        .map(|n| n.get())
                        .unwrap_or(2)
                } else {
                    1
                }
            });
            cli::test::test_command(
                &args.path,
                cli::test::TestOptions {
                    filter: args.filter.as_deref(),
                    seed: args.seed,
                    no_doc: args.no_doc,
                    target_triple: args.target.as_deref(),
                    member: args.member.as_deref(),
                    jobs: workers.max(1),
                    bench: args.bench,
                    bench_iters: args.bench_iters.max(1),
                    snapshot: args.snapshot || args.update_snapshots,
                    update_snapshots: args.update_snapshots,
                    json_output: args.json,
                },
            )
        }
        Commands::Registry(args) => {
            cli::registry_command(&args.action, &args.dir, args.output.as_deref(), args.json)
        }
        Commands::Tree { path, json } => cli::tree_command(&path, json),
        Commands::Outdated { path, json } => cli::outdated_command(&path, json),
        Commands::Audit { path, json } => cli::audit_command(&path, json),
        Commands::Cache(args) => cli::cache_command(
            &args.action,
            args.bundle.as_deref(),
            args.dir.as_deref(),
            args.max_entries,
            args.json,
        ),
        Commands::Doc {
            path,
            output,
            max_bytes,
            cursor,
            json,
        } => cli::doc_command(
            &path,
            output.as_deref(),
            lust::schema::JsonBudget { max_bytes, cursor },
            json,
        ),
        Commands::Watch(args) => cli::watch_command(
            &args.path,
            args.test,
            args.interval_ms.max(50),
            args.once,
            args.json,
        ),
        Commands::Schema(args) => cli::schema_command(
            args.command.as_deref(),
            args.write_dir.as_deref(),
            args.json,
        ),
        Commands::Daemon {
            port,
            #[cfg(unix)]
            unix,
            json,
        } => {
            #[cfg(unix)]
            let res = if let Some(sock) = unix.as_deref() {
                lust::daemon::serve_unix(sock, json)
            } else {
                lust::daemon::serve_tcp(port, json)
            };
            #[cfg(not(unix))]
            let res = lust::daemon::serve_tcp(port, json);
            match res {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => {
                    eprintln!("lust daemon: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Commands::Lsp => lsp_server::serve(),
        Commands::Mcp => mcp_server::serve(),
        Commands::Completions { shell } => cli::completions_command(&shell),
        Commands::Guide(args) => {
            if args.json
                || args.section.is_some()
                || args.lookup.is_some()
                || args.max_bytes.is_some()
                || args.cursor.is_some()
            {
                match lust::guide::guide_filtered(args.section.as_deref(), args.lookup.as_deref()) {
                    Ok(mut value) => {
                        lust::schema::JsonBudget {
                            max_bytes: args.max_bytes,
                            cursor: args.cursor,
                        }
                        .apply(&mut value);
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&value).expect("guide serializes")
                        );
                        ExitCode::SUCCESS
                    }
                    Err(msg) => {
                        let payload = serde_json::json!({
                            "schemaVersion": lust::diagnostic::SCHEMA_VERSION,
                            "tool": { "name": "lust", "version": env!("CARGO_PKG_VERSION") },
                            "command": "guide",
                            "ok": false,
                            "diagnostics": [{ "severity": "error", "code": "LST0001", "message": msg }],
                        });
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&payload).expect("guide error serializes")
                        );
                        ExitCode::FAILURE
                    }
                }
            } else {
                print!("{}", guide_human());
                ExitCode::SUCCESS
            }
        }
    }
}
