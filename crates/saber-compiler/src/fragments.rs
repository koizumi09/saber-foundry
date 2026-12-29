//! Consume single-node `<node_name>.saber` fragment files into catalogs.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value};

use crate::catalog::{
    load_catalog, parse_json_value_strict, validate_catalog_document_value,
    validate_node_entry_with_types, CatalogError, NominalRegistry, SABER_FILE,
};

const SKIP_DIRS: &[&str] = &[
    ".git",
    ".obsidian",
    ".venv",
    "venv",
    "__pycache__",
    "node_modules",
];

pub fn discover_fragments(root: &Path) -> Result<Vec<PathBuf>, CatalogError> {
    if !root.is_dir() {
        return Err(CatalogError::new(format!(
            "{}: fragment search root is not a directory",
            root.display()
        )));
    }
    let mut found = Vec::new();
    walk_fragments(root, &mut found);
    found.sort();
    Ok(found)
}

fn walk_fragments(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        if path.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                dirs.push(path);
            }
        } else if path.is_file() {
            files.push((name, path));
        }
    }
    dirs.sort();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, path) in files {
        if name != SABER_FILE && name.ends_with(".saber") {
            found.push(path);
        }
    }
    for subdir in dirs {
        walk_fragments(&subdir, found);
    }
}

fn read_catalog_json(path: &Path) -> Result<Map<String, Value>, CatalogError> {
    let text = fs::read_to_string(path).map_err(|exc| {
        CatalogError::new(format!("{}: cannot read catalog: {exc}", path.display()))
    })?;
    let data: Value = parse_json_value_strict(path, &text)?;
    let Some(object) = data.as_object() else {
        return Err(CatalogError::new(format!(
            "{}: catalog must be a JSON object",
            path.display()
        )));
    };
    if object.contains_key("interfaces") {
        return Err(CatalogError::new(format!(
            "{}: catalog field 'interfaces' is reserved: formal interfaces are a reserved extension and are not accepted in .saber schema v1",
            path.display()
        )));
    }
    let unknown: Vec<&String> = object
        .keys()
        .filter(|key| !matches!(key.as_str(), "version" | "nodes" | "types" | "extensions"))
        .collect();
    if !unknown.is_empty() {
        let mut names: Vec<&str> = unknown.iter().map(|name| name.as_str()).collect();
        names.sort();
        return Err(CatalogError::new(format!(
            "{}: catalog has unknown field(s): {}",
            path.display(),
            names.join(", ")
        )));
    }
    match object.get("nodes") {
        Some(Value::Object(nodes)) => Ok({
            let mut data = object.clone();
            data.insert("nodes".to_string(), Value::Object(nodes.clone()));
            data
        }),
        _ => Err(CatalogError::new(format!(
            "{}: nodes must be an object",
            path.display()
        ))),
    }
}

fn read_fragment(
    path: &Path,
    directory_types: &NominalRegistry,
) -> Result<(String, Value), CatalogError> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    let Some(stem) = name.strip_suffix(".saber") else {
        return Err(CatalogError::new(format!(
            "{}: fragment file name must include a node name",
            path.display()
        )));
    };
    if stem.is_empty() {
        return Err(CatalogError::new(format!(
            "{}: fragment file name must include a node name",
            path.display()
        )));
    }
    let data = read_catalog_json(path)?;
    let (node_name, entry) = {
        let nodes = data.get("nodes").and_then(Value::as_object).unwrap();
        if nodes.len() != 1 {
            return Err(CatalogError::new(format!(
                "{}: fragment must contain exactly one node, found {}",
                path.display(),
                nodes.len()
            )));
        }
        let (node_name, entry) = nodes.iter().next().unwrap();
        if node_name != stem {
            return Err(CatalogError::new(format!(
                "{}: fragment node name '{}' must match file name '{}.saber'",
                path.display(),
                node_name,
                stem
            )));
        }
        (node_name.clone(), entry.clone())
    };
    if data.contains_key("types") {
        return Err(CatalogError::new(format!(
            "{}: fragment cannot declare top-level types; declare shared nominal types in the directory .saber catalog",
            path.display()
        )));
    }
    validate_catalog_document_value(path, &Value::Object(data))?;
    validate_node_entry_with_types(path, &node_name, &entry, directory_types)?;
    Ok((node_name, entry))
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn atomic_write(path: &Path, content: &str) -> Result<(), CatalogError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|exc| {
            CatalogError::new(format!("{}: cannot update catalog: {exc}", path.display()))
        })?;
    }
    let parent = path.parent().unwrap_or(Path::new("."));
    let mut temp_path = None;
    for _ in 0..100 {
        let suffix = format!(
            ".saber.{}.{}.tmp",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let candidate = parent.join(suffix);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                if let Err(exc) = file.write_all(content.as_bytes()) {
                    let _ = fs::remove_file(&candidate);
                    return Err(CatalogError::new(format!(
                        "{}: cannot update catalog: {exc}",
                        path.display()
                    )));
                }
                temp_path = Some(candidate);
                break;
            }
            Err(exc) if exc.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(exc) => {
                return Err(CatalogError::new(format!(
                    "{}: cannot update catalog: {exc}",
                    path.display()
                )))
            }
        }
    }
    let Some(temp_path) = temp_path else {
        return Err(CatalogError::new(format!(
            "{}: cannot update catalog: could not create temporary file",
            path.display()
        )));
    };
    if let Err(exc) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(CatalogError::new(format!(
            "{}: cannot update catalog: {exc}",
            path.display()
        )));
    }
    Ok(())
}

