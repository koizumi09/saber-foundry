use super::persistent_sessions::{
    multi_message_graph, multi_message_graph_with_label, server_records,
};
use super::*;
use saber_runtime::ErrorCategory;

fn rust_string(text: &str) -> String {
    serde_json::to_string(text).unwrap()
}

fn persistent_rust(
    tmp: &TempDir,
    name: &str,
    source: &str,
    inputs: Vec<PinSpec>,
    outputs: Vec<PinSpec>,
) -> NodeSpec {
    let script = tmp.path().join(format!("{name}.rs"));
    fs::write(&script, source).unwrap();
    let mut spec = python_spec(tmp.path(), name, "unused", inputs, outputs, 1, 1);
    spec.language = Some("rust".to_string());
    spec.script = Some(script);
    spec.invocation = Invocation::Persistent;
    spec
}

fn simple_persistent_graph(spec: NodeSpec) -> BoundGraph {
    let name = spec.name.clone();
    let start = bnode(
        "start",
        "start",
        None,
        vec![],
        vec![exec_binding("s-exec", 0, false)],
        vec![],
        vec![data_binding("s-x", "x", 0, "int")],
        true,
    );
    let mut node = bnode(
        "node",
        &name,
        Some(spec),
        vec![exec_binding("n-in", 0, false)],
        vec![exec_binding("n-out", 0, false)],
        vec![data_binding("n-x", "x", 0, "int")],
        vec![data_binding("n-result", "result", 0, "int")],
        false,
    );
    node.invocation = Invocation::Persistent;
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("r-in", 0, false)],
        vec![],
        vec![data_binding("r-result", "result", 0, "int")],
        vec![],
        false,
    );
    input_graph(
        vec![start, node, ret],
        vec![
            bwire("w-start", PinKind::Exec, "start", 0, "node", 0),
            bwire("w-out", PinKind::Exec, "node", 0, "ret", 0),
            bwire("w-x", PinKind::Data, "start", 0, "node", 0),
            bwire("w-result", PinKind::Data, "node", 0, "ret", 0),
        ],
    )
}

fn frozen_fork_graph(spec: NodeSpec) -> BoundGraph {
    let name = spec.name.clone();
    let start = bnode(
        "start",
        "start",
        None,
        vec![],
        vec![exec_binding("s-exec", 0, false)],
        vec![],
        vec![data_binding("s-x", "x", 0, "int")],
        true,
    );
    let fork = bnode(
        "fork",
        "fork",
        None,
        vec![exec_binding("f-in", 0, false)],
        vec![
            exec_binding("f-out-0", 0, false),
            exec_binding("f-out-1", 1, false),
        ],
        vec![],
        vec![],
        false,
    );
    let mut node = bnode(
        "node",
        &name,
        Some(spec),
        vec![exec_binding("n-in", 0, false)],
        vec![exec_binding("n-out", 0, false)],
        vec![data_binding("n-x", "x", 0, "int")],
        vec![data_binding("n-result", "result", 0, "int")],
        false,
    );
    node.invocation = Invocation::Persistent;
    input_graph(
        vec![start, fork, node],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-f0", PinKind::Exec, "fork", 0, "node", 0),
            bwire("w-f1", PinKind::Exec, "fork", 1, "node", 0),
            bwire("w-x", PinKind::Data, "start", 0, "node", 0),
        ],
    )
}

