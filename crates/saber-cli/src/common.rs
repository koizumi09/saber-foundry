//! Shared CLI output and argument helpers.

use serde_json::{json, Value};

use saber_compiler::Diagnostic;

/// Version of CLI JSON report document shapes (independent from catalog,
/// worker protocol, and canonical semantics versions).
#[allow(dead_code)]
pub const CLI_REPORT_VERSION: u32 = 1;

pub(crate) fn format_diagnostic(diagnostic: &Diagnostic) -> String {
    let location = diagnostic
        .element_id
        .as_ref()
        .map(|id| format!(" [{id}]"))
        .unwrap_or_default();
    format!(
        "{}: {}{}: {}",
        diagnostic.severity, diagnostic.code, location, diagnostic.message
    )
}

pub(crate) fn print_diagnostics(diagnostics: &[Diagnostic]) {
    for diagnostic in diagnostics {
        eprintln!("{}", format_diagnostic(diagnostic));
    }
}

pub(crate) fn diagnostic_json(diagnostic: &Diagnostic) -> Value {
    json!({
        "severity": diagnostic.severity,
        "code": diagnostic.code,
        "message": diagnostic.message,
        "elementId": diagnostic.element_id,
    })
}

pub(crate) fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string())
    );
}

pub(crate) fn print_help() {
    println!(
        "usage: saber <command> [options]\n\n\
         Saber Foundry: compile and run Excalidraw flowcharts.\n\n\
         commands:\n  \
         builtins     list the compiler-provided built-in primitive catalog\n  \
         check        load and preflight-compile a graph without running it\n  \
         check-node   validate and preflight-compile one catalog node\n  \
         run          compile and execute a graph\n  \
         test         run nodewise .tests suites\n\n\
         options:\n  \
         --json       emit a single machine-readable JSON document on stdout\n  \
         --root PATH  directory to search recursively for .saber catalogs"
    );
}

pub(crate) fn parse_flag_value(
    args: &[String],
    index: &mut usize,
    flag: &str,
) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{flag} requires a value"))
}
