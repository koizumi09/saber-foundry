//! Rust node harness generation, compilation, and artifact caching.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use saber_wire::{format_type, parse_type, TypeSpec, RUST_WORKER_SUPPORT_SOURCE};

use crate::catalog::NodeSpec;
use crate::compiler::{CompiledNodeArtifact, NodeError};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn hex_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn rust_string_literal(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string())
}

fn rust_type(spec: &TypeSpec) -> String {
    match spec {
        TypeSpec::Bool => "bool".to_string(),
        TypeSpec::Int => "i64".to_string(),
        TypeSpec::Float => "f64".to_string(),
        TypeSpec::String => "String".to_string(),
        TypeSpec::Bytes => "Vec<u8>".to_string(),
        TypeSpec::Any => "SaberValue".to_string(),
        TypeSpec::List(item) => format!("Vec<{}>", rust_type(item)),
        TypeSpec::Map(item) => format!("HashMap<String, {}>", rust_type(item)),
        TypeSpec::Resource(name) => name.clone(),
    }
}

fn strip_inner_attributes(source: &str) -> String {
    let mut output = String::new();
    let mut in_attribute = false;
    let mut bracket_depth: i64 = 0;
    let mut seen_leading = false;
    for line in source.split_inclusive('\n') {
        let stripped = line.trim_start();
        if in_attribute {
            bracket_depth += line.matches('[').count() as i64 - line.matches(']').count() as i64;
            output.push_str("//");
            output.push_str(line);
            if bracket_depth <= 0 {
                in_attribute = false;
            }
            continue;
        }
        if !seen_leading {
            if stripped.is_empty() || stripped.starts_with("//") || stripped.starts_with("/*") {
                output.push_str(line);
                continue;
            }
            if stripped.starts_with("#![") {
                in_attribute = true;
                bracket_depth = line.matches('[').count() as i64 - line.matches(']').count() as i64;
                output.push_str("//");
                output.push_str(line);
                if bracket_depth <= 0 {
                    in_attribute = false;
                }
                continue;
            }
            seen_leading = true;
        }
        output.push_str(line);
    }
    output
}

struct TypeConstants {
    entries: Vec<(String, String)>,
    by_key: HashMap<String, String>,
}

impl TypeConstants {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            by_key: HashMap::new(),
        }
    }

    fn register(&mut self, spec: &TypeSpec) -> String {
        let key = format_type(spec);
        if let Some(name) = self.by_key.get(&key) {
            return name.clone();
        }
        let expression = match spec {
            TypeSpec::Bool => "__SaberType::Bool".to_string(),
            TypeSpec::Int => "__SaberType::Int".to_string(),
            TypeSpec::Float => "__SaberType::Float".to_string(),
            TypeSpec::String => "__SaberType::String".to_string(),
            TypeSpec::Bytes => "__SaberType::Bytes".to_string(),
            TypeSpec::Any => "__SaberType::Any".to_string(),
            TypeSpec::List(item) => {
                let inner = self.register(item);
                format!("__SaberType::List(&{inner})")
            }
            TypeSpec::Map(item) => {
                let inner = self.register(item);
                format!("__SaberType::Map(&{inner})")
            }
            TypeSpec::Resource(name) => {
                let _ = name;
                "__SaberType::Any".to_string()
            }
        };
        let name = format!("__SABER_TYPE_{}", self.entries.len());
        self.entries.push((name.clone(), expression));
        self.by_key.insert(key, name.clone());
        name
    }
}

fn input_conversion_expr(spec: &TypeSpec, value: &str, path: &str) -> String {
    match spec {
        TypeSpec::Bool => format!("__saber_as_bool({value}, {path})"),
        TypeSpec::Int => format!("__saber_as_i64({value}, {path})"),
        TypeSpec::Float => format!("__saber_as_f64({value}, {path})"),
        TypeSpec::String => format!("__saber_as_string({value}, {path})"),
        TypeSpec::Bytes => format!("__saber_as_bytes({value}, {path})"),
        TypeSpec::Any => format!("Ok::<SaberValue, String>(({value}).clone())"),
        TypeSpec::List(item) => {
            let inner = input_conversion_expr(item, "__v", "__p");
            format!("__saber_as_list({value}, {path}, |__v, __p| {inner})")
        }
        TypeSpec::Map(item) => {
            let inner = input_conversion_expr(item, "__v", "__p");
            format!("__saber_as_map({value}, {path}, |__v, __p| {inner})")
        }
        TypeSpec::Resource(_) => unreachable!("resource pins are rejected by catalog validation"),
    }
}