fn wait_until_gone(pid: u32) {
    let proc_path = PathBuf::from(format!("/proc/{pid}"));
    let mut gone = !proc_path.exists();
    for _ in 0..100 {
        if gone {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        gone = !proc_path.exists();
    }
    assert!(
        gone,
        "persistent worker process {pid} was not killed on teardown"
    );
}

#[test]
fn persistent_rust_server_serves_owner_and_ordered_messages() {
    init_test_cache();
    let tmp = TempDir::new();
    let marker = tmp.path().join("rust-session-marker");
    let log = tmp.path().join("rust-session-log");
    let source = format!(
        r#"use std::fs::OpenOptions;
use std::io::Write;

pub fn server(inbox: &mut Inbox, op: String, value: i64) -> i64 {{
    {{
        let mut file = OpenOptions::new().create(true).append(true).open({marker}).unwrap();
        writeln!(file, "load").unwrap();
    }}
    {{
        let mut file = OpenOptions::new().create(true).append(true).open({log}).unwrap();
        writeln!(file, "init:{{}}:{{}}", op, value).unwrap();
    }}
    let mut state: i64 = 0;
    loop {{
        let msg = match inbox.recv() {{
            Some(msg) => msg,
            None => return -99,
        }};
        let op_text = match &msg.op {{
            SaberValue::String(text) => text.clone(),
            _ => String::new(),
        }};
        if op_text != "msg" {{
            msg.fail(format!("unexpected op {{}}", op_text));
            continue;
        }}
        let value = match msg.input::<i64>("value") {{
            Ok(value) => value,
            Err(error) => {{
                msg.fail(error);
                continue;
            }}
        }};
        if value <= 2 {{
            state += 1;
            {{
                let mut file = OpenOptions::new().create(true).append(true).open({log}).unwrap();
                writeln!(file, "add:{{}}:{{:?}}:{{}}", msg.id, msg.args, value).unwrap();
            }}
            msg.reply(state);
        }} else if value == 3 {{
            {{
                let mut file = OpenOptions::new().create(true).append(true).open({log}).unwrap();
                writeln!(file, "close:{{}}:{{:?}}", msg.id, msg.args).unwrap();
            }}
            msg.reply(0i64);
            return -1;
        }} else {{
            msg.fail("unexpected value");
        }}
    }}
}}
"#,
        marker = rust_string(&marker.to_string_lossy()),
        log = rust_string(&log.to_string_lossy()),
    );
    let server = persistent_rust(
        &tmp,
        "server",
        &source,
        vec![PinSpec::new("op", "string"), PinSpec::new("value", "int")],
        vec![PinSpec::new("result", "int")],
    );
    let graph = multi_message_graph(&tmp, server, 2, None);
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(-1)]);
    assert_eq!(
        server_records(&result),
        vec![
            vec![serde_json::json!(1)],
            vec![serde_json::json!(2)],
            vec![serde_json::json!(0)],
            vec![serde_json::json!(-1)],
        ]
    );
    let marker_text = fs::read_to_string(&marker).unwrap();
    assert_eq!(
        marker_text.lines().collect::<Vec<_>>(),
        vec!["load"],
        "exactly one persistent session/worker should be created"
    );
    let log_text = fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = log_text.lines().collect();
    assert_eq!(lines.len(), 4, "{log_text}");
    assert_eq!(lines[0], "init:msg:0");
    assert!(lines[1].starts_with("add:"), "{lines:?}");
    assert!(lines[1].ends_with(":1"), "{lines:?}");
    assert!(lines[2].starts_with("add:"), "{lines:?}");
    assert!(lines[2].ends_with(":2"), "{lines:?}");
    assert!(lines[3].starts_with("close:"), "{lines:?}");
}

#[test]
fn persistent_rust_reply_tuple_outputs() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = r#"
pub fn server(inbox: &mut Inbox, op: String, value: i64) -> (i64, String) {
    let _ = (op, value);
    let mut state: i64 = 0;
    loop {
        let msg = inbox.recv().unwrap();
        let value = msg.input::<i64>("value").unwrap();
        if value <= 2 {
            state += 1;
            msg.reply((state, format!("r{}", state)));
        } else if value == 3 {
            msg.reply((0i64, "close".to_string()));
            return (-1, "done".to_string());
        } else {
            msg.fail("unexpected value");
        }
    }
}
"#;
    let server = persistent_rust(
        &tmp,
        "server",
        source,
        vec![PinSpec::new("op", "string"), PinSpec::new("value", "int")],
        vec![
            PinSpec::new("result", "int"),
            PinSpec::new("label", "string"),
        ],
    );
    let graph = multi_message_graph_with_label(&tmp, server, 2, None, true);
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(-1)]);
    assert_eq!(
        server_records(&result),
        vec![
            vec![serde_json::json!(1), serde_json::json!("r1")],
            vec![serde_json::json!(2), serde_json::json!("r2")],
            vec![serde_json::json!(0), serde_json::json!("close")],
            vec![serde_json::json!(-1), serde_json::json!("done")],
        ]
    );
}

