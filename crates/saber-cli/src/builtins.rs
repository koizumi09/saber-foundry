//! `saber builtins` command: print the compiler-provided built-in catalog.

use std::process::ExitCode;

use saber_compiler::{builtin_catalog, builtin_catalog_value};

use crate::common::*;

pub(crate) fn run_builtins(args: &[String]) -> ExitCode {
    let mut output_json = false;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--json" => output_json = true,
            "--help" | "-h" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("error: unrecognized argument: {other}");
                return ExitCode::from(1);
            }
        }
        index += 1;
    }
    if output_json {
        print_json(&builtin_catalog_value());
    } else {
        let catalog = builtin_catalog();
        println!("Built-in primitives ({}):", catalog.entries.len());
        for entry in &catalog.entries {
            let inputs = entry
                .inputs
                .iter()
                .map(|(name, type_name)| format!("{name}: {type_name}"))
                .collect::<Vec<_>>()
                .join(", ");
            let outputs = entry
                .outputs
                .iter()
                .map(|(name, type_name)| format!("{name}: {type_name}"))
                .collect::<Vec<_>>()
                .join(", ");
            let mut line = format!("{}({inputs})", entry.intrinsic);
            if !outputs.is_empty() {
                line.push_str(&format!(" -> ({outputs})"));
            }
            if entry.partial {
                line.push_str(" [partial]");
            }
            println!("{line}");
        }
    }
    ExitCode::SUCCESS
}