fn output_conversion_expr(spec: &TypeSpec, value: &str) -> String {
    match spec {
        TypeSpec::Bool => format!("__saber_from_bool({value})"),
        TypeSpec::Int => format!("__saber_from_i64({value})"),
        TypeSpec::Float => format!("__saber_from_f64({value})"),
        TypeSpec::String => format!("__saber_from_string({value})"),
        TypeSpec::Bytes => format!("__saber_from_bytes({value})"),
        TypeSpec::Any => value.to_string(),
        TypeSpec::List(item) => {
            let inner = output_conversion_expr(item, "__v");
            format!("__saber_from_list({value}, |__v| {inner})")
        }
        TypeSpec::Map(item) => {
            let inner = output_conversion_expr(item, "__v");
            format!("__saber_from_map({value}, |__v| {inner})")
        }
        TypeSpec::Resource(_) => unreachable!("resource pins are rejected by catalog validation"),
    }
}

struct HarnessGenerator<'a> {
    spec: &'a NodeSpec,
    script_path: &'a Path,
    input_types: Vec<TypeSpec>,
    output_types: Vec<TypeSpec>,
}

impl<'a> HarnessGenerator<'a> {
    fn new(spec: &'a NodeSpec, script_path: &'a Path) -> Result<Self, NodeError> {
        let mut input_types = Vec::new();
        for pin in &spec.inputs {
            let parsed = parse_type(pin.type_name.trim()).map_err(|exc| {
                NodeError::compile(
                    format!(
                        "node '{}': cannot generate Rust harness: {}",
                        spec.name, exc.message
                    ),
                    Some("rust"),
                )
            })?;
            input_types.push(parsed);
        }
        let mut output_types = Vec::new();
        for pin in &spec.outputs {
            let parsed = parse_type(pin.type_name.trim()).map_err(|exc| {
                NodeError::compile(
                    format!(
                        "node '{}': cannot generate Rust harness: {}",
                        spec.name, exc.message
                    ),
                    Some("rust"),
                )
            })?;
            output_types.push(parsed);
        }
        Ok(Self {
            spec,
            script_path,
            input_types,
            output_types,
        })
    }

