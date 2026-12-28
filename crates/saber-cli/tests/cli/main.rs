use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};

mod builtins;
mod check;
mod run;
mod support;
mod test_command;

use support::*;
