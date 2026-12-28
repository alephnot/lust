use crate::fsutil::write_file_atomic;
use crate::patch::sha256_hex;
use crate::typed::CheckedProgram;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub const DB_SCHEMA_VERSION: u32 = 1;
pub const DB_FILE_NAME: &str = "incremental-db.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DefDigest {
    pub id: String,
    pub persistent_id: String,
    pub hash: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModuleRecord {
    pub path: String,
    pub content_hash: String,
    #[serde(default)]
    pub rlib_path: Option<String>,
    /// Sorted direct sibling module dependencies (call edges + re-exports).
    #[serde(default)]
    pub deps: Vec<String>,
    /// SHA-256 digest of all re-exports declared in this module.
    #[serde(default)]
    pub reexport_digest: String,
    /// SHA-256 digest of all trait and inherent `impl` blocks declared in this module.
    #[serde(default)]
    pub impl_digest: String,
    pub defs: Vec<DefDigest>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct IncrementalDb {
    pub schema_version: u32,
    pub compiler_version: String,
    #[serde(default)]
    pub rlib_hits: usize,
    #[serde(default)]
    pub rlib_misses: usize,
    #[serde(default)]
    pub total_rlib_hits: usize,
    #[serde(default)]
    pub total_rlib_misses: usize,
    /// Sorted module names participating in a dependency cycle (size >= 2 SCC or self-edge).
    #[serde(default)]
    pub cyclic_modules: Vec<String>,
    pub modules: BTreeMap<String, ModuleRecord>,
}

impl Default for IncrementalDb {
    fn default() -> Self {
        Self {
            schema_version: DB_SCHEMA_VERSION,
            compiler_version: env!("CARGO_PKG_VERSION").to_owned(),
            rlib_hits: 0,
            rlib_misses: 0,
            total_rlib_hits: 0,
            total_rlib_misses: 0,
            cyclic_modules: Vec::new(),
            modules: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncrementalDiff {
    pub unchanged_modules: BTreeSet<String>,
    pub changed_modules: BTreeSet<String>,
    pub removed_modules: BTreeSet<String>,
    /// Transitive reverse-dependency closure of changed/removed modules
    /// (including re-export and trait/inherent-impl digest changes).
    pub invalidated_dependents: BTreeSet<String>,
    /// Modules participating in a dependency cycle (never cached as isolated .rlibs).
    pub cyclic_modules: BTreeSet<String>,
}

impl IncrementalDb {
    pub fn project_file_name(project_key: &str) -> String {
        let hash = sha256_hex(project_key);
        format!("incremental-db-{}.json", &hash[..16])
    }

    fn load_path(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(db) = serde_json::from_str::<Self>(&raw) else {
            return Self::default();
        };
        if db.schema_version != DB_SCHEMA_VERSION
            || db.compiler_version != env!("CARGO_PKG_VERSION")
        {
            return Self::default();
        }
        db
    }

    fn save_path(&self, path: &Path) -> std::io::Result<()> {
        let payload = serde_json::to_string_pretty(self)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        write_file_atomic(path, payload.as_bytes())
    }

    pub fn load(cache_dir: &Path) -> Self {
        Self::load_path(&cache_dir.join(DB_FILE_NAME))
    }

    pub fn save(&self, cache_dir: &Path) -> std::io::Result<()> {
        self.save_path(&cache_dir.join(DB_FILE_NAME))
    }

    pub fn load_for_project(cache_dir: &Path, project_key: &str) -> Self {
        Self::load_path(&cache_dir.join(Self::project_file_name(project_key)))
    }

    pub fn save_for_project(&self, cache_dir: &Path, project_key: &str) -> std::io::Result<()> {
        self.save_path(&cache_dir.join(Self::project_file_name(project_key)))
    }

    /// Snapshot every module and top-level definition in `program` into a
    /// fresh content-addressed DB without running ownership/effect/reference
    /// analysis passes.
    pub fn snapshot(program: &CheckedProgram, module_sources: &BTreeMap<String, String>) -> Self {
        let root = &program.root_module;
        let qualify = |module: &str, name: &str| {
            if module == root {
                name.to_owned()
            } else {
                format!("{}/{}", module, name)
            }
        };
        let mut by_module: BTreeMap<String, Vec<DefDigest>> = BTreeMap::new();
        let mut deps_by_module: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut reexports_by_module: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut impls_by_module: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut record =
            |module: &str, kind: &str, id: String, name: &str, start: usize, end: usize| {
                let text = module_sources
                    .get(module)
                    .and_then(|src| src.get(start..end))
                    .unwrap_or(name);
                let hash = sha256_hex(text);
                let persistent_id = format!("{}:{}", kind, &hash[..16]);
                by_module
                    .entry(module.to_owned())
                    .or_default()
                    .push(DefDigest {
                        id,
                        persistent_id,
                        hash,
                    });
            };
        for s in &program.structs {
            let id = format!("struct/{}", qualify(&s.module, &s.name));
            record(&s.module, "struct", id, &s.name, s.span.start, s.span.end);
        }
        for e in &program.enums {
            if crate::check::PRELUDE_TYPE_NAMES.contains(&e.name.as_str()) {
                continue;
            }
            let id = format!("enum/{}", qualify(&e.module, &e.name));
            record(&e.module, "enum", id, &e.name, e.span.start, e.span.end);
        }
        for a in &program.type_aliases {
            let id = format!("type-alias/{}", qualify(&a.module, &a.name));
            record(
                &a.module,
                "type-alias",
                id,
                &a.name,
                a.span.start,
                a.span.end,
            );
        }
        for c in &program.consts {
            let id = format!("const/{}", qualify(&c.module, &c.name));
            record(&c.module, "const", id, &c.name, c.span.start, c.span.end);
        }
        for t in &program.traits {
            let id = format!("trait/{}", qualify(&t.module, &t.name));
            record(&t.module, "trait", id, &t.name, t.span.start, t.span.end);
        }
        for r in &program.reexports {
            if r.target_module != r.module {
                deps_by_module
                    .entry(r.module.clone())
                    .or_default()
                    .insert(r.target_module.clone());
            }
            reexports_by_module
                .entry(r.module.clone())
                .or_default()
                .push(format!(
                    "{:?}:{}:{}:{}:{}",
                    r.kind, r.public, r.alias, r.target_module, r.target_name
                ));
        }
        for imp in &program.impls {
            let text = module_sources
                .get(&imp.module)
                .and_then(|src| src.get(imp.span.start..imp.span.end))
                .unwrap_or("");
            impls_by_module
                .entry(imp.module.clone())
                .or_default()
                .push(format!(
                    "{}:{}:{}:{:?}:{:?}",
                    imp.trait_name,
                    imp.type_name,
                    sha256_hex(text),
                    imp.trait_args,
                    imp.type_args
                ));
        }
        let mut seen_overloads = BTreeSet::new();
        for f in &program.functions {
            if f.overload_wrapper || f.is_test {
                continue;
            }
            let (id, name) = if let Some((base_name, _)) = &f.overload_group {
                let id = format!("function/{}", qualify(&f.module, base_name));
                if !seen_overloads.insert(id.clone()) {
                    continue;
                }
                (id, base_name.as_str())
            } else {
                (
                    format!("function/{}", qualify(&f.module, &f.name)),
                    f.name.as_str(),
                )
            };
            record(
                &f.module,
                "function",
                id,
                name,
                f.defn_span.start,
                f.defn_span.end,
            );
        }
        let mut modules = BTreeMap::new();
        for m in &program.modules {
            let content_hash = module_sources
                .get(&m.name)
                .map(|src| sha256_hex(src))
                .unwrap_or_default();
            let mut defs = by_module.remove(&m.name).unwrap_or_default();
            defs.sort_by(|a, b| a.id.cmp(&b.id));
            let deps: Vec<String> = deps_by_module
                .remove(&m.name)
                .map(|s| s.into_iter().collect())
                .unwrap_or_default();
            let mut rx = reexports_by_module.remove(&m.name).unwrap_or_default();
            rx.sort();
            let reexport_digest = if rx.is_empty() {
                String::new()
            } else {
                sha256_hex(&rx.join("\n"))
            };
            let mut im = impls_by_module.remove(&m.name).unwrap_or_default();
            im.sort();
            let impl_digest = if im.is_empty() {
                String::new()
            } else {
                sha256_hex(&im.join("\n"))
            };
            modules.insert(
                m.name.clone(),
                ModuleRecord {
                    path: m.path.clone(),
                    content_hash,
                    rlib_path: None,
                    deps,
                    reexport_digest,
                    impl_digest,
                    defs,
                },
            );
        }
        let mut db = Self {
            schema_version: DB_SCHEMA_VERSION,
            compiler_version: env!("CARGO_PKG_VERSION").to_owned(),
            rlib_hits: 0,
            rlib_misses: 0,
            total_rlib_hits: 0,
            total_rlib_misses: 0,
            cyclic_modules: Vec::new(),
            modules,
        };
        db.cyclic_modules = detect_cyclic_modules(&db.modules).into_iter().collect();
        db
    }

    /// Merge discovered direct sibling-module call dependencies into `self` and
    /// refresh `cyclic_modules`.
    pub fn merge_module_deps(&mut self, extra_deps: &BTreeMap<String, Vec<String>>) {
        for (module, deps) in extra_deps {
            if let Some(rec) = self.modules.get_mut(module) {
                let mut merged: BTreeSet<String> = rec.deps.iter().cloned().collect();
                for dep in deps {
                    if dep != module {
                        merged.insert(dep.clone());
                    }
                }
                rec.deps = merged.into_iter().collect();
            }
        }
        self.cyclic_modules = detect_cyclic_modules(&self.modules).into_iter().collect();
    }

    /// Carry forward verified `.rlib` artifact paths from `prev` for modules
    /// whose content hash, transitive deps, re-exports, and trait impls did not
    /// change, excluding any module participating in a dependency cycle.
    pub fn preserve_rlibs(&mut self, prev: &Self, diff: &IncrementalDiff) {
        for name in &diff.unchanged_modules {
            if diff.invalidated_dependents.contains(name) || diff.cyclic_modules.contains(name) {
                continue;
            }
            if let (Some(prev_rec), Some(next_rec)) =
                (prev.modules.get(name), self.modules.get_mut(name))
                && let Some(rlib) = &prev_rec.rlib_path
                && Path::new(rlib).is_file()
            {
                next_rec.rlib_path = Some(rlib.clone());
            }
        }
    }

    pub fn diff(&self, next: &Self) -> IncrementalDiff {
        let mut unchanged_modules = BTreeSet::new();
        let mut changed_modules = BTreeSet::new();
        let mut removed_modules = BTreeSet::new();
        let mut seeds = BTreeSet::new();
        for (name, next_rec) in &next.modules {
            match self.modules.get(name) {
                Some(prev_rec)
                    if prev_rec.content_hash == next_rec.content_hash
                        && prev_rec.reexport_digest == next_rec.reexport_digest
                        && prev_rec.impl_digest == next_rec.impl_digest =>
                {
                    unchanged_modules.insert(name.clone());
                }
                _ => {
                    changed_modules.insert(name.clone());
                    seeds.insert(name.clone());
                }
            }
        }
        for name in self.modules.keys() {
            if !next.modules.contains_key(name) {
                removed_modules.insert(name.clone());
                seeds.insert(name.clone());
            }
        }
        // Build reverse adjacency across `next.modules` (plus `self.modules` for removed edges)
        // and walk transitively from every changed/removed module.
        let mut reverse: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (m, rec) in self.modules.iter().chain(next.modules.iter()) {
            for dep in &rec.deps {
                reverse.entry(dep.clone()).or_default().insert(m.clone());
            }
        }
        let mut invalidated_dependents = BTreeSet::new();
        let mut stack: Vec<String> = seeds.iter().cloned().collect();
        while let Some(node) = stack.pop() {
            if let Some(users) = reverse.get(&node) {
                for user in users {
                    if !seeds.contains(user) && invalidated_dependents.insert(user.clone()) {
                        stack.push(user.clone());
                    }
                }
            }
        }
        let cyclic_modules = detect_cyclic_modules(&next.modules);
        IncrementalDiff {
            unchanged_modules,
            changed_modules,
            removed_modules,
            invalidated_dependents,
            cyclic_modules,
        }
    }
}

/// Tarjan's strongly connected components algorithm returning every module
/// participating in a cycle (SCC size >= 2 or self-loop).
fn detect_cyclic_modules(modules: &BTreeMap<String, ModuleRecord>) -> BTreeSet<String> {
    struct State<'a> {
        modules: &'a BTreeMap<String, ModuleRecord>,
        index: usize,
        indices: BTreeMap<String, usize>,
        low: BTreeMap<String, usize>,
        stack: Vec<String>,
        on_stack: BTreeSet<String>,
        cyclic: BTreeSet<String>,
    }

    fn strong_connect(st: &mut State<'_>, v: &str) {
        let v_idx = st.index;
        st.index += 1;
        st.indices.insert(v.to_owned(), v_idx);
        st.low.insert(v.to_owned(), v_idx);
        st.stack.push(v.to_owned());
        st.on_stack.insert(v.to_owned());

        let deps: Vec<String> = st
            .modules
            .get(v)
            .map(|m| m.deps.clone())
            .unwrap_or_default();
        for w in deps {
            if w == v {
                st.cyclic.insert(v.to_owned());
            }
            if !st.modules.contains_key(&w) {
                continue;
            }
            if !st.indices.contains_key(&w) {
                strong_connect(st, &w);
                let w_low = st.low[&w];
                if let Some(entry) = st.low.get_mut(v) {
                    *entry = (*entry).min(w_low);
                }
            } else if st.on_stack.contains(&w) {
                let w_idx = st.indices[&w];
                if let Some(entry) = st.low.get_mut(v) {
                    *entry = (*entry).min(w_idx);
                }
            }
        }

        if st.low[v] == v_idx {
            let mut scc = Vec::new();
            while let Some(w) = st.stack.pop() {
                st.on_stack.remove(&w);
                let done = w == v;
                scc.push(w);
                if done {
                    break;
                }
            }
            if scc.len() >= 2 {
                st.cyclic.extend(scc);
            }
        }
    }

    let mut st = State {
        modules,
        index: 0,
        indices: BTreeMap::new(),
        low: BTreeMap::new(),
        stack: Vec::new(),
        on_stack: BTreeSet::new(),
        cyclic: BTreeSet::new(),
    };
    let names: Vec<String> = modules.keys().cloned().collect();
    for name in names {
        if !st.indices.contains_key(&name) {
            strong_connect(&mut st, &name);
        }
    }
    st.cyclic
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_rec(
        path: &str,
        hash: &str,
        deps: &[&str],
        rlib: Option<String>,
        rx: &str,
        imp: &str,
    ) -> ModuleRecord {
        ModuleRecord {
            path: path.to_owned(),
            content_hash: sha256_hex(hash),
            rlib_path: rlib,
            deps: deps.iter().map(|s| (*s).to_owned()).collect(),
            reexport_digest: sha256_hex(rx),
            impl_digest: sha256_hex(imp),
            defs: Vec::new(),
        }
    }

    #[test]
    fn incremental_db_roundtrips_and_tracks_changed_modules() {
        let dir = tempfile::tempdir().unwrap();
        let mut a = IncrementalDb::default();
        a.modules.insert(
            "main".to_owned(),
            ModuleRecord {
                path: "src/main.lust".to_owned(),
                content_hash: sha256_hex("main v1"),
                rlib_path: None,
                deps: Vec::new(),
                reexport_digest: String::new(),
                impl_digest: String::new(),
                defs: vec![DefDigest {
                    id: "function/main".to_owned(),
                    persistent_id: "function:deadbeefdeadbeef".to_owned(),
                    hash: sha256_hex("main v1"),
                }],
            },
        );
        a.modules.insert(
            "math".to_owned(),
            mk_rec("src/math.lust", "math v1", &[], None, "", ""),
        );
        a.save(dir.path()).unwrap();
        let loaded = IncrementalDb::load(dir.path());
        assert_eq!(loaded, a);

        let mut b = loaded.clone();
        b.modules.get_mut("main").unwrap().content_hash = sha256_hex("main v2");
        let diff = loaded.diff(&b);
        assert!(diff.unchanged_modules.contains("math"));
        assert!(diff.changed_modules.contains("main"));
        assert!(diff.removed_modules.is_empty());
        assert!(diff.invalidated_dependents.is_empty());
        assert!(diff.cyclic_modules.is_empty());
    }

    #[test]
    fn incremental_db_invalidates_transitive_reexport_and_trait_impl_dependents() {
        let dir = tempfile::tempdir().unwrap();
        let fake_a = dir.path().join("liba.rlib");
        let fake_b = dir.path().join("libb.rlib");
        let fake_c = dir.path().join("libc.rlib");
        let fake_u = dir.path().join("libu.rlib");
        for f in [&fake_a, &fake_b, &fake_c, &fake_u] {
            std::fs::write(f, b"stub").unwrap();
        }
        let mut prev = IncrementalDb::default();
        prev.modules.insert(
            "a".to_owned(),
            mk_rec(
                "a.lust",
                "a",
                &["b"],
                Some(fake_a.display().to_string()),
                "rx",
                "im",
            ),
        );
        prev.modules.insert(
            "b".to_owned(),
            mk_rec(
                "b.lust",
                "b",
                &["c"],
                Some(fake_b.display().to_string()),
                "rx",
                "im",
            ),
        );
        prev.modules.insert(
            "c".to_owned(),
            mk_rec(
                "c.lust",
                "c",
                &[],
                Some(fake_c.display().to_string()),
                "rx",
                "im",
            ),
        );
        prev.modules.insert(
            "unrelated".to_owned(),
            mk_rec(
                "u.lust",
                "u",
                &[],
                Some(fake_u.display().to_string()),
                "rx",
                "im",
            ),
        );

        // Changing only `c`'s impl_digest invalidates `c` directly plus `b` and `a` transitively.
        let mut next = prev.clone();
        next.modules.get_mut("c").unwrap().impl_digest = sha256_hex("im-v2");
        let diff = prev.diff(&next);
        assert!(diff.changed_modules.contains("c"));
        assert!(diff.invalidated_dependents.contains("b"));
        assert!(diff.invalidated_dependents.contains("a"));
        assert!(!diff.invalidated_dependents.contains("unrelated"));

        next.modules.values_mut().for_each(|m| m.rlib_path = None);
        next.preserve_rlibs(&prev, &diff);
        assert!(next.modules["a"].rlib_path.is_none());
        assert!(next.modules["b"].rlib_path.is_none());
        assert!(next.modules["c"].rlib_path.is_none());
        assert!(next.modules["unrelated"].rlib_path.is_some());

        // Changing only `b`'s reexport_digest invalidates `a` without touching `c` or `unrelated`.
        let mut next2 = prev.clone();
        next2.modules.get_mut("b").unwrap().reexport_digest = sha256_hex("rx-v2");
        let diff2 = prev.diff(&next2);
        assert!(diff2.changed_modules.contains("b"));
        assert!(diff2.invalidated_dependents.contains("a"));
        assert!(!diff2.invalidated_dependents.contains("c"));
    }

    #[test]
    fn incremental_db_detects_cyclic_modules_and_refuses_stale_rlibs() {
        let dir = tempfile::tempdir().unwrap();
        let fake_a = dir.path().join("liba.rlib");
        let fake_b = dir.path().join("libb.rlib");
        let fake_leaf = dir.path().join("libleaf.rlib");
        for f in [&fake_a, &fake_b, &fake_leaf] {
            std::fs::write(f, b"stub").unwrap();
        }
        let mut prev = IncrementalDb::default();
        prev.modules.insert(
            "a".to_owned(),
            mk_rec(
                "a.lust",
                "a",
                &["b"],
                Some(fake_a.display().to_string()),
                "",
                "",
            ),
        );
        prev.modules.insert(
            "b".to_owned(),
            mk_rec(
                "b.lust",
                "b",
                &["a"],
                Some(fake_b.display().to_string()),
                "",
                "",
            ),
        );
        prev.modules.insert(
            "leaf".to_owned(),
            mk_rec(
                "l.lust",
                "l",
                &[],
                Some(fake_leaf.display().to_string()),
                "",
                "",
            ),
        );
        let mut next = prev.clone();
        let diff = prev.diff(&next);
        assert!(diff.cyclic_modules.contains("a"));
        assert!(diff.cyclic_modules.contains("b"));
        assert!(!diff.cyclic_modules.contains("leaf"));

        next.modules.values_mut().for_each(|m| m.rlib_path = None);
        next.preserve_rlibs(&prev, &diff);
        assert!(next.modules["a"].rlib_path.is_none());
        assert!(next.modules["b"].rlib_path.is_none());
        assert!(next.modules["leaf"].rlib_path.is_some());
    }
}
