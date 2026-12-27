pub fn rust_value_ident(name: &str) -> String {
    let mut output = String::new();
    for character in name.chars() {
        if character == '-' {
            output.push('_');
        } else if character.is_ascii_alphanumeric() || character == '_' {
            output.push(character);
        } else {
            output.push('_');
        }
    }
    if output.is_empty() || output.as_bytes()[0].is_ascii_digit() || is_rust_keyword(&output) {
        output.insert(0, '_');
    }
    output
}

pub fn rust_type_ident(name: &str) -> String {
    rust_value_ident(name)
}

fn is_rust_keyword(name: &str) -> bool {
    matches!(
        name,
        "as" | "break"
            | "const"
            | "continue"
            | "crate"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
            | "async"
            | "await"
            | "dyn"
            | "abstract"
            | "become"
            | "box"
            | "do"
            | "final"
            | "macro"
            | "override"
            | "priv"
            | "typeof"
            | "unsized"
            | "virtual"
            | "yield"
            | "try"
            | "gen"
    )
}

/// Convert a Lust module path (`geometry` or `math/vec2`) into a Rust module
/// identifier. Flat modules keep their exact identifier; subdirectory modules
/// join sanitized segments with `__`.
pub fn rust_module_ident(name: &str) -> String {
    if name.contains('/') {
        name.split('/')
            .map(rust_value_ident)
            .collect::<Vec<_>>()
            .join("__")
    } else {
        rust_value_ident(name)
    }
}

/// Convert a Lust module path into its emitted relative `.rs` file path
/// (`geometry.rs` or `math/vec2.rs`).
pub fn rust_module_file_name(name: &str) -> String {
    let mut path = name
        .split('/')
        .map(rust_value_ident)
        .collect::<Vec<_>>()
        .join("/");
    path.push_str(".rs");
    path
}

/// Convert a possibly module-qualified Lust type name into a Rust path.
/// Qualified references emit crate-absolute (`crate::geometry::Point`), which
/// is valid Rust even inside the owning module, so codegen never needs
/// module context. Bare names (type parameters and root-module types in root
/// position) stay simple.
pub fn rust_type_path(name: &str) -> String {
    match name.rsplit_once('/') {
        Some((module, simple)) => format!(
            "crate::{}::{}",
            rust_module_ident(module),
            rust_type_ident(simple)
        ),
        // Bare canonical names belong to the root module; crate-absolute
        // emission is valid in every module including the root itself.
        None => format!("crate::{}", rust_type_ident(name)),
    }
}

/// Same conversion for value-level references (functions).
pub fn rust_const_ident(name: &str) -> String {
    let base = rust_value_ident(name);
    base.strip_prefix("r#")
        .unwrap_or(&base)
        .to_ascii_uppercase()
}

pub fn rust_const_path(name: &str) -> String {
    match name.rsplit_once('/') {
        Some((module, simple)) => format!(
            "crate::{}::{}",
            rust_module_ident(module),
            rust_const_ident(simple)
        ),
        None => format!("crate::{}", rust_const_ident(name)),
    }
}

pub fn rust_value_path(name: &str) -> String {
    match name.rsplit_once('/') {
        Some((module, simple)) => format!(
            "crate::{}::{}",
            rust_module_ident(module),
            rust_value_ident(simple)
        ),
        None => format!("crate::{}", rust_value_ident(name)),
    }
}
