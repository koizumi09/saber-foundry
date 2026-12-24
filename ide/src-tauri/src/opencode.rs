use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const OPENCODE_TIMEOUT_SECS: u64 = 20;
const OPENCODE_WAIT_DEFAULT_TIMEOUT_SECS: u64 = 1800;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeConnection {
    #[serde(default)]
    pub executable: Option<String>,
    #[serde(default)]
    pub server_url: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeConnectionStatus {
    pub ok: bool,
    pub version: Option<String>,
    pub server_url: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeSessionResult {
    pub session_id: String,
    pub title: String,
    pub server_url: Option<String>,
    pub frontend_url: Option<String>,
    pub prompt_submitted: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeSessionWaitResult {
    pub ok: bool,
    pub outcome: Option<String>,
    pub message: Option<String>,
}

struct ProcessOutput {
    success: bool,
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    timed_out: bool,
}

fn executable(connection: &OpenCodeConnection) -> String {
    connection
        .executable
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("opencode")
        .to_string()
}

fn validate_server_url(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err("OpenCode server URL must start with http:// or https://".to_string());
    }
    if trimmed.chars().any(|ch| ch.is_whitespace() || ch == '\n' || ch == '\r') {
        return Err("OpenCode server URL must not contain whitespace".to_string());
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

fn validate_relative_path(value: &str) -> Result<String, String> {
    let trimmed = value.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return Err("editable path must not be empty".to_string());
    }
    let path = Path::new(&trimmed);
    if path.is_absolute() {
        return Err(format!("editable path must be relative: {value}"));
    }
    for component in path.components() {
        match component {
            Component::CurDir | Component::Normal(_) => {}
            _ => return Err(format!("editable path must stay inside the project: {value}")),
        }
    }
    Ok(trimmed)
}

fn run_process_with_timeout(
    executable: &str,
    args: &[OsString],
    env_pairs: &[(String, String)],
    timeout_secs: u64,
) -> Result<ProcessOutput, String> {
    let mut command = Command::new(executable);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env_pairs {
        command.env(key, value);
    }
    let mut child: Child = command
        .spawn()
        .map_err(|error| format!("cannot run OpenCode CLI '{executable}': {error}"))?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let started = Instant::now();
    let timeout = Duration::from_secs(timeout_secs);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    break child
                        .wait()
                        .map_err(|error| format!("cannot wait for OpenCode CLI: {error}"))?;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("cannot wait for OpenCode CLI: {error}"));
            }
        }
    };
    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    Ok(ProcessOutput {
        success: status.success(),
        exit_code: status.code(),
        stdout,
        stderr,
        timed_out,
    })
}

fn run_opencode_api(
    connection: &OpenCodeConnection,
    method: &str,
    path: &str,
    data: Option<&Value>,
) -> Result<Value, String> {
    run_opencode_api_with_timeout(connection, method, path, data, OPENCODE_TIMEOUT_SECS)
}

fn run_opencode_api_with_timeout(
    connection: &OpenCodeConnection,
    method: &str,
    path: &str,
    data: Option<&Value>,
    timeout_secs: u64,
) -> Result<Value, String> {
    let exe = executable(connection);
    let server_url = validate_server_url(connection.server_url.as_deref().unwrap_or(""))?;
    let mut args: Vec<OsString> = Vec::new();
    if !server_url.is_empty() {
        args.push(OsString::from("--server"));
        args.push(OsString::from(server_url));
    }
    args.push(OsString::from("api"));
    args.push(OsString::from(method));
    args.push(OsString::from(path));
    if let Some(data) = data {
        args.push(OsString::from("--data"));
        args.push(OsString::from(data.to_string()));
    }
    let mut env_pairs: Vec<(String, String)> = Vec::new();
    if let Some(password) = connection.password.as_deref() {
        if !password.is_empty() {
            env_pairs.push(("OPENCODE_PASSWORD".to_string(), password.to_string()));
        }
    }
    let output = run_process_with_timeout(&exe, &args, &env_pairs, timeout_secs)?;
    if output.timed_out {
        return Err(format!(
            "OpenCode API call timed out after {timeout_secs}s"
        ));
    }
    if !output.success {
        let detail = if !output.stderr.trim().is_empty() {
            output.stderr.trim().to_string()
        } else if !output.stdout.trim().is_empty() {
            output.stdout.trim().to_string()
        } else {
            format!("exit code {:?}", output.exit_code)
        };
        return Err(format!("OpenCode API {method} {path} failed: {detail}"));
    }
    let text = output.stdout.trim();
    if text.is_empty() {
        return Ok(Value::Null);
    }
    let value: Value = serde_json::from_str(text)
        .map_err(|error| format!("OpenCode API {method} {path} returned invalid JSON: {error}"))?;
    Ok(unwrap_data(value))
}

