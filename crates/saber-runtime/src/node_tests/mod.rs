//! Discovery, validation, and execution of nodewise `.tests` suites.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use indexmap::IndexMap;
use serde_json::{json, Map, Value as JsonValue};

use saber_compiler::catalog::resolve_path;
use saber_compiler::{
    consume_catalog_fragments, load_bound_graph, load_catalog, CatalogError, Catalog, GraphSignature,
    NodeSpec, PinSpec, SABER_FILE,
};
use saber_wire::{coerce_json_value, parse_type, CanonicalValue};

use crate::error::{NodeErrorKind, NodeRuntimeError};
use crate::interpreter::{run_graph, RunOptions};
use crate::pool::WorkerPool;
use crate::trace::canonical_to_json;

pub const TESTS_FILE: &str = ".tests";
const SKIP_DIRS: &[&str] = &[
    ".git",
    ".obsidian",
    ".venv",
    "venv",
    "__pycache__",
    "node_modules",
];
const CASE_KEYS: &[&str] = &["name", "inputs", "outputs", "raises", "error"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestsError {
    pub message: String,
}

impl TestsError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for TestsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TestsError {}

fn error(path: &Path, message: impl Into<String>) -> TestsError {
    TestsError::new(format!("{}: {}", path.display(), message.into()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RaiseExpectation {
    pub type_name: Option<String>,
    pub message_contains: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorExpectation {
    pub message_contains: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TestCase {
    pub name: String,
    pub inputs: Map<String, JsonValue>,
    pub outputs: Option<Map<String, JsonValue>>,
    pub raises: Option<RaiseExpectation>,
    pub error: Option<ErrorExpectation>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SuiteDescriptor {
    pub root: PathBuf,
    pub catalog_path: PathBuf,
    pub tests_path: PathBuf,
    pub node_name: String,
    pub cases: Vec<TestCase>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveryResult {
    pub suites: Vec<SuiteDescriptor>,
    pub errors: Vec<String>,
}

fn require_string(value: &JsonValue, path: &Path, context: &str) -> Result<String, TestsError> {
    match value {
        JsonValue::String(text) if !text.trim().is_empty() => Ok(text.clone()),
        _ => Err(error(path, format!("{context} must be a non-empty string"))),
    }
}

fn parse_raises(raw: &JsonValue, path: &Path, context: &str) -> Result<RaiseExpectation, TestsError> {
    if let JsonValue::String(_) = raw {
        return Ok(RaiseExpectation {
            type_name: Some(require_string(raw, path, context)?),
            message_contains: None,
        });
    }
    let Some(object) = raw.as_object() else {
        return Err(error(path, format!("{context} must be a string or object")));
    };
    let unknown: BTreeSet<&str> = object
        .keys()
        .map(String::as_str)
        .filter(|key| *key != "type" && *key != "messageContains")
        .collect();
    if !unknown.is_empty() {
        return Err(error(
            path,
            format!(
                "{context} has unknown field(s): {}",
                unknown.into_iter().collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    let type_value = object.get("type").filter(|value| !value.is_null());
    let message_value = object.get("messageContains").filter(|value| !value.is_null());
    if type_value.is_none() && message_value.is_none() {
        return Err(error(
            path,
            format!("{context} must specify 'type' and/or 'messageContains'"),
        ));
    }
    let type_name = match type_value {
        Some(value) => Some(require_string(value, path, &format!("{context}.type"))?),
        None => None,
    };
    let message_contains = match message_value {
        Some(value) => Some(require_string(
            value,
            path,
            &format!("{context}.messageContains"),
        )?),
        None => None,
    };
    Ok(RaiseExpectation {
        type_name,
        message_contains,
    })
}

fn parse_error(raw: &JsonValue, path: &Path, context: &str) -> Result<ErrorExpectation, TestsError> {
    if let JsonValue::String(_) = raw {
        return Ok(ErrorExpectation {
            message_contains: Some(require_string(raw, path, context)?),
        });
    }
    let Some(object) = raw.as_object() else {
        return Err(error(path, format!("{context} must be a string or object")));
    };
    let unknown: BTreeSet<&str> = object
        .keys()
        .map(String::as_str)
        .filter(|key| *key != "messageContains")
        .collect();
    if !unknown.is_empty() {
        return Err(error(
            path,
            format!(
                "{context} has unknown field(s): {}",
                unknown.into_iter().collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    let message_contains = match object.get("messageContains").filter(|value| !value.is_null()) {
        Some(value) => Some(require_string(
            value,
            path,
            &format!("{context}.messageContains"),
        )?),
        None => None,
    };
    Ok(ErrorExpectation { message_contains })
}

fn parse_mapping(
    raw: &JsonValue,
    path: &Path,
    context: &str,
) -> Result<Map<String, JsonValue>, TestsError> {
    let Some(object) = raw.as_object() else {
        return Err(error(path, format!("{context} must be an object")));
    };
    let mut result = Map::new();
    for (key, value) in object {
        if key.is_empty() {
            return Err(error(
                path,
                format!("{context} keys must be non-empty strings"),
            ));
        }
        result.insert(key.clone(), value.clone());
    }
    Ok(result)
}

fn parse_case(
    raw: &JsonValue,
    path: &Path,
    context: &str,
    index: usize,
) -> Result<TestCase, TestsError> {
    let Some(object) = raw.as_object() else {
        return Err(error(path, format!("{context} must be an object")));
    };
    let unknown: BTreeSet<&str> = object
        .keys()
        .map(String::as_str)
        .filter(|key| !CASE_KEYS.contains(key))
        .collect();
    if !unknown.is_empty() {
        return Err(error(
            path,
            format!(
                "{context} has unknown field(s): {}",
                unknown.into_iter().collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    let name = match object.get("name").filter(|value| !value.is_null()) {
        Some(value) => require_string(value, path, &format!("{context}.name"))?,
        None => format!("Case {}", index + 1),
    };
    let Some(inputs_raw) = object.get("inputs") else {
        return Err(error(path, format!("{context}.inputs is required")));
    };
    let inputs = parse_mapping(inputs_raw, path, &format!("{context}.inputs"))?;
    let kinds: Vec<&str> = ["outputs", "raises", "error"]
        .into_iter()
        .filter(|key| object.contains_key(*key))
        .collect();
    if kinds.len() != 1 {
        return Err(error(
            path,
            format!("{context} must have exactly one of 'outputs', 'raises', or 'error'"),
        ));
    }
    let mut outputs = None;
    let mut raises = None;
    let mut test_error = None;
    if let Some(raw_outputs) = object.get("outputs") {
        outputs = Some(parse_mapping(
            raw_outputs,
            path,
            &format!("{context}.outputs"),
        )?);
    } else if let Some(raw_raises) = object.get("raises") {
        raises = Some(parse_raises(
            raw_raises,
            path,
            &format!("{context}.raises"),
        )?);
    } else if let Some(raw_error) = object.get("error") {
        test_error = Some(parse_error(raw_error, path, &format!("{context}.error"))?);
    }
    Ok(TestCase {
        name,
        inputs,
        outputs,
        raises,
        error: test_error,
    })
}

/// Load a single `.tests` file keyed by node name.
pub fn load_tests_file(path: &Path) -> Result<IndexMap<String, Vec<TestCase>>, TestsError> {
    let raw_text = fs::read_to_string(path)
        .map_err(|exc| error(path, format!("cannot read tests: {}", exc)))?;
    let data: JsonValue = serde_json::from_str(&raw_text).map_err(|exc| {
        error(
            path,
            format!(
                "invalid JSON at line {}, column {}: {}",
                exc.line(),
                exc.column(),
                exc
            ),
        )
    })?;
    let Some(object) = data.as_object() else {
        return Err(error(path, "tests must be a JSON object"));
    };
    let unknown: BTreeSet<&str> = object
        .keys()
        .map(String::as_str)
        .filter(|key| *key != "nodes")
        .collect();
    if !unknown.is_empty() {
        return Err(error(
            path,
            format!(
                "tests has unknown field(s): {}",
                unknown.into_iter().collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    let Some(nodes) = object.get("nodes").and_then(JsonValue::as_object) else {
        return Err(error(path, "tests.nodes must be an object"));
    };
    let mut result = IndexMap::new();
    for (node_name, raw_cases) in nodes {
        if node_name.trim().is_empty() {
            return Err(error(
                path,
                "node names in tests.nodes must be non-empty strings",
            ));
        }
        let Some(raw_cases) = raw_cases.as_array() else {
            return Err(error(
                path,
                format!("nodes.{node_name} must be an array of test cases"),
            ));
        };
        let mut cases = Vec::with_capacity(raw_cases.len());
        for (index, raw_case) in raw_cases.iter().enumerate() {
            cases.push(parse_case(
                raw_case,
                path,
                &format!("nodes.{node_name}[{index}]"),
                index,
            )?);
        }
        let mut seen_names = HashSet::new();
        for case in &cases {
            if !seen_names.insert(case.name.clone()) {
                return Err(error(
                    path,
                    format!(
                        "nodes.{node_name} has duplicate case name '{}'",
                        case.name
                    ),
                ));
            }
        }
        result.insert(node_name.clone(), cases);
    }
    Ok(result)
}

/// Validate that a test case's pins agree with the node catalog contract.
pub fn validate_case_pins(
    case: &TestCase,
    spec: &NodeSpec,
    path: &Path,
    node_name: &str,
) -> Result<(), TestsError> {
    let input_names: Vec<&str> = spec.inputs.iter().map(|pin| pin.name.as_str()).collect();
    let output_names: Vec<&str> = spec.outputs.iter().map(|pin| pin.name.as_str()).collect();
    let mut unknown_inputs: Vec<&str> = case
        .inputs
        .keys()
        .map(String::as_str)
        .filter(|name| !input_names.contains(name))
        .collect();
    unknown_inputs.sort_unstable();
    if !unknown_inputs.is_empty() {
        return Err(error(
            path,
            format!(
                "nodes.{node_name} case '{}' has unknown input(s): {}",
                case.name,
                unknown_inputs.join(", ")
            ),
        ));
    }
    let missing_inputs: Vec<&str> = spec
        .inputs
        .iter()
        .filter(|pin| !case.inputs.contains_key(&pin.name) && !pin.has_default)
        .map(|pin| pin.name.as_str())
        .collect();
    if !missing_inputs.is_empty() {
        return Err(error(
            path,
            format!(
                "nodes.{node_name} case '{}' is missing input(s): {}",
                case.name,
                missing_inputs.join(", ")
            ),
        ));
    }
    if let Some(outputs) = &case.outputs {
        let mut unknown_outputs: Vec<&str> = outputs
            .keys()
            .map(String::as_str)
            .filter(|name| !output_names.contains(name))
            .collect();
        unknown_outputs.sort_unstable();
        if !unknown_outputs.is_empty() {
            return Err(error(
                path,
                format!(
                    "nodes.{node_name} case '{}' has unknown output(s): {}",
                    case.name,
                    unknown_outputs.join(", ")
                ),
            ));
        }
        let missing_outputs: Vec<&str> = output_names
            .iter()
            .copied()
            .filter(|name| !outputs.contains_key(*name))
            .collect();
        if !missing_outputs.is_empty() {
            return Err(error(
                path,
                format!(
                    "nodes.{node_name} case '{}' is missing output(s): {}",
                    case.name,
                    missing_outputs.join(", ")
                ),
            ));
        }
    }
    if case.error.is_some() && spec.error.is_none() {
        return Err(error(
            path,
            format!(
                "nodes.{node_name} case '{}' expects an error-pin failure, but the node declares no error output",
                case.name
            ),
        ));
    }
    Ok(())
}

fn walk_tests_files(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = Vec::new();
    let mut has_tests = false;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let path = entry.path();
        if path.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                subdirs.push(path);
            }
        } else if path.is_file() && name == TESTS_FILE {
            has_tests = true;
        }
    }
    if has_tests {
        found.push(dir.join(TESTS_FILE));
    }
    subdirs.sort();
    for subdir in subdirs {
        walk_tests_files(&subdir, found);
    }
}

/// Discover `.tests` files under a search root, excluding known vendor dirs.
pub fn discover_tests_files(root: &Path) -> Result<Vec<PathBuf>, TestsError> {
    if !root.is_dir() {
        return Err(TestsError::new(format!(
            "{}: tests search root is not a directory",
            root.display()
        )));
    }
    let mut found = Vec::new();
    walk_tests_files(root, &mut found);
    found.sort();
    Ok(found)
}

/// Discover all valid node test suites plus any discovery/validation errors.
pub fn discover_suites(root: &Path) -> DiscoveryResult {
    let root = resolve_path(root);
    if let Err(exc) = consume_catalog_fragments(&root) {
        return DiscoveryResult {
            suites: Vec::new(),
            errors: vec![exc.to_string()],
        };
    }
    let mut suites = Vec::new();
    let mut errors = Vec::new();
    let tests_files = match discover_tests_files(&root) {
        Ok(files) => files,
        Err(exc) => {
            return DiscoveryResult {
                suites: Vec::new(),
                errors: vec![exc.to_string()],
            };
        }
    };
    for tests_path in tests_files {
        let catalog_path = tests_path.with_file_name(SABER_FILE);
        if !catalog_path.is_file() {
            errors.push(format!(
                "{}: no sibling {} catalog found",
                tests_path.display(),
                SABER_FILE
            ));
            continue;
        }
        let catalog: Catalog = match load_catalog(&catalog_path) {
            Ok(catalog) => catalog,
            Err(exc) => {
                errors.push(exc.to_string());
                continue;
            }
        };
        let tests_by_node = match load_tests_file(&tests_path) {
            Ok(tests) => tests,
            Err(exc) => {
                errors.push(exc.to_string());
                continue;
            }
        };
        let mut names: Vec<String> = tests_by_node.keys().cloned().collect();
        names.sort();
        for node_name in names {
            let cases = tests_by_node.get(&node_name).cloned().unwrap_or_default();
            let Some(spec) = catalog.nodes.get(&node_name) else {
                errors.push(format!(
                    "{}: tests reference unknown node '{}' (not defined in {})",
                    tests_path.display(),
                    node_name,
                    catalog_path.display()
                ));
                continue;
            };
            let mut valid = true;
            for case in &cases {
                if let Err(exc) = validate_case_pins(case, spec, &tests_path, &node_name) {
                    errors.push(exc.to_string());
                    valid = false;
                    break;
                }
            }
            if !valid {
                continue;
            }
            if cases.is_empty() {
                continue;
            }
            suites.push(SuiteDescriptor {
                root: root.clone(),
                catalog_path: catalog_path.clone(),
                tests_path: tests_path.clone(),
                node_name,
                cases,
            });
        }
    }
    DiscoveryResult { suites, errors }
}


mod runner;

pub use runner::{run_node_suite, run_suite_isolated, run_test_suites};
