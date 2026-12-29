use super::*;
use saber_compiler::catalog::{
    builtin_catalog, builtin_catalog_value, NodeKind as CatalogNodeKind, TypeDeclKind,
    CATALOG_SCHEMA_VERSION,
};

fn write_script_catalog(tmp: &TempDir, catalog: Value) -> PathBuf {
    tmp.write(
        "lib.py",
        "def use(x, r):\n    return x\n\ndef work(x):\n    return x\n\ndef legacy_error():\n    return 1\n",
    );
    tmp.write_json(".saber", &catalog)
}

fn primitive_entry(intrinsic: &str, inputs: Value, outputs: Value) -> Value {
    json!({
        "kind": "primitive",
        "intrinsic": intrinsic,
        "exec": {"in": 0, "out": 0},
        "inputs": inputs,
        "outputs": outputs
    })
}

#[test]
fn catalog_schema_version_and_top_level_fields() {
    let tmp = TempDir::new();
    let path = tmp.write_json(".saber", &json!({"version": 1, "nodes": {}}));
    let catalog = load_catalog(&path).unwrap();
    assert_eq!(CATALOG_SCHEMA_VERSION, 1);
    assert!(catalog.nodes.is_empty());
    assert!(catalog.types.names().next().is_none());

    let path = tmp.write_json(".saber", &json!({"nodes": {}}));
    assert!(load_catalog(&path).is_ok());

    let path = tmp.write_json(".saber", &json!({"version": 2, "nodes": {}}));
    let err = load_catalog(&path).unwrap_err();
    assert!(err.message.contains("catalog-version"), "{}", err.message);
    assert!(
        err.message.contains(&path.display().to_string()),
        "{}",
        err.message
    );
    assert!(err.message.contains('2'), "{}", err.message);
    assert!(load_catalog_node(&path, "any")
        .unwrap_err()
        .message
        .contains("catalog-version"));

    let path = tmp.write_json(".saber", &json!({"version": "1", "nodes": {}}));
    assert!(load_catalog(&path)
        .unwrap_err()
        .message
        .contains("catalog-version"));

    let path = tmp.write_json(".saber", &json!({"nodes": {}, "typo": true}));
    let err = load_catalog(&path).unwrap_err();
    assert!(err.message.contains("unknown field"), "{}", err.message);

    let path = tmp.write_json(
        ".saber",
        &json!({"nodes": {}, "extensions": {"x-experimental": {"anything": [1, 2, 3]}}}),
    );
    assert!(load_catalog(&path).is_ok());

    let path = tmp.write_json(".saber", &json!({"nodes": {}, "extensions": [1, 2]}));
    assert!(load_catalog(&path)
        .unwrap_err()
        .message
        .contains("extensions"));

    let path = tmp.write_json(".saber", &json!({"nodes": {}, "interfaces": {}}));
    let err = load_catalog(&path).unwrap_err();
    assert!(err.message.contains("reserved"), "{}", err.message);
    assert!(err.message.contains("interfaces"), "{}", err.message);

    tmp.write(
        ".saber",
        r#"{"nodes":{},"types":{"Point":{"kind":"record","fields":[]},"Point":{"kind":"record","fields":[]}}}"#,
    );
    let err = load_catalog(&tmp.path().join(".saber")).unwrap_err();
    assert!(err.message.contains("duplicate"), "{}", err.message);
    assert!(err.message.contains("Point"), "{}", err.message);
}

