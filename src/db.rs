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
            modules: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncrementalDiff {
    pub unchanged_modules: BTreeSet<String>,
    pub changed_modules: BTreeSet<String>,
    pub removed_modules: BTreeSet<String>,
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

    /// Snapshot every module and definition in `program` into a fresh content-addressed DB.
    pub fn snapshot(program: &CheckedProgram, module_sources: &BTreeMap<String, String>) -> Self {
        let inspection = crate::inspect::inspect_program(program);
        let mut by_module: BTreeMap<String, Vec<DefDigest>> = BTreeMap::new();
        for def in &inspection.definitions {
            if !matches!(
                def.kind,
                "function" | "struct" | "enum" | "trait" | "const" | "type-alias"
            ) {
                continue;
            }
            let module = program
                .modules
                .iter()
                .find(|m| m.path == def.file)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| program.root_module.clone());
            let text = module_sources
                .get(&module)
                .and_then(|src| src.get(def.span.start..def.span.end))
                .unwrap_or(def.name.as_str());
            let hash = sha256_hex(text);
            let persistent_id = format!("{}:{}", def.kind, &hash[..16]);
            by_module.entry(module).or_default().push(DefDigest {
                id: def.id.clone(),
                persistent_id,
                hash,
            });
        }
        let mut modules = BTreeMap::new();
        for m in &program.modules {
            let content_hash = module_sources
                .get(&m.name)
                .map(|src| sha256_hex(src))
                .unwrap_or_default();
            let mut defs = by_module.remove(&m.name).unwrap_or_default();
            defs.sort_by(|a, b| a.id.cmp(&b.id));
            modules.insert(
                m.name.clone(),
                ModuleRecord {
                    path: m.path.clone(),
                    content_hash,
                    rlib_path: None,
                    defs,
                },
            );
        }
        Self {
            schema_version: DB_SCHEMA_VERSION,
            compiler_version: env!("CARGO_PKG_VERSION").to_owned(),
            rlib_hits: 0,
            rlib_misses: 0,
            total_rlib_hits: 0,
            total_rlib_misses: 0,
            modules,
        }
    }

    /// Carry forward verified `.rlib` artifact paths from `prev` for modules
    /// whose content hash did not change and whose artifact still exists.
    pub fn preserve_rlibs(&mut self, prev: &Self, diff: &IncrementalDiff) {
        for name in &diff.unchanged_modules {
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
        for (name, next_rec) in &next.modules {
            match self.modules.get(name) {
                Some(prev_rec) if prev_rec.content_hash == next_rec.content_hash => {
                    unchanged_modules.insert(name.clone());
                }
                _ => {
                    changed_modules.insert(name.clone());
                }
            }
        }
        for name in self.modules.keys() {
            if !next.modules.contains_key(name) {
                removed_modules.insert(name.clone());
            }
        }
        IncrementalDiff {
            unchanged_modules,
            changed_modules,
            removed_modules,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                defs: vec![DefDigest {
                    id: "function/main".to_owned(),
                    persistent_id: "function:deadbeefdeadbeef".to_owned(),
                    hash: sha256_hex("main v1"),
                }],
            },
        );
        a.modules.insert(
            "math".to_owned(),
            ModuleRecord {
                path: "src/math.lust".to_owned(),
                content_hash: sha256_hex("math v1"),
                rlib_path: None,
                defs: Vec::new(),
            },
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
    }
}
