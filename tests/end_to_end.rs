use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn run_lust(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("lust executable runs")
}

fn run_lust_with_stdin(args: &[&str], cwd: &Path, stdin_text: &str) -> Output {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_lust"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("lust executable spawns");
    child
        .stdin
        .as_mut()
        .expect("stdin is piped")
        .write_all(stdin_text.as_bytes())
        .expect("stdin writes");
    child.wait_with_output().expect("lust executable runs")
}

fn write(path: &Path, text: &str) {
    fs::write(path, text).expect("test source writes");
}

fn json_stdout(output: &Output) -> Value {
    assert!(
        !output.stdout.is_empty(),
        "missing JSON stdout: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("stdout is JSON")
}

#[path = "end_to_end/e2e_1_core.rs"]
mod e2e_1_core;
#[path = "end_to_end/e2e_2_lang.rs"]
mod e2e_2_lang;

#[path = "end_to_end/e2e_2b.rs"]
mod e2e_2b;
#[path = "end_to_end/e2e_3_stdlib.rs"]
mod e2e_3_stdlib;
#[path = "end_to_end/e2e_4a.rs"]
mod e2e_4a;
#[path = "end_to_end/e2e_4b.rs"]
mod e2e_4b;
#[path = "end_to_end/e2e_4c.rs"]
mod e2e_4c;

#[path = "end_to_end/e2e_4d.rs"]
mod e2e_4d;

#[path = "end_to_end/e2e_4e.rs"]
mod e2e_4e;
#[path = "end_to_end/e2e_5a.rs"]
mod e2e_5a;
#[path = "end_to_end/e2e_5b.rs"]
mod e2e_5b;
#[path = "end_to_end/e2e_5c.rs"]
mod e2e_5c;

#[path = "end_to_end/e2e_5d.rs"]
mod e2e_5d;

#[path = "end_to_end/e2e_5e.rs"]
mod e2e_5e;

fn write_lust_package(dir: &Path, name: &str, version: &str, lib_lust: &str) {
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    write(
        &dir.join("lust.toml"),
        &format!(
            "[package]\nname = \"{}\"\nversion = \"{}\"\nentry = \"src/lib.lust\"\n",
            name, version
        ),
    );
    write(&src.join("lib.lust"), lib_lust);
}

/// Write a minimal Rust library crate at `dir` (package name may contain
/// hyphens; Cargo exposes the underscored crate name to Rust).
fn write_rust_crate(dir: &Path, name: &str, lib_rs: &str) {
    let src = dir.join("src");
    fs::create_dir_all(&src).unwrap();
    write(
        &dir.join("Cargo.toml"),
        &format!(
            "[package]\nname = \"{}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            name
        ),
    );
    write(&src.join("lib.rs"), lib_rs);
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn git_commit(dir: &Path, message: &str) -> String {
    git(dir, &["add", "-A"]);
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "commit",
            "-m",
            message,
        ])
        .output()
        .expect("git commit runs");
    assert!(
        output.status.success(),
        "git commit failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    git(dir, &["rev-parse", "HEAD"])
}
