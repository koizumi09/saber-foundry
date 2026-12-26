use super::*;

#[test]
fn timeout_and_cancellation_are_reported() {
    init_test_cache();
    let tmp = TempDir::new();
    let slow = python_spec(
        tmp.path(),
        "slow",
        "import time\ndef slow():\n    time.sleep(0.3)\n    return 1\n",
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
        vec![],
        true,
    );
    let slow_node = bnode(
        "slow",
        "slow",
        Some(slow),
        vec![exec_binding("sl-in", 0, false)],
        vec![exec_binding("sl-out", 0, false)],
        vec![],
        vec![data_binding("sl-result", "result", 0, "int")],
        false,
    );
    let ret = bnode(
        "ret",
        "return",
        None,
        vec![exec_binding("ret-in", 0, false)],
        vec![],
        vec![data_binding("ret-result", "result", 0, "int")],
        vec![],
        false,
    );
    let graph = input_graph(
        vec![start, slow_node, ret],
        vec![
            bwire("w-ss", PinKind::Exec, "start", 0, "slow", 0),
            bwire("w-sr", PinKind::Exec, "slow", 0, "ret", 0),
            bwire("w-dr", PinKind::Data, "slow", 0, "ret", 0),
        ],
    );
    let started = std::time::Instant::now();
    let error = run_graph(
        &graph,
        &[],
        RunOptions::new().with_timeout(Duration::from_millis(80)),
    )
    .unwrap_err();
    assert!(error.message.contains("timed out"), "{}", error.message);
    assert!(started.elapsed() < Duration::from_secs(3));
}