    fn generate(&self) -> String {
        let mut constants = TypeConstants::new();
        let input_pin_names: Vec<(String, String)> = self
            .spec
            .inputs
            .iter()
            .zip(self.input_types.iter())
            .map(|(pin, spec)| (pin.name.clone(), constants.register(spec)))
            .collect();
        let output_pin_names: Vec<(String, String)> = self
            .spec
            .outputs
            .iter()
            .zip(self.output_types.iter())
            .map(|(pin, spec)| (pin.name.clone(), constants.register(spec)))
            .collect();

        let include_path = rust_string_literal(&self.script_path.to_string_lossy());
        let mut out = String::new();
        out.push_str(RUST_WORKER_SUPPORT_SOURCE);
        out.push('\n');
        out.push_str("mod __saber_node {\n    include!(");
        out.push_str(&include_path);
        out.push_str(");\n    use super::*;\n}\n\n");

        for (name, expression) in &constants.entries {
            out.push_str(&format!(
                "const {name}: __SaberType = {expression};\n"
            ));
        }
        out.push('\n');

        out.push_str("const __SABER_INPUT_PINS: &[(&str, &__SaberType)] = &[\n");
        for (name, type_name) in &input_pin_names {
            out.push_str(&format!(
                "    ({}, &{}),\n",
                rust_string_literal(name),
                type_name
            ));
        }
        out.push_str("];\n");
        out.push_str("const __SABER_OUTPUT_PINS: &[(&str, &__SaberType)] = &[\n");
        for (name, type_name) in &output_pin_names {
            out.push_str(&format!(
                "    ({}, &{}),\n",
                rust_string_literal(name),
                type_name
            ));
        }
        out.push_str("];\n\n");

        out.push_str(
            "pub fn __saber_dispatch(__inputs: &[u8]) -> Result<Vec<u8>, (u8, String, String)> {\n",
        );
        out.push_str(
            "    let __outcome = catch_unwind(AssertUnwindSafe(|| -> Result<Vec<u8>, (u8, String, String)> {\n",
        );
        out.push_str(
            "        let __values = __saber_decode_payload(__inputs, __SABER_INPUT_PINS, \"input\")\n",
        );
        out.push_str(
            "            .map_err(|message| (2u8, \"DecodeError\".to_string(), message))?;\n",
        );
        for (index, (pin, type_spec)) in self
            .spec
            .inputs
            .iter()
            .zip(self.input_types.iter())
            .enumerate()
        {
            let path = rust_string_literal(&format!("input '{}'", pin.name));
            let conversion = input_conversion_expr(
                type_spec,
                &format!("&__values[{index}]"),
                &path,
            );
            out.push_str(&format!(
                "        let __arg{index}: {} = ({conversion})\n",
                rust_type(type_spec)
            ));
            out.push_str(
                "            .map_err(|message| (2u8, \"DecodeError\".to_string(), message))?;\n",
            );
        }
        let arg_names: Vec<String> = (0..self.input_types.len())
            .map(|index| format!("__arg{index}"))
            .collect();
        let call = format!(
            "__saber_node::{}({})",
            self.spec.name,
            arg_names.join(", ")
        );
        match self.output_types.len() {
            0 => {
                out.push_str(&format!("        let __ret: () = {call};\n"));
                out.push_str("        let _ = __ret;\n");
                out.push_str("        let __output_values: Vec<SaberValue> = Vec::new();\n");
            }
            1 => {
                out.push_str(&format!(
                    "        let __out0: {} = {call};\n",
                    rust_type(&self.output_types[0])
                ));
                let conversion = output_conversion_expr(&self.output_types[0], "__out0");
                out.push_str(&format!(
                    "        let __output_values: Vec<SaberValue> = vec![{conversion}];\n"
                ));
            }
            _ => {
                let types = self
                    .output_types
                    .iter()
                    .map(rust_type)
                    .collect::<Vec<_>>()
                    .join(", ");
                let names = (0..self.output_types.len())
                    .map(|index| format!("__out{index}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push_str(&format!("        let ({names}): ({types}) = {call};\n"));
                out.push_str("        let __output_values: Vec<SaberValue> = vec![\n");
                for (index, type_spec) in self.output_types.iter().enumerate() {
                    let conversion =
                        output_conversion_expr(type_spec, &format!("__out{index}"));
                    out.push_str(&format!("            {conversion},\n"));
                }
                out.push_str("        ];\n");
            }
        }
        out.push_str(
            "        let __encoded = __saber_encode_payload(&__output_values, __SABER_OUTPUT_PINS, \"output\")\n",
        );
        out.push_str(
            "            .map_err(|message| (1u8, \"PayloadError\".to_string(), message))?;\n",
        );
        out.push_str("        Ok(__encoded)\n");
        out.push_str("    }));\n");
        out.push_str("    match __outcome {\n");
        out.push_str("        Ok(result) => result,\n");
        out.push_str("        Err(payload) => {\n");
        out.push_str("            let message = if let Some(text) = payload.downcast_ref::<&str>() {\n");
        out.push_str("                (*text).to_string()\n");
        out.push_str("            } else if let Some(text) = payload.downcast_ref::<String>() {\n");
        out.push_str("                text.clone()\n");
        out.push_str("            } else {\n");
        out.push_str("                \"panic\".to_string()\n");
        out.push_str("            };\n");
        out.push_str("            Err((1u8, \"panic\".to_string(), message))\n");
        out.push_str("        }\n");
        out.push_str("    }\n");
        out.push_str("}\n\n");
        out.push_str("fn main() {\n");
        out.push_str(&format!(
            "    let code = __saber_worker_main(__saber_open_transport, {}, __saber_dispatch);\n",
            rust_string_literal(&self.spec.name)
        ));
        out.push_str("    std::process::exit(code);\n");
        out.push_str("}\n");
        out
    }
}

fn temp_path(cache_dir: &Path, prefix: &str, suffix: &str) -> PathBuf {
    cache_dir.join(format!(
        "{}{}_{}{}",
        prefix,
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::Relaxed),
        suffix
    ))
}

fn file_digest(path: &Path) -> Result<String, NodeError> {
    let bytes = fs::read(path).map_err(|exc| {
        NodeError::compile(
            format!("cannot read Rust helper file '{}': {exc}", path.display()),
            Some("rust"),
        )
    })?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(hex_digest(&hasher.finalize()))
}

fn helper_fingerprints(spec: &NodeSpec) -> Result<Vec<(String, String)>, NodeError> {
    let catalog_root = spec
        .catalog_dir
        .as_ref()
        .map(|path| crate::catalog::resolve_path(path))
        .or_else(|| {
            spec.script
                .as_ref()
                .and_then(|path| path.parent().map(crate::catalog::resolve_path))
        });
    let mut entries = Vec::new();
    for helper in &spec.files {
        let resolved = crate::catalog::resolve_path(helper);
        let label = match &catalog_root {
            Some(root) => resolved
                .strip_prefix(root)
                .map(|relative| relative.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| resolved.to_string_lossy().to_string()),
            None => resolved.to_string_lossy().to_string(),
        };
        let digest = file_digest(&resolved)?;
        entries.push((label, digest));
    }
    entries.sort();
    Ok(entries)
}

fn harness_key(
    spec: &NodeSpec,
    script: &Path,
    source: &str,
    support: &str,
    helpers: &[(String, String)],
) -> String {
    let mut hasher = Sha256::new();
    let mut update = |bytes: &[u8]| {
        hasher.update(bytes);
        hasher.update([0u8]);
    };
    update(b"v2");
    update(support.as_bytes());
    update(
        crate::catalog::resolve_path(script)
            .to_string_lossy()
            .as_bytes(),
    );
    update(source.as_bytes());
    update(spec.name.as_bytes());
    update(spec.language_version.as_deref().unwrap_or("").as_bytes());
    let inputs = spec
        .inputs
        .iter()
        .map(|pin| {
            parse_type(pin.type_name.trim())
                .map(|spec| format_type(&spec))
                .unwrap_or_else(|_| pin.type_name.clone())
        })
        .collect::<Vec<_>>()
        .join(",");
    let outputs = spec
        .outputs
        .iter()
        .map(|pin| {
            parse_type(pin.type_name.trim())
                .map(|spec| format_type(&spec))
                .unwrap_or_else(|_| pin.type_name.clone())
        })
        .collect::<Vec<_>>()
        .join(",");
    update(inputs.as_bytes());
    update(b"->");
    update(outputs.as_bytes());
    for (label, digest) in helpers {
        update(format!("file:{label}:{digest}").as_bytes());
    }
    if !spec.files.is_empty() {
        update(b"mode:cargo");
    }
    hex_digest(&hasher.finalize())
}

fn compile_with_rustc(
    spec: &NodeSpec,
    script: &Path,
    source: &str,
    cache_dir: &Path,
    binary: &Path,
) -> Result<(), NodeError> {
    let rustc = std::env::var("SABER_RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let sanitized = strip_inner_attributes(source);
    let mut cleanup: Vec<PathBuf> = Vec::new();
    let include_path = if sanitized != source {
        let path = temp_path(cache_dir, "saber_source_", ".rs");
        fs::write(&path, &sanitized).map_err(|exc| {
            NodeError::compile(
                format!("node '{}': failed to build Rust harness: {exc}", spec.name),
                Some("rust"),
            )
        })?;
        cleanup.push(path.clone());
        path
    } else {
        crate::catalog::resolve_path(script)
    };
    let generator = HarnessGenerator::new(spec, &include_path)?;
    let harness_source = generator.generate();
    let harness_path = temp_path(cache_dir, "saber_harness_", ".rs");
    fs::write(&harness_path, harness_source).map_err(|exc| {
        NodeError::compile(
            format!("node '{}': failed to build Rust harness: {exc}", spec.name),
            Some("rust"),
        )
    })?;
    cleanup.push(harness_path.clone());
    let output_temp = temp_path(cache_dir, "saber_build_", suffix);
    cleanup.push(output_temp.clone());
    let completed = Command::new(&rustc)
        .arg("--edition=2021")
        .arg(&harness_path)
        .arg("-o")
        .arg(&output_temp)
        .output();
    let result = match completed {
        Ok(output) => {
            if output.status.success() {
                if let Err(exc) = fs::rename(&output_temp, binary) {
                    Err(NodeError::compile(
                        format!("node '{}': failed to build Rust harness: {exc}", spec.name),
                        Some("rust"),
                    ))
                } else {
                    Ok(())
                }
            } else {
                let mut details = String::from_utf8_lossy(&output.stderr).trim().to_string();
                if details.is_empty() {
                    details = String::from_utf8_lossy(&output.stdout).trim().to_string();
                }
                if details.is_empty() {
                    details = "rustc exited without diagnostics".to_string();
                }
                if sanitized != source {
                    details = details.replace(
                        &include_path.to_string_lossy().to_string(),
                        &crate::catalog::resolve_path(script)
                            .to_string_lossy()
                            .to_string(),
                    );
                }
                Err(NodeError::compile(
                    format!(
                        "node '{}' failed to compile Rust script '{}':\n{}",
                        spec.name,
                        script.display(),
                        details
                    ),
                    Some("rust"),
                ))
            }
        }
        Err(exc) => Err(NodeError::compile(
            if exc.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "node '{}': Rust compiler '{}' was not found; install Rust (rustc) or set SABER_RUSTC",
                    spec.name, rustc
                )
            } else {
                format!(
                    "node '{}': failed to run Rust compiler '{}': {exc}",
                    spec.name, rustc
                )
            },
            Some("rust"),
        )),
    };
    for path in cleanup {
        let _ = fs::remove_file(path);
    }
    result
}