#[test]
fn persistent_rust_handler_failure_routes_to_error_pin_and_continues() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = r#"
pub fn server(inbox: &mut Inbox, op: String, value: i64) -> i64 {
    let _ = (op, value);
    loop {
        let msg = inbox.recv().unwrap();
        let value = msg.input::<i64>("value").unwrap();
        if value <= 2 {
            if value == 1 {
                msg.fail("rejected first");
            } else {
                msg.reply(value);
            }
        } else if value == 3 {
            msg.reply(0i64);
            return -1;
        } else {
            msg.fail("unexpected value");
        }
    }
}
"#;
    let server = persistent_rust(
        &tmp,
        "server",
        source,
        vec![PinSpec::new("op", "string"), PinSpec::new("value", "int")],
        vec![PinSpec::new("result", "int")],
    );
    let handler = python_spec(
        tmp.path(),
        "on_error",
        "def on_error(error):\n    return error['category'] + ':' + error['code']\n",
        vec![PinSpec::new("error", "Error")],
        vec![PinSpec::new("result", "string")],
        1,
        1,
    );
    let graph = multi_message_graph(&tmp, server, 2, Some(handler));
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(-1)]);
    let records = server_records(&result);
    assert_eq!(
        records,
        vec![
            vec![],
            vec![serde_json::json!(2)],
            vec![serde_json::json!(0)],
            vec![serde_json::json!(-1)],
        ]
    );
    let failed = result
        .records
        .iter()
        .find(|record| record.node_name == "server" && record.error.is_some())
        .expect("first add trigger should have failed");
    assert!(failed.error.as_ref().unwrap().contains("rejected first"));
    let handler_record = result
        .records
        .iter()
        .find(|record| record.node_name == "on_error")
        .expect("error handler should run");
    assert_eq!(
        handler_record.outputs,
        vec![serde_json::json!("invocation:handler.error")]
    );
}

#[test]
fn persistent_rust_fatal_panic_closes_session_and_fails_waiters() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = r#"
pub fn fatal(inbox: &mut Inbox, x: i64) -> i64 {
    let _ = x;
    let _ = inbox.recv();
    panic!("loop boom");
}
"#;
    let spec = persistent_rust(
        &tmp,
        "fatal",
        source,
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
    );
    let graph = frozen_fork_graph(spec);
    let error = run_graph(
        &graph,
        &[CanonicalValue::Int(3)],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Invocation);
    assert_eq!(structured.code, "node.panic");
    assert!(
        structured.message.contains("loop boom"),
        "{}",
        structured.message
    );
    assert_eq!(error.original_type.as_deref(), Some("panic"));
}

