//! Minimal Cargo manifest/TOML handling and Cargo-based Rust node builds.

use super::*;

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

type TomlSection = (String, Vec<(String, TomlValue)>);

fn parse_toml_document(text: &str) -> Result<Vec<TomlSection>, String> {
    let mut sections: Vec<TomlSection> = Vec::new();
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
        if parser.pos != parser.chars.len()
            && !parser.chars[parser.pos..].iter().all(|c| c.is_whitespace())
        {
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

fn parse_cargo_dependencies(manifest_path: Option<&Path>) -> Result<(String, String), NodeError> {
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
    resolved
        .strip_prefix(catalog_root)
        .map(|p| p.to_path_buf())
        .map_err(|_| {
            NodeError::compile(
                format!(
                    "Rust node dependency '{}' must stay inside the catalog directory",
                    resolved.display()
                ),
                Some("rust"),
            )
        })
}

pub(super) fn compile_with_cargo(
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
        let sanitized = strip_inner_attributes(source);
        fs::write(&staged_script, &sanitized).map_err(|exc| {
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
        let staged_script_abs = crate::catalog::resolve_path(&staged_script);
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
                format!(
                    "node '{}': failed to write Cargo manifest: {exc}",
                    spec.name
                ),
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