#[test]
fn nominal_type_declarations_valid_recursive_and_generic() {
    let tmp = TempDir::new();
    let path = write_script_catalog(
        &tmp,
        json!({
            "version": 1,
            "types": {
                "Point": {
                    "kind": "record",
                    "fields": [
                        {"name": "x", "type": "int"},
                        {"name": "y", "type": "float"}
                    ]
                },
                "Pair": {
                    "kind": "record",
                    "typeParams": ["A", "B"],
                    "fields": [
                        {"name": "left", "type": "A"},
                        {"name": "right", "type": "B"}
                    ]
                },
                "Shape": {
                    "kind": "enum",
                    "variants": [
                        {"name": "Empty"},
                        {"name": "Circle", "fields": [{"name": "radius", "type": "float"}]}
                    ]
                },
                "Score": {"kind": "alias", "type": "int"},
                "Tree": {
                    "kind": "record",
                    "fields": [
                        {"name": "value", "type": "int"},
                        {"name": "children", "type": "list<Tree>"}
                    ]
                }
            },
            "nodes": {
                "use": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [
                        {"name": "x", "type": "Point"},
                        {"name": "r", "type": "Result<Point>"},
                        {"name": "tree", "type": "Tree"}
                    ],
                    "outputs": [
                        {"name": "pair", "type": "Pair<int, string>"},
                        {"name": "shape", "type": "Shape"},
                        {"name": "score", "type": "Score"}
                    ]
                }
            }
        }),
    );
    let catalog = load_catalog(&path).unwrap();
    for name in ["Point", "Pair", "Shape", "Score", "Tree"] {
        assert!(catalog.types.contains(name), "missing {name}");
    }
    let order: Vec<&str> = catalog
        .type_declarations
        .iter()
        .map(|decl| decl.name.as_str())
        .collect();
    assert_eq!(order, ["Point", "Pair", "Shape", "Score", "Tree"]);
    assert_eq!(catalog.type_declarations[0].kind, TypeDeclKind::Record);
    assert_eq!(catalog.type_declarations[2].kind, TypeDeclKind::Enum);
    assert_eq!(catalog.type_declarations[3].kind, TypeDeclKind::Alias);
    assert_eq!(catalog.type_declarations[1].type_params, ["A", "B"]);
    assert!(catalog.nodes["use"].types.contains("Point"));
    assert!(load_catalog_node(&path, "use").is_ok());
    let workspace = load_workspace(tmp.path()).unwrap();
    assert!(workspace["use"].types.contains("Point"));
    let mut index = CatalogIndex::new(tmp.path()).unwrap();
    let indexed = index.resolve("use").unwrap().unwrap();
    assert!(indexed.types.contains("Point"));
    assert_eq!(indexed.inputs[0].type_name, "Point");

    // Inline nominal defaults are validated and coerced through the catalog registry.
    let tmp = TempDir::new();
    let path = write_script_catalog(
        &tmp,
        json!({
            "types": {
                "Point": {
                    "kind": "record",
                    "fields": [{"name": "x", "type": "int"}, {"name": "y", "type": "float"}]
                }
            },
            "nodes": {
                "use": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [
                        {"name": "x", "type": "Point", "default": {"x": 1, "y": 2}},
                        {"name": "r", "type": "Result<Point>", "default": {"tag": "Ok", "fields": {"value": {"x": 1, "y": 2.5}}}}
                    ],
                    "outputs": []
                }
            }
        }),
    );
    let catalog = load_catalog(&path).unwrap();
    let spec = &catalog.nodes["use"];
    assert!(spec.inputs[0].has_default);
    assert_eq!(
        spec.inputs[0].default,
        Some(saber_wire::CanonicalValue::Map(
            [
                ("x".to_string(), saber_wire::CanonicalValue::Int(1)),
                ("y".to_string(), saber_wire::CanonicalValue::Float(2.0)),
            ]
            .into_iter()
            .collect()
        ))
    );
    assert!(spec.inputs[1].has_default);

    let bad_default = write_script_catalog(
        &tmp,
        json!({
            "types": {
                "Point": {"kind": "record", "fields": [{"name": "x", "type": "int"}]}
            },
            "nodes": {
                "use": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [{"name": "x", "type": "Point", "default": {"x": 1, "z": 2}}],
                    "outputs": []
                }
            }
        }),
    );
    let err = load_catalog(&bad_default).unwrap_err();
    assert!(err.message.contains("default"), "{}", err.message);
    assert!(
        err.message.contains("missing") || err.message.contains("extra"),
        "{}",
        err.message
    );
}

#[test]
fn nominal_type_declaration_errors_are_structured() {
    let cases: Vec<(Value, &[&str])> = vec![
        (
            json!({"types": {"Bad": {"kind": "record", "fields": [{"name": "x", "type": "Missing"}]}}, "nodes": {}}),
            &["types.Bad", "Missing"],
        ),
        (
            json!({"types": {"Box": {"kind": "record", "typeParams": ["T"], "fields": [{"name": "v", "type": "T"}]},
                            "Bad": {"kind": "record", "fields": [{"name": "b", "type": "Box<int, string>"}]}}, "nodes": {}}),
            &["types.Bad", "type argument"],
        ),
        (
            json!({"types": {"Bad": {"kind": "record", "fields": [{"name": "q", "type": "queue<int>"}]}}, "nodes": {}}),
            &["types.Bad", "resource"],
        ),
        (
            json!({"types": {"Bad": {"kind": "alias", "type": "queue<int>"}}, "nodes": {}}),
            &["types.Bad", "resource"],
        ),
        (
            json!({"types": {"Bad": {"kind": "record", "fields": [{"name": "q", "type": "queue"}]}}, "nodes": {}}),
            &["types.Bad", "queue<T>"],
        ),
        (
            json!({"types": {"Bad": {"kind": "alias", "type": "job"}}, "nodes": {}}),
            &["types.Bad", "retired"],
        ),
        (
            json!({"types": {"Bad": {"kind": "record", "fields": [{"name": "x", "type": "int"}, {"name": "x", "type": "int"}]}}, "nodes": {}}),
            &["types.Bad", "x"],
        ),
        (
            json!({"types": {"Bad": {"kind": "enum", "variants": [{"name": "A"}, {"name": "A"}]}}, "nodes": {}}),
            &["types.Bad", "A"],
        ),
        (
            json!({"types": {"Value": {"kind": "alias", "type": "int"}}, "nodes": {}}),
            &["Value", "cannot be redefined"],
        ),
        (
            json!({"types": {"int": {"kind": "alias", "type": "int"}}, "nodes": {}}),
            &["int", "PascalCase"],
        ),
        (
            json!({"types": {"bad-name": {"kind": "record", "fields": []}}, "nodes": {}}),
            &["bad-name", "PascalCase"],
        ),
        (
            json!({"types": {"Point": {"kind": "record", "fields": [], "typo": true}}, "nodes": {}}),
            &["Point", "unknown field"],
        ),
        (
            json!({"types": {"Point": {"kind": "record", "fields": [{"name": "x", "type": "int", "typo": true}]}}, "nodes": {}}),
            &["Point", "unknown field"],
        ),
        (
            json!({"types": {"Point": {"kind": "enum", "variants": [{"name": "A", "typo": 1}]}}, "nodes": {}}),
            &["Point", "unknown field"],
        ),
        (
            json!({"types": {"Point": {"kind": "record", "typeParams": ["T", "T"], "fields": []}}, "nodes": {}}),
            &["Point", "repeats"],
        ),
        (
            json!({"types": {"Point": {"kind": "record", "fields": []}, "Bad": {"kind": "record", "fields": [{"name": "p", "type": "Point<int>"}]}}, "nodes": {}}),
            &["Bad", "takes no type arguments"],
        ),
    ];
    for (document, needles) in cases {
        let tmp = TempDir::new();
        let path = tmp.write_json(".saber", &document);
        let err = load_catalog(&path).unwrap_err();
        for needle in needles {
            assert!(
                err.message.contains(needle),
                "expected {needle:?} in {:?}",
                err.message
            );
        }
        assert!(
            err.message.contains(&path.display().to_string()),
            "path missing from {:?}",
            err.message
        );
    }
}