#[test]
fn persistent_rust_trigger_after_closed_session_routes_session_closed() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = "pub fn once(_inbox: &mut Inbox, x: i64) -> i64 { x + 1 }\n";
    let mut spec = persistent_rust(
        &tmp,
        "once",
        source,
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
    );
    spec.error = Some(PinSpec::new("error", "Error"));
    let handler = python_spec(
        tmp.path(),
        "on_error",
        "def on_error(error):\n    return error['code']\n",
        vec![PinSpec::new("error", "Error")],
        vec![PinSpec::new("result", "string")],
        1,
        1,
    );
    let start = bnode(
        "start",
        "start",
        None,
        vec![],
        vec![exec_binding("s-exec", 0, false)],
        vec![],
        vec![data_binding("s-x", "x", 0, "int")],
        true,
    );
    let mut once = bnode(
        "once",
        "once",
        Some(spec),
        vec![exec_binding("o-in", 0, false)],
        vec![
            exec_binding("o-out", 0, false),
            exec_binding("o-err", 1, true),
        ],
        vec![data_binding("o-x", "x", 0, "int")],
        vec![
            data_binding("o-result", "result", 0, "int"),
            DataPinBinding {
                pin_id: "o-error".to_string(),
                name: "error".to_string(),
                ordinal: 1,
                type_name: "Error".to_string(),
                is_error: true,
                has_default: false,
                default: None,
                is_callable_ref: false,
                value_class: None,
            },
        ],
        false,
    );
    once.invocation = Invocation::Persistent;
    let handler_node = bnode(
        "handle",
        "on_error",
        Some(handler),
        vec![exec_binding("h-in", 0, false)],
        vec![exec_binding("h-out", 0, false)],
        vec![data_binding("h-error", "error", 0, "Error")],
        vec![data_binding("h-result", "result", 0, "string")],
        false,
    );
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("r-in", 0, false)],
        vec![],
        vec![data_binding("r-result", "result", 0, "Value")],
        vec![],
        false,
    );
    let graph = input_graph(
        vec![start, once, handler_node, ret],
        vec![
            bwire("w-so", PinKind::Exec, "start", 0, "once", 0),
            bwire("w-loop", PinKind::Exec, "once", 0, "once", 0),
            bwire("w-he", PinKind::Exec, "once", 1, "handle", 0),
            bwire("w-hd", PinKind::Data, "once", 1, "handle", 0),
            bwire("w-hr", PinKind::Exec, "handle", 0, "ret", 0),
            bwire("w-rd", PinKind::Data, "handle", 0, "ret", 0),
            bwire("w-sx", PinKind::Data, "start", 0, "once", 0),
        ],
    );
    let result = run_graph(
        &graph,
        &[CanonicalValue::Int(5)],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!("session.closed")]);
}

#[test]
fn persistent_rust_inbox_try_recv_and_set_wakeup() {
    init_test_cache();
    let tmp = TempDir::new();
    let source = r#"
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub fn server(inbox: &mut Inbox, op: String, value: i64) -> i64 {
    let _ = (op, value);
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let wake = signal.clone();
    inbox.set_wakeup(move || {
        let (lock, condvar) = &*wake;
        if let Ok(mut flag) = lock.lock() {
            *flag = true;
            condvar.notify_all();
        }
    });
    let mut received: i64 = 0;
    loop {
        let msg = match inbox.try_recv() {
            Some(msg) => msg,
            None => {
                let (lock, condvar) = &*signal;
                let mut flag = lock.lock().unwrap();
                if !*flag {
                    let (guard, _) = condvar.wait_timeout(flag, Duration::from_secs(5)).unwrap();
                    flag = guard;
                }
                *flag = false;
                continue;
            }
        };
        let value = msg.input::<i64>("value").unwrap();
        if value == 3 {
            msg.reply(0i64);
            return -1;
        }
        received += 1;
        msg.reply(received);
    }
}
"#;
    let server = persistent_rust(
        &tmp,
        "server",
        source,
        vec![PinSpec::new("op", "string"), PinSpec::new("value", "int")],
        vec![PinSpec::new("result", "int")],
    );
    let graph = multi_message_graph(&tmp, server, 2, None);
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(-1)]);
    assert_eq!(
        server_records(&result),
        vec![
            vec![serde_json::json!(1)],
            vec![serde_json::json!(2)],
            vec![serde_json::json!(0)],
            vec![serde_json::json!(-1)],
        ]
    );
}

