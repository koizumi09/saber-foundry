//! Rust worker harness source generation from node contracts.

use crate::catalog::PinSpec;
use std::collections::BTreeMap;

use super::*;

pub(super) fn rust_string_literal(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string())
}

pub(super) fn rust_type(spec: &TypeSpec) -> String {
    match spec {
        TypeSpec::Bool => "bool".to_string(),
        TypeSpec::Int => "i64".to_string(),
        TypeSpec::Float => "f64".to_string(),
        TypeSpec::String => "String".to_string(),
        TypeSpec::Bytes => "Vec<u8>".to_string(),
        TypeSpec::Value | TypeSpec::Dynamic => "SaberValue".to_string(),
        TypeSpec::List(item) => format!("Vec<{}>", rust_type(item)),
        TypeSpec::Map(item) => format!("HashMap<String, {}>", rust_type(item)),
        TypeSpec::Queue(_) => "SaberValue".to_string(),
        TypeSpec::Nominal { .. } => "SaberValue".to_string(),
    }
}

pub(super) fn strip_inner_attributes(source: &str) -> String {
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
            TypeSpec::Value | TypeSpec::Dynamic => "__SaberType::Value".to_string(),
            TypeSpec::List(item) => {
                let inner = self.register(item);
                format!("__SaberType::List(&{inner})")
            }
            TypeSpec::Map(item) => {
                let inner = self.register(item);
                format!("__SaberType::Map(&{inner})")
            }
            TypeSpec::Queue(_) | TypeSpec::Nominal { .. } => "__SaberType::Value".to_string(),
        };
        let name = format!("__SABER_TYPE_{}", self.entries.len());
        self.entries.push((name.clone(), expression));
        self.by_key.insert(key, name.clone());
        name
    }
}

pub(super) fn input_conversion_expr(spec: &TypeSpec, value: &str, path: &str) -> String {
    match spec {
        TypeSpec::Bool => format!("__saber_as_bool({value}, {path})"),
        TypeSpec::Int => format!("__saber_as_i64({value}, {path})"),
        TypeSpec::Float => format!("__saber_as_f64({value}, {path})"),
        TypeSpec::String => format!("__saber_as_string({value}, {path})"),
        TypeSpec::Bytes => format!("__saber_as_bytes({value}, {path})"),
        TypeSpec::Value | TypeSpec::Dynamic => {
            format!("Ok::<SaberValue, String>(({value}).clone())")
        }
        TypeSpec::List(item) => {
            let inner = input_conversion_expr(item, "__v", "__p");
            format!("__saber_as_list({value}, {path}, |__v, __p| {inner})")
        }
        TypeSpec::Map(item) => {
            let inner = input_conversion_expr(item, "__v", "__p");
            format!("__saber_as_map({value}, {path}, |__v, __p| {inner})")
        }
        TypeSpec::Queue(_) => {
            format!("Ok::<SaberValue, String>(({value}).clone())")
        }
        TypeSpec::Nominal { .. } => format!("Ok::<SaberValue, String>(({value}).clone())"),
    }
}

pub(super) fn output_conversion_expr(spec: &TypeSpec, value: &str) -> String {
    match spec {
        TypeSpec::Bool => format!("__saber_from_bool({value})"),
        TypeSpec::Int => format!("__saber_from_i64({value})"),
        TypeSpec::Float => format!("__saber_from_f64({value})"),
        TypeSpec::String => format!("__saber_from_string({value})"),
        TypeSpec::Bytes => format!("__saber_from_bytes({value})"),
        TypeSpec::Value | TypeSpec::Dynamic => value.to_string(),
        TypeSpec::List(item) => {
            let inner = output_conversion_expr(item, "__v");
            format!("__saber_from_list({value}, |__v| {inner})")
        }
        TypeSpec::Map(item) => {
            let inner = output_conversion_expr(item, "__v");
            format!("__saber_from_map({value}, |__v| {inner})")
        }
        TypeSpec::Queue(_) => value.to_string(),
        TypeSpec::Nominal { .. } => value.to_string(),
    }
}