#[test]
fn primitive_contracts_validate_against_builtin_catalog() {
    let tmp = TempDir::new();
    let path = tmp.write_json(
        ".saber",
        &json!({
            "nodes": {
                "add_local_alias": primitive_entry(
                    "int.add",
                    json!([{"name": "x", "type": "int"}, {"name": "y", "type": "int"}]),
                    json!([{"name": "sum", "type": "int"}])
                ),
                "length": {
                    "kind": "primitive",
                    "intrinsic": "list.length",
                    "exec": {"in": 0, "out": 0},
                    "typeParams": ["T"],
                    "inputs": [{"name": "list", "type": "list<T>"}],
                    "outputs": [{"name": "length", "type": "int"}]
                },
                "less": {
                    "kind": "primitive",
                    "intrinsic": "less",
                    "exec": {"in": 0, "out": 0},
                    "typeParams": ["T"],
                    "typeConstraints": {"T": ["int", "float", "string", "bytes"]},
                    "inputs": [
                        {"name": "left", "type": "T"},
                        {"name": "right", "type": "T"}
                    ],
                    "outputs": [{"name": "less", "type": "bool"}]
                }
            }
        }),
    );
    let catalog = load_catalog(&path).unwrap();
    let add = &catalog.nodes["add_local_alias"];
    assert_eq!(add.kind, CatalogNodeKind::Primitive);
    assert!(add.is_primitive());
    assert_eq!(add.intrinsic.as_deref(), Some("int.add"));
    assert!(add.effects.is_empty());
    assert_eq!(add.type_params, Vec::<String>::new());
    assert_eq!(catalog.nodes["length"].type_params, ["T"]);
    assert_eq!(
        catalog.nodes["less"].type_constraints["T"],
        ["int", "float", "string", "bytes"]
    );

    // Alias key differs from intrinsic ID; primitive is definition-bearing and preflights.
    let mut node_catalog = indexmap::IndexMap::new();
    node_catalog.insert("add_local_alias".to_string(), add.clone());
    let spatial = spatial_from_nodes(vec![
        start_node(),
        node_graph(
            "add_local_alias",
            vec![
                pin("p-x", "data", "input", Some("x")),
                pin("p-y", "data", "input", Some("y")),
                pin("p-sum", "data", "output", Some("sum")),
            ],
        ),
    ]);
    let binding = bind_graph(
        &spatial,
        &node_catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(binding.ok(), "{:?}", binding.diagnostics);
    let graph = binding.graph.unwrap();
    let bound = graph
        .nodes
        .iter()
        .find(|node| node.name == "add_local_alias")
        .unwrap();
    assert!(bound.is_primitive());
    assert_eq!(bound.intrinsic.as_deref(), Some("int.add"));
    assert!(bound.effects.is_empty());
    let preflight = saber_compiler::preflight_bound_graph(&graph);
    assert!(preflight.ok, "{:?}", preflight.nodes);
    let report = preflight
        .nodes
        .iter()
        .find(|report| report.node_name == "add_local_alias")
        .unwrap();
    assert_eq!(report.status, "ok");
    assert_eq!(report.artifact_kind.as_deref(), Some("primitive"));
    assert_eq!(report.language, None);
    assert_eq!(report.cache_key, None);

    // Each mismatch class is rejected with node/path/intrinsic context.
    let valid_add = primitive_entry(
        "int.add",
        json!([{"name": "x", "type": "int"}, {"name": "y", "type": "int"}]),
        json!([{"name": "sum", "type": "int"}]),
    );
    let mut wrong_exec = valid_add.clone();
    wrong_exec["exec"] = json!({"in": 1, "out": 1});
    let mut wrong_input_name = valid_add.clone();
    wrong_input_name["inputs"][0]["name"] = json!("left");
    let mut wrong_input_type = valid_add.clone();
    wrong_input_type["inputs"][0]["type"] = json!("float");
    let mut wrong_input_order = valid_add.clone();
    wrong_input_order["inputs"] = json!([
        {"name": "y", "type": "int"},
        {"name": "x", "type": "int"}
    ]);
    let mut wrong_output = valid_add.clone();
    wrong_output["outputs"] = json!([{"name": "sum", "type": "float"}]);
    let mut extra_output = valid_add.clone();
    extra_output["outputs"] = json!([
        {"name": "sum", "type": "int"},
        {"name": "extra", "type": "int"}
    ]);
    let mut error_pin = valid_add.clone();
    error_pin["error"] = json!({"name": "error", "type": "Error"});
    let mut missing_intrinsic = valid_add.clone();
    missing_intrinsic
        .as_object_mut()
        .unwrap()
        .remove("intrinsic");
    let mut bad_intrinsic_format = valid_add.clone();
    bad_intrinsic_format["intrinsic"] = json!("Int.Add");
    let mut unknown_intrinsic = valid_add.clone();
    unknown_intrinsic["intrinsic"] = json!("int.fly");
    let mut generic_without_params = primitive_entry(
        "list.length",
        json!([{"name": "list", "type": "list<int>"}]),
        json!([{"name": "length", "type": "int"}]),
    );
    generic_without_params["typeParams"] = json!([]);
    let mut constraints_mismatch = json!({
        "kind": "primitive",
        "intrinsic": "less",
        "exec": {"in": 0, "out": 0},
        "typeParams": ["T"],
        "typeConstraints": {"T": ["int", "float"]},
        "inputs": [
            {"name": "left", "type": "T"},
            {"name": "right", "type": "T"}
        ],
        "outputs": [{"name": "less", "type": "bool"}]
    });
    let _ = &mut constraints_mismatch;
    let mut primitive_with_language = valid_add.clone();
    primitive_with_language["language"] = json!("python");
    let mut primitive_with_script = valid_add.clone();
    primitive_with_script["script"] = json!("lib.py");
    let mut primitive_with_abstract = valid_add.clone();
    primitive_with_abstract["abstract"] = json!(true);
    let mut primitive_with_default = valid_add.clone();
    primitive_with_default["inputs"][0]["default"] = json!(1);
    let mut primitive_with_mock = valid_add.clone();
    primitive_with_mock["outputs"][0]["mock"] = json!(1);
    let mut primitive_with_partial = valid_add.clone();
    primitive_with_partial["partial"] = json!(true);
    let mut primitive_with_effect = valid_add.clone();
    primitive_with_effect["effects"] = json!(["fs.read"]);

    let failure_cases: Vec<(Value, &[&str])> = vec![
        (wrong_exec, &["contract mismatch", "exec expected"]),
        (wrong_input_name, &["contract mismatch", "inputs[0].name"]),
        (wrong_input_type, &["contract mismatch", "inputs[0].type"]),
        (wrong_input_order, &["contract mismatch", "inputs[0].name"]),
        (wrong_output, &["contract mismatch", "outputs[0].type"]),
        (extra_output, &["contract mismatch", "outputs"]),
        (error_pin, &["error pin"]),
        (missing_intrinsic, &["missing required field", "intrinsic"]),
        (bad_intrinsic_format, &["intrinsic", "dot-namespaced"]),
        (unknown_intrinsic, &["unknown intrinsic", "int.fly"]),
        (generic_without_params, &["contract mismatch", "typeParams"]),
        (
            constraints_mismatch,
            &["contract mismatch", "typeConstraints"],
        ),
        (
            primitive_with_language,
            &["not allowed on primitive", "language"],
        ),
        (
            primitive_with_script,
            &["not allowed on primitive", "script"],
        ),
        (
            primitive_with_abstract,
            &["not allowed on primitive", "abstract"],
        ),
        (primitive_with_default, &["defaults or mocks"]),
        (
            primitive_with_mock,
            &["mocks are only allowed on abstract nodes"],
        ),
        (primitive_with_partial, &["unknown field", "partial"]),
        (primitive_with_effect, &["effects", "pure nodes"]),
    ];
    for (entry, needles) in failure_cases {
        let tmp = TempDir::new();
        let path = tmp.write_json(".saber", &json!({"nodes": {"bad_primitive": entry}}));
        let err = load_catalog(&path).unwrap_err();
        assert!(
            err.message.contains("bad_primitive"),
            "node name missing: {}",
            err.message
        );
        assert!(
            err.message.contains(&path.display().to_string()),
            "path missing: {}",
            err.message
        );
        for needle in needles {
            assert!(
                err.message.contains(needle),
                "expected {needle:?} in {:?}",
                err.message
            );
        }
    }
    let err = load_catalog(&tmp.write_json(
        ".saber",
        &json!({"nodes": {"add_local_alias": primitive_entry(
            "int.add",
            json!([{"name": "x", "type": "int"}, {"name": "y", "type": "int"}]),
            json!([{"name": "sum", "type": "int"}])
        )}}),
    ))
    .unwrap();
    assert_eq!(err.nodes.len(), 1);
}

#[test]
fn node_metadata_effects_invocation_type_params_and_value_classes() {
    let tmp = TempDir::new();
    let path = write_script_catalog(
        &tmp,
        json!({
            "version": 1,
            "types": {
                "Point": {
                    "kind": "record",
                    "fields": [{"name": "x", "type": "int"}]
                },
                "Score": {"kind": "alias", "type": "int"}
            },
            "nodes": {
                "work": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 1, "out": 1},
                    "execIn": ["run"],
                    "execOut": ["done"],
                    "typeParams": ["T"],
                    "effects": ["fs.read", "time"],
                    "inputs": [
                        {"name": "x", "type": "T", "valueClass": "immutable"},
                        {"name": "point", "type": "Point", "valueClass": "immutable"},
                        {"name": "score", "type": "Score", "valueClass": "copy"},
                        {"name": "flag", "type": "bool", "valueClass": "copy"},
                        {"name": "text", "type": "string", "valueClass": "immutable"}
                    ],
                    "outputs": [{"name": "result", "type": "list<T>", "valueClass": "immutable"}],
                    "error": {"name": "error", "type": "Error"}
                },
                "legacy_error": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 1, "out": 1},
                    "inputs": [],
                    "outputs": [],
                    "error": {"name": "error", "type": "string"}
                }
            }
        }),
    );
    let catalog = load_catalog(&path).unwrap();
    let work = &catalog.nodes["work"];
    assert_eq!(work.type_params, ["T"]);
    assert_eq!(work.effects, ["fs.read", "time"]);
    assert_eq!(work.exec_in_names, ["run"]);
    assert_eq!(work.exec_out_names, ["done"]);
    assert!(!work.is_event_component());
    assert_eq!(work.inputs[0].value_class.as_deref(), Some("immutable"));
    assert_eq!(work.inputs[2].value_class.as_deref(), Some("copy"));
    assert_eq!(work.outputs[0].value_class.as_deref(), Some("immutable"));
    assert_eq!(work.error.as_ref().unwrap().type_name, "Error");
    // Legacy catalog `"string"` error pins remain loadable and normalize to the
    // structured `Error` prelude contract.
    assert_eq!(
        catalog.nodes["legacy_error"]
            .error
            .as_ref()
            .unwrap()
            .type_name,
        "Error"
    );

    // Binding propagates node and pin metadata.
    let mut node_catalog = indexmap::IndexMap::new();
    node_catalog.insert("work".to_string(), work.clone());
    let mut literal = node_graph("literal", vec![pin("lit-out", "data", "output", Some("7"))]);
    literal["id"] = json!("lit");
    let spatial: saber_compiler::extract::SpatialGraph = serde_json::from_value(json!({
        "nodes": [
            start_node(),
            literal,
            node_graph(
                "work",
                vec![
                    pin("w-exec-in", "exec", "input", None),
                    pin("w-exec-out", "exec", "output", Some("1")),
                    pin("w-exec-error", "exec", "output", Some("2")),
                    pin("w-x", "data", "input", Some("x")),
                    pin("w-point", "data", "input", Some("point")),
                    pin("w-score", "data", "input", Some("score")),
                    pin("w-flag", "data", "input", Some("flag")),
                    pin("w-text", "data", "input", Some("text")),
                    pin("w-result", "data", "output", Some("result")),
                    pin("w-error", "data", "output", Some("error")),
                ],
            )
        ],
        "wires": [
            {"id": "w-literal-x", "source_pin_id": "lit-out", "target_pin_id": "w-x"}
        ]
    }))
    .unwrap();
    let binding = bind_graph(
        &spatial,
        &node_catalog,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    );
    assert!(binding.ok(), "{:?}", binding.diagnostics);
    let graph = binding.graph.unwrap();
    let bound = graph.nodes.iter().find(|node| node.name == "work").unwrap();
    assert_eq!(bound.effects, ["fs.read", "time"]);
    assert_eq!(bound.type_params, ["T"]);
    assert_eq!(
        bound.data_inputs[0].value_class.as_deref(),
        Some("immutable")
    );
    assert_eq!(bound.data_inputs[2].value_class.as_deref(), Some("copy"));
    assert_eq!(
        bound.data_outputs[0].value_class.as_deref(),
        Some("immutable")
    );
    // Static monomorphization specialized this occurrence to T=int.
    assert_eq!(bound.type_args.get("T").map(String::as_str), Some("int"));
    assert_eq!(bound.data_inputs[0].type_name, "int");
    assert_eq!(bound.data_outputs[0].type_name, "list<int>");
    let specialized = bound.definition.as_ref().unwrap();
    assert!(specialized.type_params.is_empty());
    assert_eq!(specialized.inputs[0].type_name, "int");
    assert_eq!(specialized.outputs[0].type_name, "list<int>");

    // Resources and graph interface pins enforce their frozen value classes.
    let tmp = TempDir::new();
    tmp.write("inner.excalidraw", "{}");
    let path = tmp.write_json(
        ".saber",
        &json!({
            "nodes": {
                "wrapper": {
                    "kind": "graph", "graph": "inner.excalidraw",
                    "exec": {"in": 1, "out": 1},
                    "inputs": [
                        {"name": "q", "type": "queue<int>", "valueClass": "shared"}
                    ],
                    "outputs": []
                }
            }
        }),
    );
    assert!(load_catalog(&path).is_ok());

    let failures: Vec<(Value, &[&str])> = vec![
        (
            json!({"nodes": {"x": {"kind": "primitive", "intrinsic": "bool.not", "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "value", "type": "bool"}], "outputs": [{"name": "result", "type": "bool"}], "effects": ["time"]}}}),
            &["pure nodes", "effects"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0}, "effects": ["fs..read"], "inputs": [], "outputs": []}}}),
            &["effects", "fs..read"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0}, "effects": ["FS.Read"], "inputs": [], "outputs": []}}}),
            &["effects", "FS.Read"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0}, "effects": ["time", "time"], "inputs": [], "outputs": []}}}),
            &["effects", "repeats"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 1, "out": 1}, "invocation": "persistent", "inputs": [], "outputs": []}}}),
            &["invocation", "unknown field"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 1, "out": 1}, "execIn": ["run", "extra"], "inputs": [], "outputs": []}}}),
            &["execIn", "exec count"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 2, "out": 1}, "execIn": ["run", "run"], "inputs": [], "outputs": []}}}),
            &["execIn", "repeats"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 1, "out": 1}, "execOut": ["done"],
                "inputs": [], "outputs": [{"name": "out", "type": "int", "emitsOn": "missing"}]}}}),
            &["emitsOn", "missing"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 1, "out": 1}, "execOut": ["done"],
                "inputs": [], "outputs": [{"name": "out", "type": "int", "emitsOn": 1}]}}}),
            &["emitsOn", "error pin"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 1, "out": 1}, "inputs": [], "outputs": [{"name": "out", "type": "int", "emitsOn": "done"}]}}}),
            &["emitsOn", "unknown execOut"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 1, "out": 1}, "inputs": [{"name": "x", "type": "int", "emitsOn": "done"}], "outputs": []}}}),
            &["emitsOn", "output pins"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 1, "out": 1}, "inputs": [{"name": "q", "type": "queue<int>"}], "outputs": []}}}),
            &["queue<Value>", "Python"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 1, "out": 1}, "inputs": [], "outputs": [{"name": "q", "type": "queue<Value>"}]}}}),
            &["queue", "output"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0}, "inputs": [{"name": "x", "type": "bool", "valueClass": "linear"}], "outputs": []}}}),
            &["valueClass", "bool", "copy"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0}, "inputs": [{"name": "x", "type": "string", "valueClass": "copy"}], "outputs": []}}}),
            &["valueClass", "string", "immutable"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0}, "inputs": [{"name": "x", "type": "bool", "valueClass": "cheap"}], "outputs": []}}}),
            &["valueClass", "cheap"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0}, "typeParams": ["T"], "inputs": [{"name": "x", "type": "T", "valueClass": "linear"}], "outputs": []}}}),
            &["valueClass", "linear"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0}, "inputs": [{"name": "x", "type": "int", "valueClass": "copy"}, {"name": "x", "type": "int"}], "outputs": []}}}),
            &["duplicate pin name"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 1, "out": 1}, "inputs": [], "outputs": [], "error": {"name": "error", "type": "int"}}}}),
            &["error", "Error"],
        ),
        (
            json!({"nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0}, "typeParams": ["T", "T"], "inputs": [], "outputs": []}}}),
            &["typeParams", "T"],
        ),
    ];
    for (document, needles) in failures {
        let tmp = TempDir::new();
        let path = write_script_catalog(&tmp, document);
        let err = load_catalog(&path).unwrap_err();
        for needle in needles {
            assert!(
                err.message.contains(needle),
                "expected {needle:?} in {:?}",
                err.message
            );
        }
    }

    let tmp = TempDir::new();
    tmp.write("inner.excalidraw", "{}");
    let bad_resource_class = tmp.write_json(
        ".saber",
        &json!({"nodes": {"wrapper": {"kind": "graph", "graph": "inner.excalidraw",
            "exec": {"in": 1, "out": 1},
            "inputs": [{"name": "q", "type": "queue<int>", "valueClass": "linear"}], "outputs": []}}}),
    );
    let err = load_catalog(&bad_resource_class).unwrap_err();
    assert!(err.message.contains("queue"), "{}", err.message);
    assert!(err.message.contains("shared"), "{}", err.message);

    let tmp = TempDir::new();
    let bad_nominal = write_script_catalog(
        &tmp,
        json!({
            "types": {"Point": {"kind": "record", "fields": [{"name": "x", "type": "int"}]}},
            "nodes": {"use": {"language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "p", "type": "Point", "valueClass": "copy"}], "outputs": []}}
        }),
    );
    let err = load_catalog(&bad_nominal).unwrap_err();
    assert!(err.message.contains("Point"), "{}", err.message);
    assert!(err.message.contains("immutable"), "{}", err.message);
}

#[test]
fn builtin_catalog_is_deterministic_and_complete() {
    let catalog = builtin_catalog();
    assert_eq!(catalog.version, 1);
    let ids: Vec<&str> = catalog
        .entries
        .iter()
        .map(|entry| entry.intrinsic.as_str())
        .collect();
    let schema = saber_schema::IntrinsicsIndex::shared();
    let expected: Vec<&str> = schema
        .all()
        .iter()
        .map(|spec| spec.intrinsic.as_str())
        .collect();
    assert_eq!(ids, expected);
    assert_eq!(ids.len(), 40);
    assert_eq!(ids.first(), Some(&"bool.not"));
    assert_eq!(ids.last(), Some(&"less"));

    let value = builtin_catalog_value();
    assert_eq!(value["version"], 1);
    let nodes = value["nodes"].as_object().unwrap();
    assert_eq!(nodes.len(), 40);
    let node_ids: Vec<&str> = nodes.keys().map(String::as_str).collect();
    assert_eq!(node_ids, ids);

    let int_add = &value["nodes"]["int.add"];
    assert_eq!(
        *int_add,
        json!({
            "kind": "primitive",
            "intrinsic": "int.add",
            "exec": {"in": 0, "out": 0},
            "inputs": [{"name": "x", "type": "int"}, {"name": "y", "type": "int"}],
            "outputs": [{"name": "sum", "type": "int"}],
            "typeParams": [],
            "typeConstraints": {},
            "partial": true,
            "effects": [],
            "abstract": false
        })
    );
    let list_get = &value["nodes"]["list.get"];
    assert_eq!(list_get["kind"], "primitive");
    assert_eq!(list_get["typeParams"], json!(["T"]));
    assert_eq!(list_get["partial"], true);
    assert_eq!(
        list_get["inputs"],
        json!([
            {"name": "list", "type": "list<T>"},
            {"name": "index", "type": "int"}
        ])
    );
    assert_eq!(list_get["outputs"], json!([{"name": "value", "type": "T"}]));
    let less = &value["nodes"]["less"];
    assert_eq!(
        less["typeConstraints"],
        json!({"T": ["int", "float", "string", "bytes"]})
    );
    for removed in ["list.concat", "string.at", "bytes.from_list"] {
        assert!(nodes.get(removed).is_none(), "{removed} must be absent");
    }
}

#[test]
fn dynamic_pin_type_is_restricted_to_non_abstract_python_script_pins() {
    let tmp = TempDir::new();
    tmp.write("lib.py", "def work(x):\n    return x\n");
    tmp.write("lib.rs", "pub fn work() {}\n");
    let path = tmp.write_json(
        ".saber",
        &json!({
            "nodes": {
                "work": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [{"name": "x", "type": "dynamic"}],
                    "outputs": [{"name": "y", "type": "dynamic", "valueClass": "immutable"}]
                }
            }
        }),
    );
    let catalog = load_catalog(&path).unwrap();
    assert_eq!(catalog.nodes["work"].inputs[0].type_name, "dynamic");
    assert_eq!(catalog.nodes["work"].outputs[0].type_name, "dynamic");
    assert_eq!(
        catalog.nodes["work"].outputs[0].value_class.as_deref(),
        Some("immutable")
    );

    let python = json!({
        "language": "python", "languageVersion": "3.14", "script": "lib.py",
        "exec": {"in": 0, "out": 0},
        "inputs": [{"name": "x", "type": "dynamic"}],
        "outputs": []
    });
    let cases: Vec<(&str, Value, &[&str])> = vec![
        (
            "rust script node",
            json!({
                "language": "rust", "languageVersion": "1.99", "script": "lib.rs",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "x", "type": "dynamic"}],
                "outputs": []
            }),
            &["dynamic", "Python"],
        ),
        (
            "abstract python script node",
            json!({
                "language": "python", "languageVersion": "3.14", "script": "lib.py",
                "abstract": true,
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "x", "type": "dynamic"}],
                "outputs": []
            }),
            &["dynamic", "abstract"],
        ),
        (
            "graph node",
            json!({
                "kind": "graph", "graph": "inner.excalidraw",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "x", "type": "dynamic"}],
                "outputs": []
            }),
            &["dynamic", "Python"],
        ),
        (
            "primitive node",
            json!({
                "kind": "primitive", "intrinsic": "int.add",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "x", "type": "dynamic"}, {"name": "y", "type": "int"}],
                "outputs": [{"name": "sum", "type": "int"}]
            }),
            &["dynamic", "Python"],
        ),
        (
            "nested list<dynamic>",
            json!({
                "language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "x", "type": "list<dynamic>"}],
                "outputs": []
            }),
            &["dynamic", "top-level"],
        ),
        (
            "nested map<string, dynamic>",
            json!({
                "language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "x", "type": "map<string, dynamic>"}],
                "outputs": []
            }),
            &["dynamic", "top-level"],
        ),
        (
            "default on dynamic pin",
            json!({
                "language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "x", "type": "dynamic", "default": 1}],
                "outputs": []
            }),
            &["dynamic", "default"],
        ),
        (
            "mock on dynamic pin",
            json!({
                "language": "python", "languageVersion": "3.14", "script": "lib.py",
                "abstract": true,
                "exec": {"in": 0, "out": 0},
                "inputs": [],
                "outputs": [{"name": "y", "type": "dynamic", "mock": 1}]
            }),
            &["dynamic", "mock"],
        ),
        (
            "error pin type dynamic",
            json!({
                "language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 1, "out": 1},
                "inputs": [],
                "outputs": [],
                "error": {"name": "error", "type": "dynamic"}
            }),
            &["error pins", "Error"],
        ),
        (
            "wrong dynamic valueClass",
            json!({
                "language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0},
                "inputs": [{"name": "x", "type": "dynamic", "valueClass": "copy"}],
                "outputs": []
            }),
            &["valueClass", "immutable"],
        ),
        (
            "dynamic type parameter",
            json!({
                "language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0},
                "typeParams": ["dynamic"],
                "inputs": [],
                "outputs": []
            }),
            &["type parameter", "dynamic"],
        ),
        (
            "dynamic type constraint",
            json!({
                "language": "python", "languageVersion": "3.14", "script": "lib.py",
                "exec": {"in": 0, "out": 0},
                "typeParams": ["T"],
                "typeConstraints": {"T": ["dynamic"]},
                "inputs": [{"name": "x", "type": "T"}],
                "outputs": []
            }),
            &["typeConstraints", "dynamic"],
        ),
    ];
    for (label, node, needles) in cases {
        let tmp = TempDir::new();
        tmp.write("lib.py", "def work(x):\n    return x\n");
        tmp.write("lib.rs", "pub fn work() {}\n");
        tmp.write("inner.excalidraw", "{}");
        let path = tmp.write_json(".saber", &json!({"nodes": {"work": node}}));
        let err = load_catalog(&path).unwrap_err();
        for needle in needles {
            assert!(
                err.message.contains(needle),
                "{label}: expected {needle:?} in {:?}",
                err.message
            );
        }
    }

    // Nominal declarations cannot use dynamic in fields or alias targets.
    for document in [
        json!({"types": {"Bad": {"kind": "record", "fields": [{"name": "x", "type": "dynamic"}]}}, "nodes": {}}),
        json!({"types": {"Bad": {"kind": "alias", "type": "dynamic"}}, "nodes": {}}),
    ] {
        let tmp = TempDir::new();
        let path = tmp.write_json(".saber", &document);
        let err = load_catalog(&path).unwrap_err();
        assert!(err.message.contains("dynamic"), "{}", err.message);
        assert!(err.message.contains("Bad"), "{}", err.message);
    }
    let _ = python;
}