#[derive(Debug, Clone)]
enum TomlValue {
    String(String),
    Bool(bool),
    Int(i64),
    Float(f64),
    Array(Vec<TomlValue>),
    Table(Vec<(String, TomlValue)>),
}

fn strip_toml_comment(line: &str) -> String {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (index, ch) in line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '#' => return line[..index].to_string(),
                _ => {}
            }
        }
    }
    line.to_string()
}

struct TomlParser<'a> {
    chars: Vec<char>,
    pos: usize,
    _text: &'a str,
}

impl<'a> TomlParser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            chars: text.chars().collect(),
            pos: 0,
            _text: text,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn parse_string(&mut self) -> Result<String, String> {
        let quote = self.peek().ok_or_else(|| "expected string".to_string())?;
        self.pos += 1;
        if quote == '\'' {
            let mut out = String::new();
            while let Some(ch) = self.peek() {
                self.pos += 1;
                if ch == '\'' {
                    return Ok(out);
                }
                out.push(ch);
            }
            return Err("unterminated literal string".to_string());
        }
        let mut raw = String::from("\"");
        let mut escaped = false;
        while let Some(ch) = self.peek() {
            self.pos += 1;
            raw.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                return serde_json::from_str(&raw).map_err(|exc| format!("invalid string: {exc}"));
            }
        }
        Err("unterminated string".to_string())
    }

    fn parse_key(&mut self) -> Result<String, String> {
        self.skip_ws();
        if matches!(self.peek(), Some('"') | Some('\'')) {
            return self.parse_string();
        }
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch.is_alphanumeric() || ch == '_' || ch == '-' {
                self.pos += 1;
            } else {
                break;
            }
        }
        if start == self.pos {
            return Err("expected key".to_string());
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    fn parse_value(&mut self) -> Result<TomlValue, String> {
        self.skip_ws();
        match self.peek() {
            Some('"') | Some('\'') => Ok(TomlValue::String(self.parse_string()?)),
            Some('[') => {
                self.pos += 1;
                let mut values = Vec::new();
                loop {
                    self.skip_ws();
                    if self.peek() == Some(']') {
                        self.pos += 1;
                        return Ok(TomlValue::Array(values));
                    }
                    values.push(self.parse_value()?);
                    self.skip_ws();
                    match self.peek() {
                        Some(',') => self.pos += 1,
                        Some(']') => {
                            self.pos += 1;
                            return Ok(TomlValue::Array(values));
                        }
                        _ => return Err("expected ',' or ']' in array".to_string()),
                    }
                }
            }
            Some('{') => {
                self.pos += 1;
                let mut entries = Vec::new();
                loop {
                    self.skip_ws();
                    if self.peek() == Some('}') {
                        self.pos += 1;
                        return Ok(TomlValue::Table(entries));
                    }
                    let key = self.parse_key()?;
                    self.skip_ws();
                    if self.peek() != Some('=') {
                        return Err("expected '=' in inline table".to_string());
                    }
                    self.pos += 1;
                    let value = self.parse_value()?;
                    entries.push((key, value));
                    self.skip_ws();
                    match self.peek() {
                        Some(',') => self.pos += 1,
                        Some('}') => {
                            self.pos += 1;
                            return Ok(TomlValue::Table(entries));
                        }
                        _ => return Err("expected ',' or '}' in inline table".to_string()),
                    }
                }
            }
            _ => {
                let start = self.pos;
                while let Some(ch) = self.peek() {
                    if ch.is_whitespace() || matches!(ch, ',' | ']' | '}') {
                        break;
                    }
                    self.pos += 1;
                }
                let token: String = self.chars[start..self.pos].iter().collect();
                match token.as_str() {
                    "true" => Ok(TomlValue::Bool(true)),
                    "false" => Ok(TomlValue::Bool(false)),
                    _ => {
                        if let Ok(value) = token.parse::<i64>() {
                            Ok(TomlValue::Int(value))
                        } else if let Ok(value) = token.parse::<f64>() {
                            Ok(TomlValue::Float(value))
                        } else {
                            Err(format!("unsupported TOML value '{token}'"))
                        }
                    }
                }
            }
        }
    }
}

