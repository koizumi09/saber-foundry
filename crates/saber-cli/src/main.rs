//! `saber` CLI entry point.
//!
//! Commands: `builtins`, `check`, `check-node`, `run`, and `test`, with JSON/JSONL reports
//! and structured diagnostics consumed by the IDE.

mod builtins;
mod check;
mod common;
mod run;
mod test_cmd;

use std::process::ExitCode;

use common::print_help;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((command, rest)) = args.split_first() else {
        print_help();
        return ExitCode::from(2);
    };
    match command.as_str() {
        "builtins" => builtins::run_builtins(rest),
        "check" => check::run_check(rest),
        "check-node" => check::run_check_node(rest),
        "--help" | "-h" | "help" => {
            print_help();
            ExitCode::SUCCESS
        }
        "run" => run::run_run(rest),
        "test" => test_cmd::run_test(rest),
        "__test-worker" => test_cmd::run_test_worker(rest),
        other => {
            eprintln!("error: unknown command: {other}");
            ExitCode::from(1)
        }
    }
}