/// Merge pending fragments under `root` into sibling `.saber` files.
pub fn consume_catalog_fragments(root: &Path) -> Result<Vec<PathBuf>, CatalogError> {
    let fragments = discover_fragments(root)?;
    if fragments.is_empty() {
        return Ok(Vec::new());
    }
    let mut by_directory: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    for fragment in fragments {
        let parent = fragment.parent().unwrap_or(Path::new(".")).to_path_buf();
        by_directory.entry(parent).or_default().push(fragment);
    }
    struct Plan {
        catalog_path: PathBuf,
        data: Map<String, Value>,
        consumed: Vec<PathBuf>,
        needs_write: bool,
    }
    let mut plans: Vec<Plan> = Vec::new();
    for (directory, mut fragment_list) in by_directory {
        fragment_list.sort();
        let catalog_path = directory.join(SABER_FILE);
        let directory_types = if catalog_path.is_file() {
            load_catalog(&catalog_path)?.types
        } else {
            NominalRegistry::new()
        };
        let mut data = if catalog_path.is_file() {
            read_catalog_json(&catalog_path)?
        } else {
            let mut map = Map::new();
            map.insert(
                "version".to_string(),
                Value::from(crate::catalog::CATALOG_SCHEMA_VERSION),
            );
            map.insert("nodes".to_string(), Value::Object(Map::new()));
            map
        };
        let mut consumed = Vec::new();
        let mut changed = false;
        for fragment in fragment_list {
            let (node_name, entry) = read_fragment(&fragment, &directory_types)?;
            let nodes = data
                .get_mut("nodes")
                .and_then(Value::as_object_mut)
                .expect("validated catalog nodes");
            if let Some(existing) = nodes.get(&node_name) {
                if existing == &entry {
                    consumed.push(fragment);
                    continue;
                }
                return Err(CatalogError::new(format!(
                    "{}: node '{}' already exists in {}; refusing to overwrite",
                    fragment.display(),
                    node_name,
                    catalog_path.display()
                )));
            }
            nodes.insert(node_name, entry);
            changed = true;
            consumed.push(fragment);
        }
        if changed || (!consumed.is_empty() && !catalog_path.is_file()) {
            plans.push(Plan {
                catalog_path,
                data,
                consumed,
                needs_write: true,
            });
        } else if !consumed.is_empty() {
            plans.push(Plan {
                catalog_path,
                data,
                consumed,
                needs_write: false,
            });
        }
    }
    let mut consumed_all = Vec::new();
    for plan in plans {
        if plan.needs_write {
            let mut data = plan.data.clone();
            data.entry("version".to_string())
                .or_insert_with(|| Value::from(crate::catalog::CATALOG_SCHEMA_VERSION));
            let content = serde_json::to_string_pretty(&Value::Object(data)).map_err(|exc| {
                CatalogError::new(format!(
                    "{}: cannot serialize catalog: {exc}",
                    plan.catalog_path.display()
                ))
            })? + "\n";
            atomic_write(&plan.catalog_path, &content)?;
        }
        for fragment in plan.consumed {
            fs::remove_file(&fragment).map_err(|exc| {
                CatalogError::new(format!(
                    "{}: node was merged into {}, but the fragment could not be removed: {exc}",
                    fragment.display(),
                    plan.catalog_path.display()
                ))
            })?;
            consumed_all.push(fragment);
        }
    }
    Ok(consumed_all)
}