#[test]
fn persistent_rust_cargo_helper_and_path_dependency() {
    init_test_cache();
    let tmp = TempDir::new();
    let helper = tmp.path().join("helper.rs");
    fs::write(&helper, "pub fn bump(x: i64) -> i64 { x + 1 }\n").unwrap();
    let source = r#"
mod helper;

pub fn server(inbox: &mut Inbox, op: String, value: i64) -> i64 {
    let _ = (op, value);
    let mut state: i64 = 0;
    loop {
        let msg = inbox.recv().unwrap();
        let value = msg.input::<i64>("value").unwrap();
        if value <= 2 {
            state = helper::bump(state);
            msg.reply(state);
        } else if value == 3 {
            msg.reply(0i64);
            return -1;
        } else {
            msg.fail("unexpected value");
        }
    }
}
"#;
    let mut server = persistent_rust(
        &tmp,
        "server",
        source,
        vec![PinSpec::new("op", "string"), PinSpec::new("value", "int")],
        vec![PinSpec::new("result", "int")],
    );
    server.files = vec![helper];
    let graph = multi_message_graph(&tmp, server, 2, None);
    let result = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_secs(30)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(-1)]);
    assert_eq!(
        server_records(&result),
        vec![
            vec![serde_json::json!(1)],
            vec![serde_json::json!(2)],
            vec![serde_json::json!(0)],
            vec![serde_json::json!(-1)],
        ]
    );
}

#[test]
fn persistent_rust_scope_return_kills_worker_process() {
    init_test_cache();
    let tmp = TempDir::new();
    let pid_file = tmp.path().join("rust-return-worker-pid");
    let source = format!(
        r#"
use std::time::Duration;

pub fn sleeper(_inbox: &mut Inbox, _x: i64) -> i64 {{
    std::fs::write({pid}, format!("{{}}", std::process::id())).unwrap();
    loop {{
        std::thread::sleep(Duration::from_millis(50));
    }}
}}
"#,
        pid = rust_string(&pid_file.to_string_lossy()),
    );
    let spec = persistent_rust(
        &tmp,
        "sleeper",
        &source,
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
    );
    let delay_source = format!(
        "import os, time\n\ndef delay():\n    for _ in range(1000):\n        if os.path.exists({pid:?}):\n            break\n        time.sleep(0.01)\n    time.sleep(0.1)\n    return 42\n",
        pid = pid_file.to_string_lossy(),
    );
    let delay = python_spec(
        tmp.path(),
        "delay",
        &delay_source,
        vec![],
        vec![PinSpec::new("result", "int")],
        1,
        1,
    );
    let start = bnode(
        "start",
        "start",
        None,
        vec![],
        vec![exec_binding("s-exec", 0, false)],
        vec![],
        vec![data_binding("s-x", "x", 0, "int")],
        true,
    );
    let fork = bnode(
        "fork",
        "fork",
        None,
        vec![exec_binding("f-in", 0, false)],
        vec![
            exec_binding("f-out-0", 0, false),
            exec_binding("f-out-1", 1, false),
        ],
        vec![],
        vec![],
        false,
    );
    let mut sleeper = bnode(
        "sleeper",
        "sleeper",
        Some(spec),
        vec![exec_binding("sl-in", 0, false)],
        vec![exec_binding("sl-out", 0, false)],
        vec![data_binding("sl-x", "x", 0, "int")],
        vec![data_binding("sl-result", "result", 0, "int")],
        false,
    );
    sleeper.invocation = Invocation::Persistent;
    let delay_node = bnode(
        "delay",
        "delay",
        Some(delay),
        vec![exec_binding("d-in", 0, false)],
        vec![exec_binding("d-out", 0, false)],
        vec![],
        vec![data_binding("d-result", "result", 0, "int")],
        false,
    );
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("r-in", 0, false)],
        vec![],
        vec![data_binding("r-result", "result", 0, "int")],
        vec![],
        false,
    );
    let graph = input_graph(
        vec![start, fork, sleeper, delay_node, ret],
        vec![
            bwire("w-sf", PinKind::Exec, "start", 0, "fork", 0),
            bwire("w-f0", PinKind::Exec, "fork", 0, "sleeper", 0),
            bwire("w-f1", PinKind::Exec, "fork", 1, "delay", 0),
            bwire("w-x", PinKind::Data, "start", 0, "sleeper", 0),
            bwire("w-dr", PinKind::Exec, "delay", 0, "ret", 0),
            bwire("w-dv", PinKind::Data, "delay", 0, "ret", 0),
        ],
    );
    let result = run_graph(
        &graph,
        &[CanonicalValue::Int(1)],
        RunOptions::new().with_timeout(Duration::from_secs(10)),
    )
    .unwrap();
    assert_eq!(result.outputs, vec![serde_json::json!(42)]);
    let pid: u32 = fs::read_to_string(&pid_file)
        .expect("worker body should have started")
        .trim()
        .parse()
        .unwrap();
    wait_until_gone(pid);
}