fn parse_toml_document(text: &str) -> Result<Vec<(String, Vec<(String, TomlValue)>)>, String> {
    let mut sections: Vec<(String, Vec<(String, TomlValue)>)> = Vec::new();
    let mut current_name = String::new();
    let mut current_entries: Vec<(String, TomlValue)> = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut index = 0usize;
    while index < lines.len() {
        let line = strip_toml_comment(lines[index]);
        let trimmed = line.trim();
        index += 1;
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.contains('=') {
            if !current_name.is_empty() || !current_entries.is_empty() {
                sections.push((current_name.clone(), current_entries));
                current_entries = Vec::new();
            }
            current_name = trimmed
                .trim_start_matches('[')
                .trim_end_matches(']')
                .trim()
                .to_string();
            continue;
        }
        let mut statement = line.trim().to_string();
        let mut depth = 0i32;
        for ch in statement.chars() {
            match ch {
                '[' | '{' => depth += 1,
                ']' | '}' => depth -= 1,
                _ => {}
            }
        }
        while depth > 0 && index < lines.len() {
            statement.push('\n');
            statement.push_str(&strip_toml_comment(lines[index]));
            for ch in lines[index].chars() {
                match ch {
                    '[' | '{' => depth += 1,
                    ']' | '}' => depth -= 1,
                    _ => {}
                }
            }
            index += 1;
        }
        let mut parser = TomlParser::new(&statement);
        let key = parser.parse_key()?;
        parser.skip_ws();
        if parser.peek() != Some('=') {
            return Err("expected '='".to_string());
        }
        parser.pos += 1;
        let value = parser.parse_value()?;
        parser.skip_ws();
        if parser.pos != parser.chars.len() && !parser.chars[parser.pos..].iter().all(|c| c.is_whitespace()) {
            return Err("unexpected trailing TOML input".to_string());
        }
        current_entries.push((key, value));
    }
    sections.push((current_name, current_entries));
    Ok(sections)
}