#[test]
fn script_node_function_alias_and_display_name() {
    let tmp = TempDir::new();
    tmp.write("lib.py", "def actual_impl(x):\n    return x\n");
    let path = tmp.write_json(
        ".saber",
        &json!({
            "nodes": {
                "friendly_node": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "lib.py",
                    "function": "actual_impl",
                    "displayName": "Friendly Node",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [{"name": "x", "type": "int"}],
                    "outputs": [{"name": "result", "type": "int"}]
                }
            }
        }),
    );
    let catalog = load_catalog(&path).unwrap();
    let spec = catalog.nodes.get("friendly_node").unwrap();
    assert_eq!(spec.name, "friendly_node");
    assert_eq!(spec.function_name, "actual_impl");
    assert_eq!(spec.display_name.as_deref(), Some("Friendly Node"));

    let bad = tmp.write_json(
        ".saber",
        &json!({
            "nodes": {
                "friendly_node": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "lib.py",
                    "function": "missing_impl",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [],
                    "outputs": []
                }
            }
        }),
    );
    let err = load_catalog(&bad).unwrap_err();
    assert!(
        err.message
            .contains("no top-level function named 'missing_impl'"),
        "{}",
        err.message
    );

    let bad = tmp.write_json(
        ".saber",
        &json!({
            "nodes": {
                "friendly_node": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "lib.py",
                    "function": "not valid",
                    "exec": {"in": 0, "out": 0},
                    "inputs": [],
                    "outputs": []
                }
            }
        }),
    );
    let err = load_catalog(&bad).unwrap_err();
    assert!(err.message.contains("function"), "{}", err.message);

    let bad = tmp.write_json(
        ".saber",
        &json!({
            "nodes": {
                "friendly_node": {
                    "language": "python",
                    "languageVersion": "3.14",
                    "script": "lib.py",
                    "displayName": 7,
                    "exec": {"in": 0, "out": 0},
                    "inputs": [],
                    "outputs": []
                }
            }
        }),
    );
    let err = load_catalog(&bad).unwrap_err();
    assert!(err.message.contains("displayName"), "{}", err.message);
}