/// Expand transparent nominal aliases recursively (including aliases nested
/// in containers/generic arguments) so the Rust harness maps them to their
/// concrete wire/runtime types. Records/enums/prelude `Result`/`Error` stay
/// nominal and map to `SaberValue`.
pub(super) fn expand_aliases(
    types: &saber_wire::NominalRegistry,
    spec: &TypeSpec,
    seen: &mut Vec<String>,
) -> TypeSpec {
    match spec {
        TypeSpec::List(item) => TypeSpec::List(Box::new(expand_aliases(types, item, seen))),
        TypeSpec::Map(item) => TypeSpec::Map(Box::new(expand_aliases(types, item, seen))),
        TypeSpec::Queue(item) => TypeSpec::Queue(Box::new(expand_aliases(types, item, seen))),
        TypeSpec::Nominal { name, args } => {
            let args: Vec<TypeSpec> = args
                .iter()
                .map(|arg| expand_aliases(types, arg, seen))
                .collect();
            if matches!(name.as_str(), "Value" | "Result" | "Error") {
                return TypeSpec::Nominal {
                    name: name.clone(),
                    args,
                };
            }
            let Some(entry) = types.get(name) else {
                return TypeSpec::Nominal {
                    name: name.clone(),
                    args,
                };
            };
            let saber_wire::NominalType::Alias(target) = &entry.decl else {
                return TypeSpec::Nominal {
                    name: name.clone(),
                    args,
                };
            };
            if seen.iter().any(|seen| seen == name) || entry.type_params.len() != args.len() {
                return TypeSpec::Nominal {
                    name: name.clone(),
                    args,
                };
            }
            seen.push(name.clone());
            let bindings: BTreeMap<String, TypeSpec> =
                entry.type_params.iter().cloned().zip(args).collect();
            let resolved = target.substitute(&bindings);
            let expanded = expand_aliases(types, &resolved, seen);
            seen.pop();
            expanded
        }
        other => other.clone(),
    }
}

pub(super) struct HarnessGenerator<'a> {
    spec: &'a NodeSpec,
    script_path: &'a Path,
    input_types: Vec<TypeSpec>,
    output_types: Vec<TypeSpec>,
}

impl<'a> HarnessGenerator<'a> {
    pub(super) fn new(spec: &'a NodeSpec, script_path: &'a Path) -> Result<Self, NodeError> {
        let schema = saber_schema::TypeSystemIndex::shared();
        let type_context = spec.type_context();
        let mut input_types = Vec::new();
        for pin in &spec.inputs {
            let parsed =
                saber_wire::TypeSpec::parse_in_context(pin.type_name.trim(), schema, &type_context)
                    .map_err(|exc| {
                        NodeError::compile(
                            format!(
                                "node '{}': cannot generate Rust harness: {}",
                                spec.name, exc.message
                            ),
                            Some("rust"),
                        )
                    })?;
            input_types.push(expand_aliases(&spec.types, &parsed, &mut Vec::new()));
        }
        let mut output_types = Vec::new();
        for pin in &spec.outputs {
            let parsed =
                saber_wire::TypeSpec::parse_in_context(pin.type_name.trim(), schema, &type_context)
                    .map_err(|exc| {
                        NodeError::compile(
                            format!(
                                "node '{}': cannot generate Rust harness: {}",
                                spec.name, exc.message
                            ),
                            Some("rust"),
                        )
                    })?;
            output_types.push(expand_aliases(&spec.types, &parsed, &mut Vec::new()));
        }
        Ok(Self {
            spec,
            script_path,
            input_types,
            output_types,
        })
    }

    fn panic_handling(&self, out: &mut String) {
        out.push_str("    }));\n");
        out.push_str("    match __outcome {\n");
        out.push_str("        Ok(result) => result,\n");
        out.push_str("        Err(payload) => {\n");
        out.push_str(
            "            let message = if let Some(text) = payload.downcast_ref::<&str>() {\n",
        );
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
    }