fn toml_key(name: &str) -> String {
    if !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        name.to_string()
    } else {
        serde_json::to_string(name).unwrap_or_else(|_| "\"\"".to_string())
    }
}

fn toml_value(value: &TomlValue) -> String {
    match value {
        TomlValue::String(value) => serde_json::to_string(value).unwrap_or_default(),
        TomlValue::Bool(value) => value.to_string(),
        TomlValue::Int(value) => value.to_string(),
        TomlValue::Float(value) => {
            if value.fract() == 0.0 {
                format!("{value:.1}")
            } else {
                value.to_string()
            }
        }
        TomlValue::Array(values) => {
            let items: Vec<String> = values.iter().map(toml_value).collect();
            format!("[{}]", items.join(", "))
        }
        TomlValue::Table(entries) => {
            let mut keys: Vec<&String> = entries.iter().map(|(key, _)| key).collect();
            keys.sort();
            let mut parts = Vec::new();
            for key in keys {
                if let Some((_, value)) = entries.iter().find(|(candidate, _)| candidate == key) {
                    parts.push(format!("{} = {}", toml_key(key), toml_value(value)));
                }
            }
            format!("{{ {} }}", parts.join(", "))
        }
    }
}

fn parse_cargo_dependencies(
    manifest_path: Option<&Path>,
) -> Result<(String, String), NodeError> {
    let Some(manifest_path) = manifest_path else {
        return Ok(("2021".to_string(), String::new()));
    };
    let raw = fs::read_to_string(manifest_path).map_err(|exc| {
        NodeError::compile(
            format!(
                "cannot read Cargo manifest '{}': {exc}",
                manifest_path.display()
            ),
            Some("rust"),
        )
    })?;
    let sections = parse_toml_document(&raw).map_err(|message| {
        NodeError::compile(
            format!(
                "invalid Cargo manifest '{}': {message}",
                manifest_path.display()
            ),
            Some("rust"),
        )
    })?;
    let mut edition = "2021".to_string();
    if let Some((_, entries)) = sections.iter().find(|(name, _)| name == "package") {
        if let Some((_, TomlValue::String(value))) =
            entries.iter().find(|(key, _)| key == "edition")
        {
            if !value.trim().is_empty() {
                edition = value.trim().to_string();
            }
        }
    }
    let dependencies = sections
        .iter()
        .find(|(name, _)| name == "dependencies")
        .map(|(_, entries)| entries)
        .cloned()
        .unwrap_or_default();
    let mut names: Vec<String> = dependencies.iter().map(|(key, _)| key.clone()).collect();
    names.sort();
    let mut lines = Vec::new();
    for name in names {
        let (_, mut value) = dependencies
            .iter()
            .find(|(key, _)| *key == name)
            .cloned()
            .unwrap();
        if let TomlValue::Table(entries) = &mut value {
            if let Some((_, TomlValue::String(raw_path))) =
                entries.iter().find(|(key, _)| key == "path")
            {
                let dep_path = Path::new(raw_path);
                let resolved = if dep_path.is_absolute() {
                    dep_path.to_path_buf()
                } else {
                    manifest_path
                        .parent()
                        .unwrap_or(Path::new("."))
                        .join(dep_path)
                };
                let resolved = crate::catalog::resolve_path(&resolved);
                if let Some((_, slot)) = entries.iter_mut().find(|(key, _)| key == "path") {
                    *slot = TomlValue::String(resolved.to_string_lossy().replace('\\', "/"));
                }
            }
        } else if !matches!(value, TomlValue::String(_)) {
            return Err(NodeError::compile(
                format!(
                    "Cargo manifest '{}': dependency '{name}' must be a version string or table",
                    manifest_path.display()
                ),
                Some("rust"),
            ));
        }
        lines.push(format!("{} = {}", toml_key(&name), toml_value(&value)));
    }
    Ok((edition, lines.join("\n")))
}