#[test]
fn script_event_component_contract_and_emits_on_resolution() {
    let tmp = TempDir::new();
    tmp.write(
        "lib.py",
        "def ui(ctx):\n    pass\n\ndef plain(x):\n    return x\n",
    );
    tmp.write(
        "rust_ui.rs",
        "pub fn rust_ui(ctx: &mut ComponentContext) -> bool { true }\n",
    );
    let path = tmp.write_json(
        ".saber",
        &json!({
            "version": 1,
            "nodes": {
                "ui": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 2, "out": 2},
                    "execIn": ["start", "wake"],
                    "execOut": ["end", "clicked"],
                    "inputs": [{"name": "commands", "type": "queue<Value>"}],
                    "outputs": [
                        {"name": "closed", "type": "bool", "emitsOn": "end"},
                        {"name": "button", "type": "string", "emitsOn": 1}
                    ]
                },
                "rust_ui": {
                    "language": "rust", "languageVersion": "1.99", "script": "rust_ui.rs",
                    "exec": {"in": 1, "out": 1},
                    "inputs": [{"name": "commands", "type": "queue<int>"}],
                    "outputs": [{"name": "closed", "type": "bool"}]
                },
                "plain": {
                    "language": "python", "languageVersion": "3.14", "script": "lib.py",
                    "exec": {"in": 1, "out": 1},
                    "inputs": [{"name": "x", "type": "int"}],
                    "outputs": [{"name": "y", "type": "int"}]
                }
            }
        }),
    );
    let catalog = load_catalog(&path).unwrap();
    let ui = &catalog.nodes["ui"];
    assert_eq!(ui.exec_in_names, ["start", "wake"]);
    assert_eq!(ui.exec_out_names, ["end", "clicked"]);
    assert!(ui.is_event_component());
    assert_eq!(ui.inputs[0].type_name, "queue<Value>");
    assert!(ui.inputs[0].is_queue_capability());
    assert_eq!(ui.outputs[0].emits_on.as_deref(), Some("end"));
    assert_eq!(ui.outputs[0].emits_on_ordinal, Some(0));
    assert_eq!(ui.outputs[0].output_group(), 0);
    assert_eq!(ui.outputs[1].emits_on.as_deref(), Some("1"));
    assert_eq!(ui.outputs[1].emits_on_ordinal, Some(1));
    assert_eq!(ui.outputs[1].output_group(), 1);

    let rust_ui = &catalog.nodes["rust_ui"];
    assert_eq!(rust_ui.inputs[0].type_name, "queue<int>");
    assert!(rust_ui.is_event_component());

    let plain = &catalog.nodes["plain"];
    assert!(!plain.is_event_component());
    assert_eq!(plain.outputs[0].output_group(), 0);
}