fn unwrap_data(value: Value) -> Value {
    match &value {
        Value::Object(map) if map.len() == 1 && map.contains_key("data") => {
            map.get("data").cloned().unwrap_or(Value::Null)
        }
        _ => value,
    }
}

fn info_frontend_url(connection: &OpenCodeConnection, info: &Value) -> Option<String> {
    if let Some(url) = connection.server_url.as_deref() {
        let trimmed = url.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    info.get("urls")
        .and_then(|urls| urls.as_array())
        .and_then(|urls| {
            urls.iter()
                .filter_map(|value| value.as_str())
                .find(|url| url.starts_with("http://") || url.starts_with("https://"))
        })
        .map(|url| url.trim_end_matches('/').to_string())
}

fn percent_encode_component(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        let safe = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if safe {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// Build an OpenCode web URL that opens this exact session, authenticated
/// with a short-lived single-use pairing code when the server supports it.
fn session_frontend_url(base: &str, session_id: &str, pair_code: Option<&str>) -> String {
    let mut url = format!(
        "{}/?session={}",
        base.trim_end_matches('/'),
        percent_encode_component(session_id)
    );
    if let Some(code) = pair_code {
        url.push_str("#pair=");
        url.push_str(&percent_encode_component(code));
    }
    url
}

fn wait_timeout_secs() -> u64 {
    std::env::var("SABER_OPENCODE_WAIT_TIMEOUT_SECS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(OPENCODE_WAIT_DEFAULT_TIMEOUT_SECS)
}

fn validate_session_id(session_id: &str) -> Result<&str, String> {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        return Err("OpenCode session id must not be empty".to_string());
    }
    if !trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err(format!("invalid OpenCode session id '{session_id}'"));
    }
    Ok(trimmed)
}

pub fn test_connection(connection: &OpenCodeConnection) -> Result<OpenCodeConnectionStatus, String> {
    let info = run_opencode_api(connection, "get", "/api/info", None)?;
    let version = info
        .get("version")
        .and_then(Value::as_str)
        .map(str::to_string);
    let server_url = info_frontend_url(connection, &info);
    Ok(OpenCodeConnectionStatus {
        ok: true,
        version,
        server_url,
        message: None,
    })
}

pub fn permission_rules(
    editable_paths: &[String],
    protected_paths: &[String],
    autonomous: bool,
) -> Result<Vec<Value>, String> {
    let env_effect = if autonomous { "deny" } else { "ask" };
    let mut rules = vec![
        json!({ "action": "*", "resource": "*", "effect": "deny" }),
        json!({ "action": "read", "resource": "*", "effect": "allow" }),
        json!({ "action": "glob", "resource": "*", "effect": "allow" }),
        json!({ "action": "grep", "resource": "*", "effect": "allow" }),
        // Preserve OpenCode's default protection for .env files after the broad read allow.
        json!({ "action": "read", "resource": "*.env", "effect": env_effect }),
        json!({ "action": "read", "resource": "*.env.*", "effect": env_effect }),
        json!({ "action": "read", "resource": "*.env.example", "effect": "allow" }),
    ];
    for path in editable_paths {
        let path = validate_relative_path(path)?;
        rules.push(json!({ "action": "edit", "resource": path, "effect": "allow" }));
    }
    // Applied after editable allows so the last matching rule protects managed
    // catalog files even if a caller accidentally overlaps the two lists.
    for path in protected_paths {
        let path = validate_relative_path(path)?;
        rules.push(json!({ "action": "edit", "resource": path, "effect": "deny" }));
    }
    rules.push(json!({ "action": "external_directory", "resource": "*", "effect": "deny" }));
    if !autonomous {
        rules.push(json!({ "action": "question", "resource": "*", "effect": "allow" }));
    }
    Ok(rules)
}

fn canonical_project_root(root: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(root);
    let canonical = std::fs::canonicalize(&path)
        .map_err(|error| format!("cannot open project '{}': {error}", path.display()))?;
    if !canonical.is_dir() {
        return Err(format!("project path is not a directory: {}", canonical.display()));
    }
    Ok(canonical)
}


pub fn create_session(
    root: &str,
    connection: &OpenCodeConnection,
    title: &str,
    prompt: &str,
    autonomous: bool,
    editable_paths: &[String],
    protected_paths: &[String],
) -> Result<OpenCodeSessionResult, String> {
    if prompt.trim().is_empty() {
        return Err("agent prompt must not be empty".to_string());
    }
    let project_root = canonical_project_root(root)?;
    let title = if title.trim().is_empty() {
        "Saber · create node".to_string()
    } else {
        title.trim().to_string()
    };
    let rules = permission_rules(editable_paths, protected_paths, autonomous)?;
    let session_body = json!({
        "title": title,
        "location": { "directory": project_root.to_string_lossy() },
        "permissions": rules,
    });
    let session = run_opencode_api(connection, "post", "/api/session", Some(&session_body))?;
    let session_id = session
        .get("id")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "OpenCode session creation returned no session id".to_string())?
        .to_string();

    let prompt_body = json!({ "text": prompt });
    let prompt_path = format!("/api/session/{}/prompt", session_id);
    run_opencode_api(connection, "post", &prompt_path, Some(&prompt_body))?;

    let info = run_opencode_api(connection, "get", "/api/info", None).ok();
    let base_url = info
        .as_ref()
        .and_then(|value| info_frontend_url(connection, value));
    let pair_code = if !autonomous && base_url.is_some() {
        run_opencode_api(connection, "post", "/api/pair", None)
            .ok()
            .and_then(|value| {
                value
                    .get("code")
                    .and_then(Value::as_str)
                    .filter(|code| !code.is_empty())
                    .map(str::to_string)
            })
    } else {
        None
    };
    let frontend_url = base_url.map(|base| {
        session_frontend_url(&base, &session_id, pair_code.as_deref())
    });
    Ok(OpenCodeSessionResult {
        session_id,
        title,
        server_url: frontend_url.clone(),
        frontend_url,
        prompt_submitted: true,
    })
}

pub fn wait_for_session(
    connection: &OpenCodeConnection,
    session_id: &str,
) -> Result<OpenCodeSessionWaitResult, String> {
    let session_id = validate_session_id(session_id)?;
    let wait_path = format!("/api/experimental/session/{session_id}/wait");
    run_opencode_api_with_timeout(
        connection,
        "post",
        &wait_path,
        None,
        wait_timeout_secs(),
    )?;
    let session_path = format!("/api/session/{session_id}");
    let info = run_opencode_api(connection, "get", &session_path, None)?;
    let outcome = info
        .get("outcome")
        .and_then(Value::as_str)
        .map(str::to_string);
    let ok = matches!(outcome.as_deref(), Some("succeeded") | None);
    let message = if ok {
        None
    } else {
        Some(match outcome.as_deref() {
            Some("interrupted") => "OpenCode session was interrupted".to_string(),
            Some("failed") => "OpenCode session failed".to_string(),
            Some(other) => format!("OpenCode session finished with outcome '{other}'"),
            None => "OpenCode session did not report a successful outcome".to_string(),
        })
    };
    Ok(OpenCodeSessionWaitResult {
        ok,
        outcome,
        message,
    })
}

pub fn validate_open_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("URL must not be empty".to_string());
    }
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err("only http:// and https:// URLs can be opened".to_string());
    }
    if trimmed.chars().any(|ch| ch.is_whitespace()) {
        return Err("URL must not contain whitespace".to_string());
    }
    Ok(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn temp_dir() -> tempfile::TempDir {
        tempfile::tempdir().expect("temp dir")
    }

    fn fake_opencode(dir: &Path) -> String {
        let path = dir.join("fake-opencode");
        let script = r#"#!/usr/bin/env python3
import json, sys
args = sys.argv[1:]
# skip global --server flag if present
while len(args) >= 2 and args[0] == "--server":
    args = args[2:]
if not args or args[0] != "api":
    sys.exit(2)
method, path = args[1], args[2]
data = None
if "--data" in args:
    data = json.loads(args[args.index("--data") + 1])
if method == "get" and path == "/api/info":
    print(json.dumps({"version": "9.9.9", "urls": ["http://127.0.0.1:49999"]}))
elif method == "post" and path == "/api/session":
    print(json.dumps({"data": {"id": "ses_fake", "title": data.get("title"), "permissions": data.get("permissions"), "location": data.get("location")}}))
elif method == "post" and path == "/api/session/ses_fake/prompt":
    print("")
elif method == "post" and path == "/api/pair":
    print(json.dumps({"code": "fake_pair_code", "expires_in": 300}))
elif method == "post" and path == "/api/experimental/session/ses_fake/wait":
    print("")
elif method == "get" and path == "/api/session/ses_fake":
    print(json.dumps({"data": {"id": "ses_fake", "title": "Saber \u00b7 create node add", "outcome": "succeeded"}}))
else:
    sys.stderr.write(f"unexpected {method} {path}\n")
    sys.exit(1)
"#;
        fs::write(&path, script).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms).unwrap();
        path.to_string_lossy().to_string()
    }

    #[test]
    fn permission_rules_are_restricted_and_ordered() {
        let editable = vec![
            "scripts/add.py".to_string(),
            "scripts/.tests".to_string(),
            "scripts/add.saber".to_string(),
        ];
        let protected = vec!["scripts/.saber".to_string()];
        let rules = permission_rules(&editable, &protected, false).unwrap();
        assert_eq!(rules[0], json!({"action":"*","resource":"*","effect":"deny"}));
        let has = |action: &str, resource: &str, effect: &str| {
            rules.iter().any(|rule| {
                rule["action"] == action
                    && rule["resource"] == resource
                    && rule["effect"] == effect
            })
        };
        assert!(has("edit", "scripts/add.py", "allow"));
        assert!(has("edit", "scripts/.tests", "allow"));
        assert!(has("edit", "scripts/add.saber", "allow"));
        assert!(has("edit", "scripts/.saber", "deny"));
        assert!(!has("edit", ".saber", "allow"));
        assert!(has("shell", "*", "allow") == false);
        assert!(has("read", "*", "allow"));
        assert!(has("read", "*.env", "ask"));
        assert!(has("external_directory", "*", "deny"));
        assert!(has("question", "*", "allow"));
        // Protected deny rules must come after editable allows.
        let last_allow = rules
            .iter()
            .rposition(|rule| rule["action"] == "edit" && rule["effect"] == "allow")
            .unwrap();
        let protected_deny = rules
            .iter()
            .position(|rule| {
                rule["action"] == "edit"
                    && rule["resource"] == "scripts/.saber"
                    && rule["effect"] == "deny"
            })
            .unwrap();
        assert!(protected_deny > last_allow);

        let autonomous = permission_rules(&editable, &protected, true).unwrap();
        assert!(!autonomous.iter().any(|rule| rule["action"] == "question"));
        assert!(autonomous.iter().any(|rule| rule["action"] == "read" && rule["resource"] == "*.env" && rule["effect"] == "deny"));
    }

    #[test]
    fn rejects_paths_outside_project() {
        let editable = vec!["../outside.py".to_string()];
        let protected = vec!["scripts/.saber".to_string()];
        assert!(permission_rules(&editable, &protected, false).is_err());
        let editable = vec!["/etc/passwd".to_string()];
        assert!(permission_rules(&editable, &protected, false).is_err());
        let editable = vec!["scripts/add.py".to_string()];
        let protected = vec!["../.saber".to_string()];
        assert!(permission_rules(&editable, &protected, false).is_err());
    }

    #[test]
    fn connection_test_and_session_creation_use_cli_api_and_rules() {
        let dir = temp_dir();
        let executable = fake_opencode(dir.path());
        let connection = OpenCodeConnection {
            executable: Some(executable),
            server_url: None,
            password: None,
        };
        let status = test_connection(&connection).unwrap();
        assert!(status.ok);
        assert_eq!(status.version.as_deref(), Some("9.9.9"));
        assert_eq!(status.server_url.as_deref(), Some("http://127.0.0.1:49999"));

        let project = dir.path().join("project");
        fs::create_dir_all(&project).unwrap();
        let result = create_session(
            &project.to_string_lossy(),
            &connection,
            "Saber · create node add",
            "Implement add",
            false,
            &[
                "scripts/add.py".to_string(),
                "scripts/.tests".to_string(),
                "scripts/add.saber".to_string(),
            ],
            &["scripts/.saber".to_string()],
        )
        .unwrap();
        assert_eq!(result.session_id, "ses_fake");
        assert_eq!(result.title, "Saber · create node add");
        assert_eq!(
            result.frontend_url.as_deref(),
            Some("http://127.0.0.1:49999/?session=ses_fake#pair=fake_pair_code")
        );
        assert!(result.prompt_submitted);

        let waited = wait_for_session(&connection, "ses_fake").unwrap();
        assert!(waited.ok);
        assert_eq!(waited.outcome.as_deref(), Some("succeeded"));
        assert_eq!(waited.message, None);
    }

    #[test]
    fn validates_urls_and_server_urls() {
        assert!(validate_open_url("https://example.com/path").is_ok());
        assert!(validate_open_url("file:///etc/passwd").is_err());
        assert!(validate_server_url("ftp://example.com").is_err());
        assert_eq!(validate_server_url("http://localhost:4096/").unwrap(), "http://localhost:4096");
    }
}