#[test]
#[allow(clippy::result_large_err)] // test helper mirrors the public runtime Result type
fn persistent_rust_timeout_and_cancel_kill_worker_process() {
    init_test_cache();
    let tmp = TempDir::new();
    let pid_file = tmp.path().join("rust-timeout-worker-pid");
    let timeout_source = format!(
        r#"
use std::time::Duration;

pub fn waiter(_inbox: &mut Inbox, _x: i64) -> i64 {{
    std::fs::write({pid}, format!("{{}}", std::process::id())).unwrap();
    loop {{
        std::thread::sleep(Duration::from_millis(50));
    }}
}}
"#,
        pid = rust_string(&pid_file.to_string_lossy()),
    );
    let timeout_spec = persistent_rust(
        &tmp,
        "waiter_timeout",
        &timeout_source,
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
    );
    let timeout_spec = {
        let mut spec = timeout_spec;
        spec.name = "waiter".to_string();
        spec.function_name = "waiter".to_string();
        spec
    };
    let graph = simple_persistent_graph(timeout_spec);
    let error = run_graph(
        &graph,
        &[CanonicalValue::Int(1)],
        RunOptions::new().with_timeout(Duration::from_millis(5000)),
    )
    .unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Timeout);
    assert_eq!(structured.code, "timeout");
    let pid: u32 = fs::read_to_string(&pid_file)
        .expect("worker should have started")
        .trim()
        .parse()
        .unwrap();
    wait_until_gone(pid);

    let cancel_pid_file = tmp.path().join("rust-cancel-worker-pid");
    let cancel_source = format!(
        r#"
use std::time::Duration;

pub fn waiter_cancel(_inbox: &mut Inbox, _x: i64) -> i64 {{
    std::fs::write({pid}, format!("{{}}", std::process::id())).unwrap();
    loop {{
        std::thread::sleep(Duration::from_millis(50));
    }}
}}
"#,
        pid = rust_string(&cancel_pid_file.to_string_lossy()),
    );
    let cancel_spec = persistent_rust(
        &tmp,
        "waiter_cancel",
        &cancel_source,
        vec![PinSpec::new("x", "int")],
        vec![PinSpec::new("result", "int")],
    );
    let graph = simple_persistent_graph(cancel_spec);
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cancel_flag = cancel.clone();
    let handle = std::thread::spawn(move || {
        run_graph(
            &graph,
            &[CanonicalValue::Int(1)],
            RunOptions::new()
                .with_timeout(Duration::from_secs(10))
                .with_cancel(cancel_flag),
        )
    });
    let mut started = false;
    for _ in 0..1000 {
        if cancel_pid_file.exists() {
            started = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(started, "persistent Rust worker should start before cancel");
    cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    let error = handle.join().unwrap().unwrap_err();
    let structured = error.structured_error();
    assert_eq!(structured.category, ErrorCategory::Cancelled);
    assert_eq!(structured.code, "cancelled");
    let pid: u32 = fs::read_to_string(&cancel_pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    wait_until_gone(pid);
}