    fn write_plain_dispatch(&self, out: &mut String, name: &str) {
        out.push_str(&format!(
            "pub fn {name}(__inputs: &[u8]) -> Result<Vec<u8>, (u8, String, String)> {{\n"
        ));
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
            let conversion =
                input_conversion_expr(type_spec, &format!("&__values[{index}]"), &path);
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
            self.spec.function_name,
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
                    let conversion = output_conversion_expr(type_spec, &format!("__out{index}"));
                    out.push_str(&format!("            {conversion},\n"));
                }
                out.push_str("        ];\n");
            }
        }
        out.push_str(
            "        let __encoded = __saber_encode_payload(&__output_values, __SABER_OUTPUT_PINS, \"output\")\n",
        );
        out.push_str(
            "            .map_err(|message| (1u8, \"NodePayloadError\".to_string(), message))?;\n",
        );
        out.push_str("        Ok(__encoded)\n");
        self.panic_handling(out);
    }

    fn write_component_start(&self, out: &mut String) {
        // Data outputs owned by exec output 0 (default/end group).
        let group0: Vec<(&PinSpec, &TypeSpec)> = self
            .spec
            .outputs
            .iter()
            .zip(self.output_types.iter())
            .filter(|(pin, _)| pin.output_group() == 0)
            .collect();
        out.push_str(
            "pub fn __saber_component_start(__ctx: &mut ComponentContext) -> Result<Vec<u8>, (u8, String, String)> {\n",
        );
        out.push_str(
            "    let __outcome = catch_unwind(AssertUnwindSafe(|| -> Result<Vec<u8>, (u8, String, String)> {\n",
        );
        let call = format!("__saber_node::{}(__ctx)", self.spec.function_name);
        match group0.len() {
            0 => {
                out.push_str(&format!("        let __ret: () = {call};\n"));
                out.push_str("        let _ = __ret;\n");
                out.push_str("        let __output_values: Vec<SaberValue> = Vec::new();\n");
            }
            1 => {
                out.push_str(&format!(
                    "        let __out0: {} = {call};\n",
                    rust_type(group0[0].1)
                ));
                let conversion = output_conversion_expr(group0[0].1, "__out0");
                out.push_str(&format!(
                    "        let __output_values: Vec<SaberValue> = vec![{conversion}];\n"
                ));
            }
            _ => {
                let types = group0
                    .iter()
                    .map(|(_, spec)| rust_type(spec))
                    .collect::<Vec<_>>()
                    .join(", ");
                let names = (0..group0.len())
                    .map(|index| format!("__out{index}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                out.push_str(&format!("        let ({names}): ({types}) = {call};\n"));
                out.push_str("        let __output_values: Vec<SaberValue> = vec![\n");
                for (index, (_, type_spec)) in group0.iter().enumerate() {
                    let conversion = output_conversion_expr(type_spec, &format!("__out{index}"));
                    out.push_str(&format!("            {conversion},\n"));
                }
                out.push_str("        ];\n");
            }
        }
        out.push_str(
            "        let __encoded = __saber_encode_payload(&__output_values, __SABER_OUTPUT_GROUP_0, \"output\")\n",
        );
        out.push_str(
            "            .map_err(|message| (1u8, \"NodePayloadError\".to_string(), message))?;\n",
        );
        out.push_str("        Ok(__encoded)\n");
        self.panic_handling(out);
    }

    pub(super) fn generate(&self) -> String {
        let mut constants = TypeConstants::new();
        let input_pin_names: Vec<(String, String)> = self
            .spec
            .inputs
            .iter()
            .zip(self.input_types.iter())
            .filter(|(_, spec)| !matches!(spec, TypeSpec::Queue(_)))
            .map(|(pin, spec)| (pin.name.clone(), constants.register(spec)))
            .collect();
        let output_pin_names: Vec<(String, String)> = self
            .spec
            .outputs
            .iter()
            .zip(self.output_types.iter())
            .map(|(pin, spec)| (pin.name.clone(), constants.register(spec)))
            .collect();
        let group_count = self.spec.exec.outputs.max(1);
        let mut group_entries: Vec<(String, Vec<(String, String)>)> = Vec::new();
        for ordinal in 0..group_count {
            let pins: Vec<(String, String)> = self
                .spec
                .outputs
                .iter()
                .zip(self.output_types.iter())
                .filter(|(pin, _)| pin.output_group() == ordinal)
                .map(|(pin, spec)| (pin.name.clone(), constants.register(spec)))
                .collect();
            group_entries.push((format!("__SABER_OUTPUT_GROUP_{ordinal}"), pins));
        }
        let exec_out_names: Vec<String> = (0..group_count)
            .map(|ordinal| {
                self.spec
                    .exec_out_names
                    .get(ordinal)
                    .cloned()
                    .unwrap_or_else(|| format!("out{ordinal}"))
            })
            .collect();

        let include_path = rust_string_literal(&self.script_path.to_string_lossy());
        let mut out = String::new();
        out.push_str(RUST_WORKER_SUPPORT_SOURCE);
        out.push('\n');
        out.push_str("mod __saber_node {\n    include!(");
        out.push_str(&include_path);
        out.push_str(");\n    use super::*;\n}\n\n");

        for (name, expression) in &constants.entries {
            out.push_str(&format!("const {name}: __SaberType = {expression};\n"));
        }
        out.push('\n');

        out.push_str(
            "const __SABER_INPUT_PINS: &'static [(&'static str, &'static __SaberType)] = &[\n",
        );
        for (name, type_name) in &input_pin_names {
            out.push_str(&format!(
                "    ({}, &{}),\n",
                rust_string_literal(name),
                type_name
            ));
        }
        out.push_str("];\n");
        out.push_str(
            "const __SABER_OUTPUT_PINS: &'static [(&'static str, &'static __SaberType)] = &[\n",
        );
        for (name, type_name) in &output_pin_names {
            out.push_str(&format!(
                "    ({}, &{}),\n",
                rust_string_literal(name),
                type_name
            ));
        }
        out.push_str("];\n");

        for (name, pins) in &group_entries {
            out.push_str(&format!(
                "const {name}: &'static [(&'static str, &'static __SaberType)] = &[\n"
            ));
            for (pin_name, type_name) in pins {
                out.push_str(&format!(
                    "    ({}, &{}),\n",
                    rust_string_literal(pin_name),
                    type_name
                ));
            }
            out.push_str("];\n");
        }
        out.push_str(
            "const __SABER_OUTPUT_GROUPS: &'static [&'static [(&'static str, &'static __SaberType)]] = &[\n",
        );
        for (name, _) in &group_entries {
            out.push_str(&format!("    {name},\n"));
        }
        out.push_str("];\n");
        out.push_str("const __SABER_EXEC_OUT_NAMES: &'static [&'static str] = &[\n");
        for name in &exec_out_names {
            out.push_str(&format!("    {},\n", rust_string_literal(name)));
        }
        out.push_str("];\n\n");

        if self.spec.is_event_component() {
            self.write_component_start(&mut out);
            out.push_str(
                "pub fn __saber_dispatch(_inputs: &[u8]) -> Result<Vec<u8>, (u8, String, String)> {\n",
            );
            out.push_str(&format!(
                "    Err((2u8, \"NodeSetupError\".to_string(), {}.to_string()))\n",
                rust_string_literal(&format!(
                    "node '{}' requires the event-component session protocol",
                    self.spec.name
                ))
            ));
            out.push_str("}\n\n");
        } else {
            self.write_plain_dispatch(&mut out, "__saber_dispatch");
            out.push_str(
                "pub fn __saber_component_start(_ctx: &mut ComponentContext) -> Result<Vec<u8>, (u8, String, String)> {\n",
            );
            out.push_str(&format!(
                "    Err((2u8, \"NodeSetupError\".to_string(), {}.to_string()))\n",
                rust_string_literal(&format!(
                    "node '{}' is a plain script node and does not use the event-component session protocol",
                    self.spec.name
                ))
            ));
            out.push_str("}\n\n");
        }
        out.push_str("fn main() {\n");
        out.push_str(&format!(
            "    let code = __saber_worker_main(__saber_open_transport, {}, __SABER_INPUT_PINS, __SABER_OUTPUT_PINS, __saber_dispatch, __saber_component_start, __SABER_EXEC_OUT_NAMES, __SABER_OUTPUT_GROUPS);\n",
            rust_string_literal(&self.spec.name)
        ));
        out.push_str("    std::process::exit(code);\n");
        out.push_str("}\n");
        out
    }
}