fn staged_relative_path(path: &Path, catalog_root: &Path) -> Result<PathBuf, NodeError> {
    let resolved = crate::catalog::resolve_path(path);
    resolved.strip_prefix(catalog_root).map(|p| p.to_path_buf()).map_err(|_| {
        NodeError::compile(
            format!(
                "Rust node dependency '{}' must stay inside the catalog directory",
                resolved.display()
            ),
            Some("rust"),
        )
    })
}

fn compile_with_cargo(
    spec: &NodeSpec,
    script: &Path,
    source: &str,
    cache_dir: &Path,
    binary: &Path,
    key: &str,
) -> Result<(), NodeError> {
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let catalog_root = spec
        .catalog_dir
        .as_ref()
        .map(|path| crate::catalog::resolve_path(path))
        .unwrap_or_else(|| {
            script
                .parent()
                .map(crate::catalog::resolve_path)
                .unwrap_or_else(|| PathBuf::from("."))
        });
    let build_dir = temp_path(cache_dir, "saber_cargo_", "");
    fs::create_dir_all(build_dir.join("src")).map_err(|exc| {
        NodeError::compile(
            format!(
                "node '{}': cannot create Rust build directory '{}': {exc}",
                spec.name,
                build_dir.display()
            ),
            Some("rust"),
        )
    })?;
    let package_name = format!("saber_node_{}", &key[..12.min(key.len())]);
    let result: Result<(), NodeError> = (|| {
        let src_dir = build_dir.join("src");
        let script_rel = staged_relative_path(script, &catalog_root)?;
        let staged_script = src_dir.join(&script_rel);
        if let Some(parent) = staged_script.parent() {
            fs::create_dir_all(parent).map_err(|exc| {
                NodeError::compile(
                    format!("node '{}': failed to stage Rust script: {exc}", spec.name),
                    Some("rust"),
                )
            })?;
        }
        fs::write(&staged_script, source).map_err(|exc| {
            NodeError::compile(
                format!("node '{}': failed to stage Rust script: {exc}", spec.name),
                Some("rust"),
            )
        })?;
        let mut path_replacements: HashMap<String, String> = HashMap::new();
        path_replacements.insert(
            staged_script.to_string_lossy().to_string(),
            crate::catalog::resolve_path(script)
                .to_string_lossy()
                .to_string(),
        );
        let mut manifest_path: Option<PathBuf> = None;
        for helper in &spec.files {
            let resolved = crate::catalog::resolve_path(helper);
            let rel = staged_relative_path(&resolved, &catalog_root)?;
            if resolved.file_name().and_then(|name| name.to_str()) == Some("Cargo.toml") {
                if manifest_path.is_none() {
                    manifest_path = Some(resolved);
                }
                continue;
            }
            if resolved.file_name().and_then(|name| name.to_str()) == Some("Cargo.lock") {
                fs::copy(&resolved, build_dir.join("Cargo.lock")).map_err(|exc| {
                    NodeError::compile(
                        format!("node '{}': failed to stage Cargo.lock: {exc}", spec.name),
                        Some("rust"),
                    )
                })?;
                continue;
            }
            let destination = src_dir.join(&rel);
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent).map_err(|exc| {
                    NodeError::compile(
                        format!("node '{}': failed to stage Rust helper: {exc}", spec.name),
                        Some("rust"),
                    )
                })?;
            }
            fs::copy(&resolved, &destination).map_err(|exc| {
                NodeError::compile(
                    format!(
                        "failed to stage Rust helper file '{}': {exc}",
                        resolved.display()
                    ),
                    Some("rust"),
                )
            })?;
            path_replacements.insert(
                destination.to_string_lossy().to_string(),
                resolved.to_string_lossy().to_string(),
            );
        }
        let harness_rel = script_rel
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join("__saber_main.rs");
        let harness_path = src_dir.join(&harness_rel);
        if let Some(parent) = harness_path.parent() {
            fs::create_dir_all(parent).map_err(|exc| {
                NodeError::compile(
                    format!("node '{}': failed to stage harness: {exc}", spec.name),
                    Some("rust"),
                )
            })?;
        }
        let staged_script_abs =
            crate::catalog::resolve_path(&staged_script);
        let generator = HarnessGenerator::new(spec, &staged_script_abs)?;
        let harness_source = generator.generate();
        fs::write(&harness_path, harness_source).map_err(|exc| {
            NodeError::compile(
                format!("node '{}': failed to stage harness: {exc}", spec.name),
                Some("rust"),
            )
        })?;
        path_replacements.insert(
            harness_path.to_string_lossy().to_string(),
            format!(
                "{} (generated harness)",
                crate::catalog::resolve_path(script).to_string_lossy()
            ),
        );
        let (edition, dep_lines) = parse_cargo_dependencies(manifest_path.as_deref())?;
        let manifest_bin_path = Path::new("src")
            .join(&harness_rel)
            .to_string_lossy()
            .replace('\\', "/");
        let manifest_source = format!(
            "[package]\nname = \"{package_name}\"\nversion = \"0.0.0\"\nedition = \"{edition}\"\n\n[[bin]]\nname = \"{package_name}\"\npath = \"{manifest_bin_path}\"\n\n[dependencies]\n{dep_lines}\n\n[workspace]\n"
        );
        fs::write(build_dir.join("Cargo.toml"), manifest_source).map_err(|exc| {
            NodeError::compile(
                format!("node '{}': failed to write Cargo manifest: {exc}", spec.name),
                Some("rust"),
            )
        })?;
        let cargo = std::env::var("SABER_CARGO").unwrap_or_else(|_| "cargo".to_string());
        let target_dir = build_dir.join("target");
        let completed = Command::new(&cargo)
            .arg("build")
            .arg("--release")
            .arg("--manifest-path")
            .arg(build_dir.join("Cargo.toml"))
            .env("CARGO_TARGET_DIR", &target_dir)
            .output();
        let output = match completed {
            Ok(output) => output,
            Err(exc) => {
                return Err(NodeError::compile(
                    if exc.kind() == std::io::ErrorKind::NotFound {
                        format!(
                            "node '{}': Cargo compiler '{}' was not found; install Rust (Cargo) or set SABER_CARGO",
                            spec.name, cargo
                        )
                    } else {
                        format!(
                            "node '{}': failed to run Cargo compiler '{}': {exc}",
                            spec.name, cargo
                        )
                    },
                    Some("rust"),
                ))
            }
        };
        if !output.status.success() {
            let mut details = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if details.is_empty() {
                details = String::from_utf8_lossy(&output.stdout).trim().to_string();
            }
            if details.is_empty() {
                details = "cargo exited without diagnostics".to_string();
            }
            let mut pairs: Vec<(&String, &String)> = path_replacements.iter().collect();
            pairs.sort_by_key(|(staged, _)| std::cmp::Reverse(staged.len()));
            for (staged, original) in pairs {
                details = details.replace(staged, original);
            }
            return Err(NodeError::compile(
                format!(
                    "node '{}' failed to compile Rust script '{}':\n{}",
                    spec.name,
                    script.display(),
                    details
                ),
                Some("rust"),
            ));
        }
        let built_binary = target_dir
            .join("release")
            .join(format!("{package_name}{suffix}"));
        if !built_binary.is_file() {
            return Err(NodeError::compile(
                format!(
                    "node '{}': Cargo build produced no binary at {}",
                    spec.name,
                    built_binary.display()
                ),
                Some("rust"),
            ));
        }
        fs::rename(&built_binary, binary).map_err(|exc| {
            NodeError::compile(
                format!(
                    "node '{}': failed to store Rust binary '{}': {exc}",
                    spec.name,
                    binary.display()
                ),
                Some("rust"),
            )
        })?;
        Ok(())
    })();
    let _ = fs::remove_dir_all(&build_dir);
    result
}

pub fn compile_rust_node(spec: &NodeSpec) -> Result<CompiledNodeArtifact, NodeError> {
    let Some(script) = &spec.script else {
        return Err(NodeError::setup(
            format!("node '{}' has no Rust script", spec.name),
            Some("rust"),
        ));
    };
    let source = fs::read_to_string(script).map_err(|exc| {
        NodeError::compile(
            format!(
                "node '{}': cannot read Rust script '{}': {exc}",
                spec.name,
                script.display()
            ),
            Some("rust"),
        )
    })?;
    let helpers = helper_fingerprints(spec)?;
    let support = RUST_WORKER_SUPPORT_SOURCE;
    let key = harness_key(spec, script, &source, support, &helpers);
    let cache_dir = std::env::var_os("SABER_RUST_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("saber-foundry-rust-cache"));
    fs::create_dir_all(&cache_dir).map_err(|exc| {
        NodeError::compile(
            format!(
                "node '{}': cannot create Rust cache directory '{}': {exc}",
                spec.name,
                cache_dir.display()
            ),
            Some("rust"),
        )
    })?;
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let binary = cache_dir.join(format!(
        "saber_rust_{}{}",
        &key[..24.min(key.len())],
        suffix
    ));
    if !binary.is_file() {
        if spec.files.is_empty() {
            compile_with_rustc(spec, script, &source, &cache_dir, &binary)?;
        } else {
            compile_with_cargo(spec, script, &source, &cache_dir, &binary, &key)?;
        }
    }
    let artifact = CompiledNodeArtifact {
        node_name: spec.name.clone(),
        language: "rust".to_string(),
        artifact_kind: "rust-binary".to_string(),
        cache_key: format!(
            "rust:{}",
            binary
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
        ),
        path: Some(binary),
    };
    Ok(artifact)
}
