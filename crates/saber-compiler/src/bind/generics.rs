//! Static monomorphization of generic node occurrences (Frozen Semantics 1.4).
//!
//! The solver runs after all nodes in a graph have been bound to their catalog
//! contracts and before wire type validation/ownership checking. It infer-concrete
//! type arguments for every node occurrence that declares `typeParams` by
//! unifying the definition's pin type expressions against connected data wires.
//!
//! Inference order is deterministic and local:
//!
//! 1. Start with all declared type parameters unbound.
//! 2. Walk every data wire in graph order (source output pin type unified with
//!    target input pin type), binding unbound parameters to concrete types
//!    (including graph-level symbolic type parameters while binding a generic
//!    graph template).
//! 3. Repeat passes until no new binding is discovered (fixed point). This
//!    propagates types through chains such as `literal -> list<T> -> T -> int`.
//! 4. Validate that every used type parameter resolved, that no two
//!    constraints conflict, and that `typeConstraints` are satisfied.
//! 5. Specialize each successful occurrence's cloned `NodeSpec` definition
//!    and `DataPinBinding` type names to concrete canonical types.
//!
//! `int` may widen to `float` where `float` is expected. A parameter already
//! bound to `int` accepts a conflicting `float` constraint by widening its
//! resolved argument to `float` (so `int` inputs widen at the boundary).
//! `Value` is never used to bind an unconstrained type parameter; it is an
//! explicit dynamic boundary, not a wildcard for a concrete type argument.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use saber_schema::TypeSystemIndex;
use saber_wire::{format_type, NominalRegistry, TypeSpec};

use super::*;
use crate::catalog::spec_contains_type_param;

#[derive(Debug, Clone)]
struct Origin {
    description: String,
    type_text: String,
}

#[derive(Debug, Clone)]
struct NodeSolve {
    id: String,
    name: String,
    params: Vec<String>,
    graph_params: Vec<String>,
    registry: NominalRegistry,
    bindings: BTreeMap<String, TypeSpec>,
    origins: BTreeMap<String, Origin>,
    input_patterns: BTreeMap<usize, TypeSpec>,
    output_patterns: BTreeMap<usize, TypeSpec>,
    failed: bool,
}

#[derive(Debug, Clone)]
struct WireTrace {
    description: String,
}

#[derive(Debug, Clone)]
struct ConflictRecord {
    node_idx: usize,
    param: String,
    existing: TypeSpec,
    new_type: TypeSpec,
    trace: WireTrace,
}

#[derive(Debug, Clone)]
struct Provenance {
    node_idx: usize,
    param: String,
    existing: TypeSpec,
}

#[derive(Debug, Clone)]
enum Operand {
    Pattern(TypeSpec),
    Value(TypeSpec),
}

#[derive(Debug, Clone)]
struct Expr {
    idx: usize,
    kind: Operand,
    prov: Option<Provenance>,
}

fn parse_type_in_node_context(
    type_name: &str,
    registry: &NominalRegistry,
    params: &[String],
    graph_params: &[String],
) -> Option<TypeSpec> {
    let schema = TypeSystemIndex::shared();
    let mut context = registry.type_context();
    for param in params.iter().chain(graph_params.iter()) {
        context.declare_type_param(param.clone());
    }
    let trimmed = type_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    TypeSpec::parse_in_context(trimmed, schema, &context)
        .or_else(|_| TypeSpec::parse(trimmed))
        .ok()
}

pub(super) fn type_string_contains_param_name(type_name: &str, param: &str) -> bool {
    // Token-ish check for fallback diagnostics when a type string could not be
    // parsed (for example an inner generic graph pin left unresolved).
    let mut token = String::new();
    for ch in type_name.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            token.push(ch);
        } else {
            if token == param {
                return true;
            }
            token.clear();
        }
    }
    token == param
}

/// Wire compatibility after generic substitution: exact canonical types match,
/// `int` widens to `float` recursively through containers/type arguments.
/// `Value` is not a wildcard for concrete types.
pub(super) fn wire_types_compatible(actual: &TypeSpec, expected: &TypeSpec) -> bool {
    if actual == expected {
        return true;
    }
    match (actual, expected) {
        (TypeSpec::Int, TypeSpec::Float) => true,
        (TypeSpec::List(left), TypeSpec::List(right)) => wire_types_compatible(left, right),
        (TypeSpec::Map(left), TypeSpec::Map(right)) => wire_types_compatible(left, right),
        (TypeSpec::Queue(left), TypeSpec::Queue(right)) => wire_types_compatible(left, right),
        (
            TypeSpec::Nominal {
                name: left_name,
                args: left_args,
            },
            TypeSpec::Nominal {
                name: right_name,
                args: right_args,
            },
        ) => {
            left_name == right_name
                && left_args.len() == right_args.len()
                && left_args
                    .iter()
                    .zip(right_args.iter())
                    .all(|(left, right)| wire_types_compatible(left, right))
        }
        _ => false,
    }
}

/// Wire compatibility with nominal aliases resolved through each endpoint's
/// catalog registry. Aliases are transparent: `Score` (alias of `int`) is
/// compatible with `int` in both directions.
pub(super) fn wire_types_compatible_with_registries(
    actual: &TypeSpec,
    expected: &TypeSpec,
    actual_registry: &NominalRegistry,
    expected_registry: &NominalRegistry,
) -> bool {
    let actual = resolve_nominal_aliases(actual, actual_registry);
    let expected = resolve_nominal_aliases(expected, expected_registry);
    wire_types_compatible(&actual, &expected)
}

pub(super) fn parse_wire_type(
    type_name: &str,
    registry: &NominalRegistry,
    type_params: &[String],
    graph_params: &[String],
) -> Option<TypeSpec> {
    parse_type_in_node_context(type_name, registry, type_params, graph_params)
}

fn own_param(states: &[NodeSolve], idx: usize, spec: &TypeSpec) -> Option<String> {
    if let TypeSpec::Nominal { name, args } = spec {
        if args.is_empty() && states[idx].params.iter().any(|param| param == name) {
            return Some(name.clone());
        }
    }
    None
}

fn is_symbolic_self(bound: &TypeSpec, param: &str) -> bool {
    matches!(bound, TypeSpec::Nominal { name, args } if args.is_empty() && name == param)
}

fn has_unbound_own(states: &[NodeSolve], idx: usize, spec: &TypeSpec) -> bool {
    match spec {
        TypeSpec::Nominal { name, args } => {
            if args.is_empty() && states[idx].params.iter().any(|param| param == name) {
                if let Some(bound) = states[idx].bindings.get(name) {
                    if is_symbolic_self(bound, name)
                        && states[idx].graph_params.iter().any(|p| p == name)
                    {
                        return false;
                    }
                    return true;
                }
                if states[idx].graph_params.iter().any(|p| p == name) {
                    return false;
                }
                return true;
            }
            args.iter().any(|arg| has_unbound_own(states, idx, arg))
        }
        TypeSpec::List(item) | TypeSpec::Map(item) => has_unbound_own(states, idx, item),
        _ => false,
    }
}

fn substitute_with_node(states: &[NodeSolve], idx: usize, spec: &TypeSpec) -> TypeSpec {
    spec.substitute(&states[idx].bindings)
}

fn unbound_param_name(states: &[NodeSolve], expr: &Expr) -> Option<String> {
    if let Operand::Pattern(spec) = &expr.kind {
        if let Some(name) = own_param(states, expr.idx, spec) {
            if !states[expr.idx].bindings.contains_key(&name) {
                return Some(name);
            }
        }
    }
    None
}

fn normalize(states: &[NodeSolve], expr: Expr) -> Expr {
    if let Operand::Pattern(spec) = &expr.kind {
        if let Some(param) = own_param(states, expr.idx, spec) {
            if let Some(bound) = states[expr.idx].bindings.get(&param).cloned() {
                let prov = if expr.prov.is_some() {
                    expr.prov
                } else if is_symbolic_self(&bound, &param) {
                    None
                } else {
                    Some(Provenance {
                        node_idx: expr.idx,
                        param,
                        existing: bound.clone(),
                    })
                };
                return Expr {
                    idx: expr.idx,
                    kind: Operand::Value(bound),
                    prov,
                };
            }
        }
    }
    expr
}

fn effective_ground(states: &[NodeSolve], expr: &Expr) -> Option<TypeSpec> {
    let value = match &expr.kind {
        Operand::Pattern(spec) => substitute_with_node(states, expr.idx, spec),
        Operand::Value(spec) => spec.clone(),
    };
    if has_unbound_own(states, expr.idx, &value) {
        None
    } else {
        Some(value)
    }
}

fn bind_param(
    states: &mut [NodeSolve],
    node_idx: usize,
    param: &str,
    value: TypeSpec,
    trace: &WireTrace,
) -> bool {
    if value == TypeSpec::Dynamic {
        return false;
    }
    if let Some(existing) = states[node_idx].bindings.get(param).cloned() {
        if existing == value {
            return false;
        }
        // int/float widening: existing int can be widened to float when a
        // float constraint arrives, otherwise keep the existing binding.
        if existing == TypeSpec::Int && value == TypeSpec::Float {
            states[node_idx].bindings.insert(param.to_string(), value);
            return true;
        }
        return false;
    }
    states[node_idx]
        .bindings
        .insert(param.to_string(), value.clone());
    states[node_idx].origins.insert(
        param.to_string(),
        Origin {
            description: trace.description.clone(),
            type_text: format_type(&value),
        },
    );
    true
}

fn child_expr(parent: &Expr, spec: TypeSpec, as_pattern: bool) -> Expr {
    Expr {
        idx: parent.idx,
        kind: if as_pattern {
            Operand::Pattern(spec)
        } else {
            Operand::Value(spec)
        },
        prov: parent.prov.clone(),
    }
}

fn expr_spec(expr: &Expr) -> TypeSpec {
    match &expr.kind {
        Operand::Pattern(spec) | Operand::Value(spec) => spec.clone(),
    }
}

fn unify_exprs(
    states: &mut [NodeSolve],
    left: Expr,
    right: Expr,
    trace: &WireTrace,
    conflicts: &mut Vec<ConflictRecord>,
) -> bool {
    let left = normalize(states, left);
    let right = normalize(states, right);

    let left_param = unbound_param_name(states, &left);
    let right_param = unbound_param_name(states, &right);
    match (left_param, right_param) {
        (Some(left_name), Some(right_name)) => {
            if left.idx == right.idx && left_name == right_name {
                return false;
            }
            // Two distinct unbound type parameters carry no concrete type yet;
            // a later fixed-point pass can connect them once one is bound.
            return false;
        }
        (Some(left_name), None) => {
            let Some(value) = effective_ground(states, &right) else {
                return false;
            };
            if value == TypeSpec::Value || value == TypeSpec::Dynamic {
                return false;
            }
            return bind_param(states, left.idx, &left_name, value, trace);
        }
        (None, Some(right_name)) => {
            let Some(value) = effective_ground(states, &left) else {
                return false;
            };
            if value == TypeSpec::Value || value == TypeSpec::Dynamic {
                return false;
            }
            return bind_param(states, right.idx, &right_name, value, trace);
        }
        (None, None) => {}
    }

    let left_spec = expr_spec(&left);
    let right_spec = expr_spec(&right);
    match (&left.kind, &right.kind) {
        (Operand::Pattern(left_pattern), Operand::Pattern(right_pattern)) => {
            match (left_pattern, right_pattern) {
                (TypeSpec::List(left_item), TypeSpec::List(right_item)) => {
                    let left_child = child_expr(&left, (**left_item).clone(), true);
                    let right_child = child_expr(&right, (**right_item).clone(), true);
                    unify_exprs(states, left_child, right_child, trace, conflicts)
                }
                (TypeSpec::Map(left_item), TypeSpec::Map(right_item)) => {
                    let left_child = child_expr(&left, (**left_item).clone(), true);
                    let right_child = child_expr(&right, (**right_item).clone(), true);
                    unify_exprs(states, left_child, right_child, trace, conflicts)
                }
                (
                    TypeSpec::Nominal {
                        name: left_name,
                        args: left_args,
                    },
                    TypeSpec::Nominal {
                        name: right_name,
                        args: right_args,
                    },
                ) if left_name == right_name && left_args.len() == right_args.len() => {
                    let mut changed = false;
                    for (left_arg, right_arg) in left_args.iter().zip(right_args.iter()) {
                        let left_child = child_expr(&left, left_arg.clone(), true);
                        let right_child = child_expr(&right, right_arg.clone(), true);
                        if unify_exprs(states, left_child, right_child, trace, conflicts) {
                            changed = true;
                        }
                    }
                    changed
                }
                _ => compare_concrete(
                    states,
                    &left,
                    &right,
                    &left_spec,
                    &right_spec,
                    trace,
                    conflicts,
                ),
            }
        }
        (Operand::Value(_), Operand::Value(_)) => compare_concrete(
            states,
            &left,
            &right,
            &left_spec,
            &right_spec,
            trace,
            conflicts,
        ),
        (Operand::Value(left_value), Operand::Pattern(right_pattern)) => {
            match (left_value, right_pattern) {
                (TypeSpec::List(left_item), TypeSpec::List(right_item)) => {
                    let left_child = child_expr(&left, (**left_item).clone(), false);
                    let right_child = child_expr(&right, (**right_item).clone(), true);
                    unify_exprs(states, left_child, right_child, trace, conflicts)
                }
                (TypeSpec::Map(left_item), TypeSpec::Map(right_item)) => {
                    let left_child = child_expr(&left, (**left_item).clone(), false);
                    let right_child = child_expr(&right, (**right_item).clone(), true);
                    unify_exprs(states, left_child, right_child, trace, conflicts)
                }
                (
                    TypeSpec::Nominal {
                        name: left_name,
                        args: left_args,
                    },
                    TypeSpec::Nominal {
                        name: right_name,
                        args: right_args,
                    },
                ) if left_name == right_name && left_args.len() == right_args.len() => {
                    let mut changed = false;
                    for (left_arg, right_arg) in left_args.iter().zip(right_args.iter()) {
                        let left_child = child_expr(&left, left_arg.clone(), false);
                        let right_child = child_expr(&right, right_arg.clone(), true);
                        if unify_exprs(states, left_child, right_child, trace, conflicts) {
                            changed = true;
                        }
                    }
                    changed
                }
                _ => compare_concrete(
                    states,
                    &left,
                    &right,
                    &left_spec,
                    &right_spec,
                    trace,
                    conflicts,
                ),
            }
        }
        (Operand::Pattern(left_pattern), Operand::Value(right_value)) => {
            match (left_pattern, right_value) {
                (TypeSpec::List(left_item), TypeSpec::List(right_item)) => {
                    let left_child = child_expr(&left, (**left_item).clone(), true);
                    let right_child = child_expr(&right, (**right_item).clone(), false);
                    unify_exprs(states, left_child, right_child, trace, conflicts)
                }
                (TypeSpec::Map(left_item), TypeSpec::Map(right_item)) => {
                    let left_child = child_expr(&left, (**left_item).clone(), true);
                    let right_child = child_expr(&right, (**right_item).clone(), false);
                    unify_exprs(states, left_child, right_child, trace, conflicts)
                }
                (
                    TypeSpec::Nominal {
                        name: left_name,
                        args: left_args,
                    },
                    TypeSpec::Nominal {
                        name: right_name,
                        args: right_args,
                    },
                ) if left_name == right_name && left_args.len() == right_args.len() => {
                    let mut changed = false;
                    for (left_arg, right_arg) in left_args.iter().zip(right_args.iter()) {
                        let left_child = child_expr(&left, left_arg.clone(), true);
                        let right_child = child_expr(&right, right_arg.clone(), false);
                        if unify_exprs(states, left_child, right_child, trace, conflicts) {
                            changed = true;
                        }
                    }
                    changed
                }
                _ => compare_concrete(
                    states,
                    &left,
                    &right,
                    &left_spec,
                    &right_spec,
                    trace,
                    conflicts,
                ),
            }
        }
    }
}

fn current_existing(states: &[NodeSolve], prov: &Provenance) -> TypeSpec {
    states[prov.node_idx]
        .bindings
        .get(&prov.param)
        .cloned()
        .unwrap_or_else(|| prov.existing.clone())
}

fn compare_concrete(
    states: &mut [NodeSolve],
    left: &Expr,
    right: &Expr,
    left_spec: &TypeSpec,
    right_spec: &TypeSpec,
    trace: &WireTrace,
    conflicts: &mut Vec<ConflictRecord>,
) -> bool {
    let left_registry = states[left.idx].registry.clone();
    let right_registry = states[right.idx].registry.clone();
    // If a parameter is already bound to int (or an alias of int) and a float
    // constraint arrives, widen the parameter to float (int values widen at the
    // boundary).
    if let Some(prov) = &right.prov {
        let existing = current_existing(states, prov);
        let existing_resolved = resolve_nominal_aliases(&existing, &states[prov.node_idx].registry);
        let left_resolved = resolve_nominal_aliases(left_spec, &left_registry);
        if existing_resolved == TypeSpec::Int && left_resolved == TypeSpec::Float {
            states[prov.node_idx]
                .bindings
                .insert(prov.param.clone(), TypeSpec::Float);
            return true;
        }
    }
    if let Some(prov) = &left.prov {
        let existing = current_existing(states, prov);
        let existing_resolved = resolve_nominal_aliases(&existing, &states[prov.node_idx].registry);
        let right_resolved = resolve_nominal_aliases(right_spec, &right_registry);
        if existing_resolved == TypeSpec::Int && right_resolved == TypeSpec::Float {
            // left actual is int (bound), right expected float: widening is
            // allowed without changing the binding.
            return false;
        }
    }
    if wire_types_compatible_with_registries(left_spec, right_spec, &left_registry, &right_registry)
    {
        return false;
    }
    let (prov, new_type) = if let Some(prov) = &left.prov {
        (prov, right_spec.clone())
    } else if let Some(prov) = &right.prov {
        (prov, left_spec.clone())
    } else {
        return false;
    };
    conflicts.push(ConflictRecord {
        node_idx: prov.node_idx,
        param: prov.param.clone(),
        existing: current_existing(states, prov),
        new_type,
        trace: trace.clone(),
    });
    false
}

struct PinRef {
    node_id: String,
    node_title: String,
    pin_name: String,
    ordinal: usize,
    kind: PinKind,
}

fn parse_concrete_type(
    type_name: &str,
    registry: &NominalRegistry,
    blocking_params: &[String],
) -> Result<Option<TypeSpec>, String> {
    let schema = TypeSystemIndex::shared();
    let mut context = registry.type_context();
    for param in blocking_params {
        context.declare_type_param(param.clone());
    }
    match TypeSpec::parse_in_context(type_name.trim(), schema, &context) {
        Ok(parsed) => {
            if blocking_params
                .iter()
                .any(|param| spec_contains_type_param(&parsed, std::slice::from_ref(param)))
            {
                Ok(None)
            } else {
                Ok(Some(parsed))
            }
        }
        Err(exc) => {
            if blocking_params
                .iter()
                .any(|param| type_string_contains_param_name(type_name, param))
            {
                Ok(None)
            } else {
                Err(exc.message)
            }
        }
    }
}

fn type_nests_resource(spec: &TypeSpec) -> bool {
    match spec {
        TypeSpec::Queue(item) => item.contains_resource(),
        TypeSpec::List(item) | TypeSpec::Map(item) => item.contains_resource(),
        TypeSpec::Nominal { args, .. } => args.iter().any(TypeSpec::contains_resource),
        _ => false,
    }
}

fn coerce_pin_literal_value(
    raw: &saber_wire::CanonicalValue,
    parsed: &TypeSpec,
    registry: &NominalRegistry,
    path: &str,
) -> Result<saber_wire::CanonicalValue, String> {
    registry
        .coerce_value(raw, parsed, path)
        .map_err(|exc| exc.message)
}

fn type_strings_mention_any(type_name: &str, params: &[String]) -> bool {
    params
        .iter()
        .any(|param| type_string_contains_param_name(type_name, param))
}

/// Solve generics for one graph and specialize bound nodes in place.
/// Returns the set of node ids that failed generic validation (so wire type
/// validation can avoid redundant cascade diagnostics for them).
pub(super) fn solve_and_specialize(
    bound_nodes: &mut [BoundNode],
    graph: &SpatialGraph,
    pin_infos: &mut HashMap<String, PinInfo>,
    graph_type_params: &[String],
    catalog_registry: &NominalRegistry,
    diagnostics: &mut Vec<Diagnostic>,
) -> HashSet<String> {
    let mut failed_nodes: HashSet<String> = HashSet::new();
    let node_index: HashMap<String, usize> = bound_nodes
        .iter()
        .enumerate()
        .map(|(index, node)| (node.id.clone(), index))
        .collect();

    let mut states: Vec<NodeSolve> = bound_nodes
        .iter()
        .map(|node| {
            let registry = node
                .definition
                .as_ref()
                .map(|definition| definition.types.clone())
                .unwrap_or_else(|| catalog_registry.clone());
            let params = if node.type_params.is_empty() {
                node.definition
                    .as_ref()
                    .map(|definition| definition.type_params.clone())
                    .unwrap_or_default()
            } else {
                node.type_params.clone()
            };
            let mut input_patterns = BTreeMap::new();
            for binding in &node.data_inputs {
                if let Some(pattern) = parse_type_in_node_context(
                    &binding.type_name,
                    &registry,
                    &params,
                    graph_type_params,
                ) {
                    input_patterns.insert(binding.ordinal, pattern);
                }
            }
            let mut output_patterns = BTreeMap::new();
            for binding in &node.data_outputs {
                if let Some(pattern) = parse_type_in_node_context(
                    &binding.type_name,
                    &registry,
                    &params,
                    graph_type_params,
                ) {
                    output_patterns.insert(binding.ordinal, pattern);
                }
            }
            NodeSolve {
                id: node.id.clone(),
                name: node.name.clone(),
                params,
                graph_params: graph_type_params.to_vec(),
                registry,
                bindings: BTreeMap::new(),
                origins: BTreeMap::new(),
                input_patterns,
                output_patterns,
                failed: false,
            }
        })
        .collect();

    let pin_ref = |pin_id: &str, pin_infos: &HashMap<String, PinInfo>| -> Option<PinRef> {
        let info = pin_infos.get(pin_id)?;
        Some(PinRef {
            node_id: info.node_id.clone(),
            node_title: info.node_title.clone(),
            pin_name: info.pin_name.clone().unwrap_or_else(|| info.pin_id.clone()),
            ordinal: info.ordinal,
            kind: info.kind,
        })
    };

    let mut failures: Vec<Diagnostic> = Vec::new();
    let mut conflicts: Vec<ConflictRecord> = Vec::new();
    let mut dynamic_wired: Vec<bool> = vec![false; states.len()];

    if !states.is_empty() {
        let mut iteration = 0usize;
        loop {
            let mut changed = false;
            for wire in &graph.wires {
                let (Some(source), Some(target)) = (
                    pin_ref(&wire.source_pin_id, pin_infos),
                    pin_ref(&wire.target_pin_id, pin_infos),
                ) else {
                    continue;
                };
                if source.kind != PinKind::Data || target.kind != PinKind::Data {
                    continue;
                }
                let (Some(source_idx), Some(target_idx)) = (
                    node_index.get(&source.node_id).copied(),
                    node_index.get(&target.node_id).copied(),
                ) else {
                    continue;
                };
                let Some(source_pattern) = states[source_idx]
                    .output_patterns
                    .get(&source.ordinal)
                    .cloned()
                else {
                    continue;
                };
                let Some(target_pattern) = states[target_idx]
                    .input_patterns
                    .get(&target.ordinal)
                    .cloned()
                else {
                    continue;
                };
                if source_pattern == TypeSpec::Dynamic || target_pattern == TypeSpec::Dynamic {
                    // Dynamic pins never constrain generic type parameters; the
                    // edge is validated at the runtime boundary once the target
                    // pin is concrete.
                    dynamic_wired[source_idx] = true;
                    dynamic_wired[target_idx] = true;
                    continue;
                }
                let trace = WireTrace {
                    description: format!(
                        "wire '{}' (node '{}' ({}) output '{}' -> node '{}' ({}) input '{}')",
                        wire.id,
                        source.node_id,
                        source.node_title,
                        source.pin_name,
                        target.node_id,
                        target.node_title,
                        target.pin_name
                    ),
                };
                let left = Expr {
                    idx: source_idx,
                    kind: Operand::Pattern(source_pattern),
                    prov: None,
                };
                let right = Expr {
                    idx: target_idx,
                    kind: Operand::Pattern(target_pattern),
                    prov: None,
                };
                if unify_exprs(&mut states, left, right, &trace, &mut conflicts) {
                    changed = true;
                }
            }
            iteration += 1;
            if !changed || iteration >= 256 {
                break;
            }
        }
    }

    // Resolve/finalize each node's bindings, constraints, and diagnostics.
    type Specialization = (BTreeMap<String, TypeSpec>, BTreeMap<String, TypeSpec>);
    let mut specializations: Vec<Option<Specialization>> = vec![None; states.len()];

    // Conflicts first (they mark the involved node failed).
    let mut seen_conflicts: HashSet<String> = HashSet::new();
    for conflict in &conflicts {
        let node_id = states[conflict.node_idx].id.clone();
        let node_name = states[conflict.node_idx].name.clone();
        let key = format!(
            "{}\u{0}{}\u{0}{}\u{0}{}",
            node_id,
            conflict.param,
            format_type(&conflict.existing),
            format_type(&conflict.new_type)
        );
        states[conflict.node_idx].failed = true;
        if !seen_conflicts.insert(key) {
            continue;
        }
        let origin_text = states[conflict.node_idx]
            .origins
            .get(&conflict.param)
            .map(|origin| format!(" from {} (type '{}')", origin.description, origin.type_text))
            .unwrap_or_else(|| {
                format!(
                    " from an earlier constraint (type '{}')",
                    format_type(&conflict.existing)
                )
            });
        let mut diagnostic = Diagnostic::error(
            "generic-conflict",
            format!(
                "conflicting type arguments for '{}' on node '{}' ({}): '{}'{} conflicts with '{}' required by {}",
                conflict.param,
                node_id,
                node_name,
                format_type(&conflict.existing),
                origin_text,
                format_type(&conflict.new_type),
                conflict.trace.description
            ),
        );
        diagnostic.element_id = Some(node_id);
        failures.push(diagnostic);
    }

    for idx in 0..states.len() {
        let state = states[idx].clone();
        let mut failed = state.failed;
        let mut resolved: BTreeMap<String, TypeSpec> = BTreeMap::new();
        let mut used_params: BTreeSet<String> = BTreeSet::new();
        for pattern in state
            .input_patterns
            .values()
            .chain(state.output_patterns.values())
        {
            for param in &state.params {
                if spec_contains_type_param(pattern, std::slice::from_ref(param)) {
                    used_params.insert(param.clone());
                }
            }
        }

        for param in &state.params {
            if !used_params.contains(param) {
                continue;
            }
            let Some(bound) = state.bindings.get(param).cloned() else {
                if graph_type_params.iter().any(|outer| outer == param) {
                    // Symbolic graph-level type parameter inside a generic
                    // graph template; outer monomorphization substitutes it.
                    resolved.insert(
                        param.clone(),
                        TypeSpec::Nominal {
                            name: param.clone(),
                            args: Vec::new(),
                        },
                    );
                    continue;
                }
                failed = true;
                let pins: Vec<String> = state
                    .input_patterns
                    .iter()
                    .filter(|(_, pattern)| {
                        spec_contains_type_param(pattern, std::slice::from_ref(param))
                    })
                    .map(|(ordinal, _)| format!("input#{}", ordinal))
                    .chain(
                        state
                            .output_patterns
                            .iter()
                            .filter(|(_, pattern)| {
                                spec_contains_type_param(pattern, std::slice::from_ref(param))
                            })
                            .map(|(ordinal, _)| format!("output#{}", ordinal)),
                    )
                    .collect();
                let pin_names: Vec<String> = bound_nodes[idx]
                    .data_inputs
                    .iter()
                    .filter(|binding| {
                        state
                            .input_patterns
                            .get(&binding.ordinal)
                            .map(|pattern| {
                                spec_contains_type_param(pattern, std::slice::from_ref(param))
                            })
                            .unwrap_or(false)
                    })
                    .map(|binding| format!("input '{}'", binding.name))
                    .chain(
                        bound_nodes[idx]
                            .data_outputs
                            .iter()
                            .filter(|binding| {
                                state
                                    .output_patterns
                                    .get(&binding.ordinal)
                                    .map(|pattern| {
                                        spec_contains_type_param(
                                            pattern,
                                            std::slice::from_ref(param),
                                        )
                                    })
                                    .unwrap_or(false)
                            })
                            .map(|binding| format!("output '{}'", binding.name)),
                    )
                    .collect();
                let _ = pins;
                let dynamic_hint = if dynamic_wired[idx] {
                    " (dynamic wires do not bind type parameters; connect a concrete-typed wire or annotate the pin with a concrete type)"
                } else {
                    ""
                };
                let mut diagnostic = Diagnostic::error(
                    "generic-unresolved",
                    format!(
                        "unresolved type argument '{}' for node '{}' ({}): pin(s) {} are not constrained to a concrete type by connected wires{}",
                        param,
                        state.id,
                        state.name,
                        if pin_names.is_empty() {
                            "containing the parameter".to_string()
                        } else {
                            pin_names.join(", ")
                        },
                        dynamic_hint
                    ),
                );
                diagnostic.element_id = Some(state.id.clone());
                failures.push(diagnostic);
                continue;
            };
            let final_value = bound.substitute(&state.bindings);
            if has_unbound_own(&states, idx, &final_value) {
                failed = true;
                let mut diagnostic = Diagnostic::error(
                    "generic-unresolved",
                    format!(
                        "unresolved type argument '{}' for node '{}' ({}): resolved type '{}' still contains an unresolved type parameter",
                        param,
                        state.id,
                        state.name,
                        format_type(&final_value)
                    ),
                );
                diagnostic.element_id = Some(state.id.clone());
                failures.push(diagnostic);
                continue;
            }
            if final_value == TypeSpec::Value || final_value == TypeSpec::Dynamic {
                failed = true;
                let label = if final_value == TypeSpec::Dynamic {
                    "dynamic"
                } else {
                    "Value"
                };
                let mut diagnostic = Diagnostic::error(
                    "generic-unresolved",
                    format!(
                        "unresolved type argument '{}' for node '{}' ({}): '{}' is a dynamic boundary and cannot stand in for a concrete type argument",
                        param, state.id, state.name, label
                    ),
                );
                diagnostic.element_id = Some(state.id.clone());
                failures.push(diagnostic);
                continue;
            }
            if final_value.is_resource() || final_value.contains_resource() {
                failed = true;
                let mut diagnostic = Diagnostic::error(
                    "generic-constraint",
                    format!(
                        "type argument '{}' for node '{}' ({}) resolved to resource type '{}'; resource/queue types cannot be used as generic type arguments",
                        param,
                        state.id,
                        state.name,
                        format_type(&final_value)
                    ),
                );
                diagnostic.element_id = Some(state.id.clone());
                failures.push(diagnostic);
                continue;
            }

            // Constraint validation (skip only for symbolic outer graph
            // parameters whose concrete value is supplied at instantiation).
            let symbolic_outer = state.graph_params.iter().any(|outer| {
                if outer == param {
                    matches!(&final_value, TypeSpec::Nominal { name, args } if args.is_empty() && name == outer)
                } else {
                    spec_contains_type_param(&final_value, std::slice::from_ref(outer))
                }
            });
            if !symbolic_outer {
                if let Some(constraints) = bound_nodes[idx]
                    .definition
                    .as_ref()
                    .and_then(|definition| definition.type_constraints.get(param))
                {
                    let final_text = format_type(&final_value);
                    let resolved_value = resolve_nominal_aliases(&final_value, &state.registry);
                    let resolved_text = format_type(&resolved_value);
                    let actual_text = if resolved_text == final_text {
                        final_text
                    } else {
                        format!("{} (resolved to {})", final_text, resolved_text)
                    };
                    let allowed = constraints.iter().any(|constraint| {
                        match parse_type_in_node_context(constraint, &state.registry, &[], &[]) {
                            Some(parsed) => {
                                resolve_nominal_aliases(&parsed, &state.registry) == resolved_value
                            }
                            None => {
                                constraint == &format_type(&final_value)
                                    || constraint == &resolved_text
                            }
                        }
                    });
                    if !allowed {
                        failed = true;
                        let mut diagnostic = Diagnostic::error(
                            "generic-constraint",
                            format!(
                                "type argument '{}' for node '{}' ({}) resolved to '{}', which violates typeConstraints [{}]",
                                param,
                                state.id,
                                state.name,
                                actual_text,
                                constraints.join(", ")
                            ),
                        );
                        diagnostic.element_id = Some(state.id.clone());
                        failures.push(diagnostic);
                    }
                }
            }
            resolved.insert(param.clone(), final_value);
        }

        if failed {
            states[idx].failed = true;
            failed_nodes.insert(state.id.clone());
        } else if !state.params.is_empty() {
            specializations[idx] = Some((resolved, state.bindings.clone()));
        }
    }

    // Apply specializations (cloned per-occurrence definitions/pin types).
    let mut default_failures: Vec<Diagnostic> = Vec::new();
    for idx in 0..bound_nodes.len() {
        let Some((resolved, raw_bindings)) = specializations[idx].take() else {
            continue;
        };
        if states[idx].failed {
            failed_nodes.insert(bound_nodes[idx].id.clone());
            continue;
        }
        let original_params = states[idx].params.clone();
        let original_registry = states[idx].registry.clone();
        let node_id = bound_nodes[idx].id.clone();
        let node_name = bound_nodes[idx].name.clone();

        let mut mapping = resolved.clone();
        // Also carry any unused symbolic binds if present.
        for (param, value) in raw_bindings {
            mapping.entry(param).or_insert(value);
        }

        let mut substituted_definition = bound_nodes[idx].definition.clone();
        if let Some(definition) = substituted_definition.as_mut() {
            let original_definition = definition.clone();
            for (pins_original, pins_new) in [
                (&original_definition.inputs, &mut definition.inputs),
                (&original_definition.outputs, &mut definition.outputs),
            ] {
                for (original_pin, pin) in pins_original.iter().zip(pins_new.iter_mut()) {
                    let new_type = substitute_type_string(
                        &original_pin.type_name,
                        &original_registry,
                        &original_params,
                        graph_type_params,
                        &mapping,
                    );
                    pin.type_name = new_type;
                    let original_was_generic = parse_type_in_node_context(
                        &original_pin.type_name,
                        &original_registry,
                        &original_params,
                        graph_type_params,
                    )
                    .map(|parsed| {
                        original_params.iter().any(|param| {
                            spec_contains_type_param(&parsed, std::slice::from_ref(param))
                        })
                    })
                    .unwrap_or_else(|| {
                        type_strings_mention_any(&original_pin.type_name, &original_params)
                    });
                    match parse_concrete_type(&pin.type_name, &original_registry, graph_type_params)
                    {
                        Ok(Some(parsed)) => {
                            if type_nests_resource(&parsed) {
                                let mut diagnostic = Diagnostic::error(
                                    "generic-constraint",
                                    format!(
                                        "pin '{}' of node '{}' ({}) specialized to '{}', which nests a resource type; resource/queue types cannot be nested in containers or generic arguments",
                                        pin.name, node_id, node_name, pin.type_name
                                    ),
                                );
                                diagnostic.element_id = Some(node_id.clone());
                                default_failures.push(diagnostic);
                                states[idx].failed = true;
                                continue;
                            }
                        }
                        Ok(None) => {}
                        Err(message) if original_was_generic => {
                            let mut diagnostic = Diagnostic::error(
                                "generic-constraint",
                                format!(
                                    "pin '{}' of node '{}' ({}) specialized to invalid type '{}': {}",
                                    pin.name, node_id, node_name, pin.type_name, message
                                ),
                            );
                            diagnostic.element_id = Some(node_id.clone());
                            default_failures.push(diagnostic);
                            states[idx].failed = true;
                            continue;
                        }
                        Err(_) => {}
                    }
                    if original_was_generic {
                        let parsed = parse_concrete_type(
                            &pin.type_name,
                            &original_registry,
                            graph_type_params,
                        )
                        .ok()
                        .flatten();
                        if let Some(parsed) = parsed {
                            if pin.has_default && pin.default.is_some() {
                                let raw = pin
                                    .default
                                    .clone()
                                    .unwrap_or(saber_wire::CanonicalValue::Null);
                                match coerce_pin_literal_value(
                                    &raw,
                                    &parsed,
                                    &original_registry,
                                    &format!("input '{}' default", pin.name),
                                ) {
                                    Ok(value) => pin.default = Some(value),
                                    Err(message) => {
                                        let mut diagnostic = Diagnostic::error(
                                            "data-default-invalid",
                                            format!(
                                                "default for input '{}' of node '{}' ({}) is invalid after generic specialization to '{}': {}",
                                                pin.name, node_id, node_name, pin.type_name, message
                                            ),
                                        );
                                        diagnostic.element_id = Some(node_id.clone());
                                        default_failures.push(diagnostic);
                                        states[idx].failed = true;
                                    }
                                }
                            }
                            if pin.has_mock && pin.mock.is_some() {
                                let raw =
                                    pin.mock.clone().unwrap_or(saber_wire::CanonicalValue::Null);
                                match coerce_pin_literal_value(
                                    &raw,
                                    &parsed,
                                    &original_registry,
                                    &format!("output '{}' mock", pin.name),
                                ) {
                                    Ok(value) => pin.mock = Some(value),
                                    Err(message) => {
                                        let mut diagnostic = Diagnostic::error(
                                            "data-mock-invalid",
                                            format!(
                                                "mock for output '{}' of node '{}' ({}) is invalid after generic specialization to '{}': {}",
                                                pin.name, node_id, node_name, pin.type_name, message
                                            ),
                                        );
                                        diagnostic.element_id = Some(node_id.clone());
                                        default_failures.push(diagnostic);
                                        states[idx].failed = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let (Some(original_error), Some(error_pin)) =
                (&original_definition.error, definition.error.as_mut())
            {
                error_pin.type_name = substitute_type_string(
                    &original_error.type_name,
                    &original_registry,
                    &original_params,
                    graph_type_params,
                    &mapping,
                );
            }
            definition.type_params.clear();
        }

        // Substitute data pin binding type names and update PinInfo.
        let mut substitute_binding = |binding: &mut DataPinBinding| {
            let original = binding.type_name.clone();
            binding.type_name = substitute_type_string(
                &original,
                &original_registry,
                &original_params,
                graph_type_params,
                &mapping,
            );
            if let Some(info) = pin_infos.get_mut(&binding.pin_id) {
                info.data_type = Some(binding.type_name.clone());
            }
        };
        for binding in &mut bound_nodes[idx].data_inputs {
            substitute_binding(binding);
        }
        for binding in &mut bound_nodes[idx].data_outputs {
            substitute_binding(binding);
        }

        let formatted_args: BTreeMap<String, String> = resolved
            .iter()
            .map(|(param, spec)| (param.clone(), format_type(spec)))
            .collect();
        bound_nodes[idx].definition = substituted_definition;
        bound_nodes[idx].type_args = formatted_args;
        if let Some(definition) = &bound_nodes[idx].definition {
            let definition_inputs = definition.inputs.clone();
            for binding in &mut bound_nodes[idx].data_inputs {
                if let Some(pin) = definition_inputs
                    .iter()
                    .find(|pin| pin.name == binding.name)
                {
                    binding.has_default = pin.has_default;
                    binding.default = pin.default.clone();
                }
            }
        }

        // Recursively specialize generic graph node child subgraphs.
        if bound_nodes[idx]
            .definition
            .as_ref()
            .map(|definition| definition.is_graph())
            .unwrap_or(false)
        {
            if let Some(subgraph) = bound_nodes[idx].subgraph.clone() {
                if !original_params.is_empty() && !resolved.is_empty() {
                    let specialized = specialize_bound_graph(
                        &subgraph,
                        &resolved,
                        &original_registry,
                        &node_id,
                        &node_name,
                        graph_type_params,
                        &mut default_failures,
                    );
                    bound_nodes[idx].subgraph = Some(specialized);
                }
            }
        }

        if states[idx].failed {
            failed_nodes.insert(bound_nodes[idx].id.clone());
        }
    }

    for diagnostic in failures.into_iter().chain(default_failures) {
        diagnostics.push(diagnostic);
    }
    failed_nodes
}

fn substitute_type_string(
    type_name: &str,
    registry: &NominalRegistry,
    original_params: &[String],
    graph_type_params: &[String],
    mapping: &BTreeMap<String, TypeSpec>,
) -> String {
    let schema = TypeSystemIndex::shared();
    let mut context = registry.type_context();
    for param in original_params.iter().chain(graph_type_params.iter()) {
        context.declare_type_param(param.clone());
    }
    // Mapping keys may include parameters from another declaration frame.
    for key in mapping.keys() {
        context.declare_type_param(key.clone());
    }
    let trimmed = type_name.trim();
    let Ok(parsed) = TypeSpec::parse_in_context(trimmed, schema, &context) else {
        return type_name.to_string();
    };
    format_type(&parsed.substitute(mapping))
}

#[allow(clippy::too_many_arguments)]
fn validate_specialized_pin(
    pin: &mut PinSpec,
    old_type: &str,
    side: &str,
    node_id: &str,
    node_name: &str,
    registry: &NominalRegistry,
    changed_params: &[String],
    blocking_params: &[String],
    diagnostics: &mut Vec<Diagnostic>,
) {
    let changed = old_type != pin.type_name || type_strings_mention_any(old_type, changed_params);
    if !changed {
        return;
    }
    match parse_concrete_type(&pin.type_name, registry, blocking_params) {
        Ok(Some(parsed)) => {
            if type_nests_resource(&parsed) {
                let mut diagnostic = Diagnostic::error(
                    "generic-constraint",
                    format!(
                        "{} pin '{}' of node '{}' ({}) specialized to '{}', which nests a resource type; resource/queue types cannot be nested in containers or generic arguments",
                        side, pin.name, node_id, node_name, pin.type_name
                    ),
                );
                diagnostic.element_id = Some(node_id.to_string());
                diagnostics.push(diagnostic);
                return;
            }
            if pin.has_default && pin.default.is_some() {
                let raw = pin
                    .default
                    .clone()
                    .unwrap_or(saber_wire::CanonicalValue::Null);
                match coerce_pin_literal_value(
                    &raw,
                    &parsed,
                    registry,
                    &format!("input '{}' default", pin.name),
                ) {
                    Ok(value) => pin.default = Some(value),
                    Err(message) => {
                        let mut diagnostic = Diagnostic::error(
                            "data-default-invalid",
                            format!(
                                "default for input '{}' of node '{}' ({}) is invalid after generic specialization to '{}': {}",
                                pin.name, node_id, node_name, pin.type_name, message
                            ),
                        );
                        diagnostic.element_id = Some(node_id.to_string());
                        diagnostics.push(diagnostic);
                    }
                }
            }
            if pin.has_mock && pin.mock.is_some() {
                let raw = pin.mock.clone().unwrap_or(saber_wire::CanonicalValue::Null);
                match coerce_pin_literal_value(
                    &raw,
                    &parsed,
                    registry,
                    &format!("output '{}' mock", pin.name),
                ) {
                    Ok(value) => pin.mock = Some(value),
                    Err(message) => {
                        let mut diagnostic = Diagnostic::error(
                            "data-mock-invalid",
                            format!(
                                "mock for output '{}' of node '{}' ({}) is invalid after generic specialization to '{}': {}",
                                pin.name, node_id, node_name, pin.type_name, message
                            ),
                        );
                        diagnostic.element_id = Some(node_id.to_string());
                        diagnostics.push(diagnostic);
                    }
                }
            }
        }
        Ok(None) => {}
        Err(message) => {
            let mut diagnostic = Diagnostic::error(
                "generic-constraint",
                format!(
                    "{} pin '{}' of node '{}' ({}) specialized to invalid type '{}': {}",
                    side, pin.name, node_id, node_name, pin.type_name, message
                ),
            );
            diagnostic.element_id = Some(node_id.to_string());
            diagnostics.push(diagnostic);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_specialized_node(
    node: &BoundNode,
    node_registry: &NominalRegistry,
    old_type_args: &BTreeMap<String, String>,
    mapping: &BTreeMap<String, TypeSpec>,
    changed_params: &[String],
    blocking_params: &[String],
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(definition) = node.definition.as_ref() else {
        return;
    };
    for (param, constraints) in &definition.type_constraints {
        let (candidate, should_check) = if let Some(new_value) = node.type_args.get(param) {
            let old_value = old_type_args.get(param).cloned().unwrap_or_default();
            let changed =
                old_value != *new_value || type_strings_mention_any(&old_value, changed_params);
            (new_value.clone(), changed)
        } else if mapping.contains_key(param) {
            let mapped = format_type(&mapping[param]);
            (mapped, true)
        } else {
            continue;
        };
        if !should_check {
            continue;
        }
        let actual = match parse_concrete_type(&candidate, node_registry, blocking_params) {
            Ok(Some(actual)) => actual,
            Ok(None) => continue,
            Err(message) => {
                let mut diagnostic = Diagnostic::error(
                    "generic-constraint",
                    format!(
                        "type argument '{}' for node '{}' ({}) specialized to invalid type '{}': {}",
                        param, node.id, node.name, candidate, message
                    ),
                );
                diagnostic.element_id = Some(node.id.clone());
                diagnostics.push(diagnostic);
                continue;
            }
        };
        let resolved_actual = resolve_nominal_aliases(&actual, node_registry);
        let allowed = constraints.iter().any(|constraint| {
            match parse_type_in_node_context(constraint, node_registry, &[], &[]) {
                Some(parsed) => resolve_nominal_aliases(&parsed, node_registry) == resolved_actual,
                None => {
                    constraint == &format_type(&actual)
                        || constraint == &format_type(&resolved_actual)
                }
            }
        });
        if !allowed {
            let mut diagnostic = Diagnostic::error(
                "generic-constraint",
                format!(
                    "type argument '{}' for node '{}' ({}) resolved to '{}', which violates typeConstraints [{}]",
                    param,
                    node.id,
                    node.name,
                    format_type(&actual),
                    constraints.join(", ")
                ),
            );
            diagnostic.element_id = Some(node.id.clone());
            diagnostics.push(diagnostic);
        }
    }
}

fn specialize_bound_graph(
    graph: &BoundGraph,
    mapping: &BTreeMap<String, TypeSpec>,
    registry: &NominalRegistry,
    owner_id: &str,
    owner_name: &str,
    outer_graph_params: &[String],
    diagnostics: &mut Vec<Diagnostic>,
) -> Arc<BoundGraph> {
    let mut cloned = graph.clone();
    let mapping_keys: Vec<String> = mapping.keys().cloned().collect();

    for node in &mut cloned.nodes {
        let node_registry = node
            .definition
            .as_ref()
            .map(|definition| definition.types.clone())
            .unwrap_or_else(|| registry.clone());
        let original_params = node.type_params.clone();
        let old_data_input_types: Vec<String> = node
            .data_inputs
            .iter()
            .map(|binding| binding.type_name.clone())
            .collect();
        let old_data_output_types: Vec<String> = node
            .data_outputs
            .iter()
            .map(|binding| binding.type_name.clone())
            .collect();
        let old_def_input_types: Vec<String> = node
            .definition
            .as_ref()
            .map(|definition| {
                definition
                    .inputs
                    .iter()
                    .map(|pin| pin.type_name.clone())
                    .collect()
            })
            .unwrap_or_default();
        let old_def_output_types: Vec<String> = node
            .definition
            .as_ref()
            .map(|definition| {
                definition
                    .outputs
                    .iter()
                    .map(|pin| pin.type_name.clone())
                    .collect()
            })
            .unwrap_or_default();
        let old_type_args: BTreeMap<String, String> = node.type_args.clone();

        let substitution_params: Vec<String> = mapping_keys
            .iter()
            .cloned()
            .chain(outer_graph_params.iter().cloned())
            .collect();
        for binding in node
            .data_inputs
            .iter_mut()
            .chain(node.data_outputs.iter_mut())
        {
            binding.type_name = substitute_type_string(
                &binding.type_name,
                &node_registry,
                &original_params,
                &substitution_params,
                mapping,
            );
        }
        if let Some(definition) = node.definition.as_mut() {
            let def_params = definition.type_params.clone();
            for pin in definition
                .inputs
                .iter_mut()
                .chain(definition.outputs.iter_mut())
            {
                pin.type_name = substitute_type_string(
                    &pin.type_name,
                    &node_registry,
                    &def_params,
                    &substitution_params,
                    mapping,
                );
            }
            if let Some(error) = definition.error.as_mut() {
                error.type_name = substitute_type_string(
                    &error.type_name,
                    &node_registry,
                    &def_params,
                    &substitution_params,
                    mapping,
                );
            }
            definition
                .type_params
                .retain(|param| !mapping.contains_key(param));
        }
        node.type_params
            .retain(|param| !mapping.contains_key(param));
        for value in node.type_args.values_mut() {
            *value = substitute_type_string(
                value,
                &node_registry,
                &mapping_keys,
                &substitution_params,
                mapping,
            );
        }

        let mut changed_params: Vec<String> = mapping_keys.clone();
        changed_params.extend(outer_graph_params.iter().cloned());
        let mut blocking_params: Vec<String> = node.type_params.clone();
        if let Some(definition) = node.definition.as_ref() {
            for param in &definition.type_params {
                if !blocking_params.contains(param) {
                    blocking_params.push(param.clone());
                }
            }
        }
        for param in outer_graph_params {
            if !blocking_params.contains(param) {
                blocking_params.push(param.clone());
            }
        }

        if let Some(definition) = node.definition.as_mut() {
            for (pin, old_type) in definition.inputs.iter_mut().zip(old_def_input_types.iter()) {
                validate_specialized_pin(
                    pin,
                    old_type,
                    "input",
                    &node.id,
                    &node.name,
                    &node_registry,
                    &changed_params,
                    &blocking_params,
                    diagnostics,
                );
            }
            for (pin, old_type) in definition
                .outputs
                .iter_mut()
                .zip(old_def_output_types.iter())
            {
                validate_specialized_pin(
                    pin,
                    old_type,
                    "output",
                    &node.id,
                    &node.name,
                    &node_registry,
                    &changed_params,
                    &blocking_params,
                    diagnostics,
                );
            }
            if let Some(error) = definition.error.as_mut() {
                let old_error = error.type_name.clone();
                let _ = old_error;
                if let Ok(Some(parsed)) =
                    parse_concrete_type(&error.type_name, &node_registry, &blocking_params)
                {
                    if type_nests_resource(&parsed) {
                        let mut diagnostic = Diagnostic::error(
                            "generic-constraint",
                            format!(
                                "error pin '{}' of node '{}' ({}) specialized to '{}', which nests a resource type",
                                error.name, node.id, node.name, error.type_name
                            ),
                        );
                        diagnostic.element_id = Some(node.id.clone());
                        diagnostics.push(diagnostic);
                    }
                }
            }
        }
        validate_specialized_node(
            node,
            &node_registry,
            &old_type_args,
            mapping,
            &changed_params,
            &blocking_params,
            diagnostics,
        );
        for (binding, old_type) in node.data_inputs.iter_mut().zip(old_data_input_types.iter()) {
            if let Some(definition) = node.definition.as_ref() {
                if let Some(pin) = definition
                    .inputs
                    .iter()
                    .find(|pin| pin.name == binding.name)
                {
                    binding.has_default = pin.has_default;
                    binding.default = pin.default.clone();
                }
            }
            let changed = old_type != &binding.type_name
                || type_strings_mention_any(old_type, &changed_params);
            if changed {
                if let Ok(Some(parsed)) =
                    parse_concrete_type(&binding.type_name, &node_registry, &blocking_params)
                {
                    if type_nests_resource(&parsed) {
                        let mut diagnostic = Diagnostic::error(
                            "generic-constraint",
                            format!(
                                "data input '{}' of node '{}' ({}) specialized to '{}', which nests a resource type",
                                binding.name, node.id, node.name, binding.type_name
                            ),
                        );
                        diagnostic.element_id = Some(node.id.clone());
                        diagnostics.push(diagnostic);
                    }
                }
            }
        }
        for (binding, old_type) in node.data_outputs.iter().zip(old_data_output_types.iter()) {
            let changed = old_type != &binding.type_name
                || type_strings_mention_any(old_type, &changed_params);
            if changed {
                if let Ok(Some(parsed)) =
                    parse_concrete_type(&binding.type_name, &node_registry, &blocking_params)
                {
                    if type_nests_resource(&parsed) {
                        let mut diagnostic = Diagnostic::error(
                            "generic-constraint",
                            format!(
                                "data output '{}' of node '{}' ({}) specialized to '{}', which nests a resource type",
                                binding.name, node.id, node.name, binding.type_name
                            ),
                        );
                        diagnostic.element_id = Some(node.id.clone());
                        diagnostics.push(diagnostic);
                    }
                }
            }
        }

        if let Some(subgraph) = node.subgraph.clone() {
            node.subgraph = Some(specialize_bound_graph(
                &subgraph,
                mapping,
                &node_registry,
                &node.id,
                &node.name,
                outer_graph_params,
                diagnostics,
            ));
        }
    }
    for wire in &mut cloned.wires {
        if let Some(data_type) = wire.data_type.as_mut() {
            *data_type = substitute_type_string(data_type, registry, &[], &mapping_keys, mapping);
        }
    }

    // If we specialized with concrete arguments, verify no key parameter remains
    // on the inner graph's start/return boundary.
    let concrete_mapping: BTreeSet<String> = mapping
        .iter()
        .filter(|(param, value)| {
            !matches!(value, TypeSpec::Nominal { name, args } if args.is_empty() && name == *param)
        })
        .map(|(param, _)| param.clone())
        .collect();
    if !concrete_mapping.is_empty() {
        let check = |node: &BoundNode,
                     type_name: &str,
                     context: &str,
                     diagnostics: &mut Vec<Diagnostic>| {
            let parsed =
                parse_type_in_node_context(type_name, registry, &mapping_keys, outer_graph_params);
            let leftover = parsed
                .as_ref()
                .map(|spec| {
                    concrete_mapping
                        .iter()
                        .any(|param| spec_contains_type_param(spec, std::slice::from_ref(param)))
                })
                .unwrap_or_else(|| {
                    concrete_mapping
                        .iter()
                        .any(|param| type_string_contains_param_name(type_name, param))
                });
            if leftover {
                let mut diagnostic = Diagnostic::error(
                    "generic-graph-inner",
                    format!(
                        "graph node '{}' ({}) inner graph pin '{}' still uses unresolved type parameter during specialization of '{}'",
                        owner_id,
                        owner_name,
                        context,
                        type_name
                    ),
                );
                diagnostic.element_id = Some(node.id.clone());
                diagnostics.push(diagnostic);
            }
        };
        for node in &cloned.nodes {
            if node.is_start {
                for binding in &node.data_outputs {
                    check(
                        node,
                        &binding.type_name,
                        &format!("input '{}'", binding.name),
                        diagnostics,
                    );
                }
            }
            if node.is_return() {
                for binding in &node.data_inputs {
                    check(
                        node,
                        &binding.type_name,
                        &format!("output '{}'", binding.name),
                        diagnostics,
                    );
                }
            }
        }
    }
    Arc::new(cloned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bind::bind_graph_with_type_params;
    use crate::catalog::{ExecSpec, NodeKind, NodeSpec, PinSpec};
    use crate::extract::SpatialGraph;
    use serde_json::json;
    use std::path::PathBuf;

    fn parse_spatial(value: serde_json::Value) -> SpatialGraph {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn generic_graph_template_binds_symbolic_type_parameter() {
        let spec = NodeSpec {
            name: "id".to_string(),
            display_name: None,
            function_name: "id".to_string(),
            language: Some("python".to_string()),
            language_version: Some("3.14".to_string()),
            script: Some(PathBuf::from("id.py")),
            exec: ExecSpec {
                inputs: 0,
                outputs: 0,
            },
            inputs: vec![PinSpec::new("x", "T")],
            outputs: vec![PinSpec::new("y", "T")],
            error: None,
            kind: NodeKind::Script,
            graph: None,
            files: Vec::new(),
            catalog_dir: None,
            abstract_node: false,
            comment: None,
            intrinsic: None,
            type_params: vec!["T".to_string()],
            effects: Vec::new(),
            exec_in_names: Vec::new(),
            exec_out_names: Vec::new(),
            type_constraints: Default::default(),
            types: NominalRegistry::new(),
        };
        let mut catalog = IndexMap::new();
        catalog.insert("id".to_string(), spec.clone());
        let spatial = parse_spatial(json!({
            "nodes": [
                {
                    "id": "start", "title": "start",
                    "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
                    "direction": "left-to-right", "direction_arrow_id": "dir",
                    "pins": [
                        {"id": "s-exec", "node_id": "start", "kind": "exec", "side": "output",
                         "center": {"x": 0.0, "y": 0.0}, "label": null, "label_id": null},
                        {"id": "s-x", "node_id": "start", "kind": "data", "side": "output",
                         "center": {"x": 0.0, "y": 0.0}, "label": "x", "label_id": null}
                    ],
                    "config": null
                },
                {
                    "id": "id1", "title": "id",
                    "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
                    "direction": "left-to-right", "direction_arrow_id": "dir",
                    "pins": [
                        {"id": "i-x", "node_id": "id1", "kind": "data", "side": "input",
                         "center": {"x": 0.0, "y": 0.0}, "label": "x", "label_id": null},
                        {"id": "i-y", "node_id": "id1", "kind": "data", "side": "output",
                         "center": {"x": 0.0, "y": 0.0}, "label": "y", "label_id": null}
                    ],
                    "config": null
                },
                {
                    "id": "ret", "title": "return",
                    "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
                    "direction": "left-to-right", "direction_arrow_id": "dir",
                    "pins": [
                        {"id": "r-exec", "node_id": "ret", "kind": "exec", "side": "input",
                         "center": {"x": 0.0, "y": 0.0}, "label": null, "label_id": null},
                        {"id": "r-y", "node_id": "ret", "kind": "data", "side": "input",
                         "center": {"x": 0.0, "y": 0.0}, "label": "y", "label_id": null}
                    ],
                    "config": null
                }
            ],
            "wires": [
                {"id": "w-ex", "source_pin_id": "s-exec", "target_pin_id": "r-exec"},
                {"id": "w-in", "source_pin_id": "s-x", "target_pin_id": "i-x"},
                {"id": "w-out", "source_pin_id": "i-y", "target_pin_id": "r-y"}
            ]
        }));
        let signature = crate::bind::GraphSignature {
            inputs: vec![PinSpec::new("x", "T")],
            outputs: vec![PinSpec::new("y", "T")],
        };
        let result = bind_graph_with_type_params(
            &spatial,
            &catalog,
            Some(signature),
            None,
            None,
            None,
            None,
            false,
            None,
            &["T".to_string()],
        );
        assert!(result.ok(), "{:?}", result.diagnostics);
        let graph = result.graph.unwrap();
        let id = graph.nodes.iter().find(|node| node.id == "id1").unwrap();
        assert_eq!(id.type_args.get("T").map(String::as_str), Some("T"));
        let definition = id.definition.as_ref().unwrap();
        assert!(definition.type_params.is_empty());
        assert_eq!(definition.inputs[0].type_name, "T");
        assert_eq!(definition.outputs[0].type_name, "T");
        let start = graph.start_node().unwrap();
        assert_eq!(start.data_outputs[0].type_name, "T");
        assert_eq!(graph.return_nodes()[0].data_inputs[0].type_name, "T");
    }

    #[test]
    fn generic_graph_specialization_revalidates_constraints_defaults_and_mocks() {
        let mut input = PinSpec::new("x", "U");
        input.has_default = true;
        input.default = Some(saber_wire::CanonicalValue::String("bad".to_string()));
        let mut output = PinSpec::new("y", "U");
        output.has_mock = true;
        output.mock = Some(saber_wire::CanonicalValue::String("bad".to_string()));
        let widget = NodeSpec {
            name: "widget".to_string(),
            display_name: None,
            function_name: "widget".to_string(),
            language: Some("python".to_string()),
            language_version: Some("3.14".to_string()),
            script: Some(PathBuf::from("widget.py")),
            exec: ExecSpec {
                inputs: 0,
                outputs: 0,
            },
            inputs: vec![input],
            outputs: vec![output],
            error: None,
            kind: NodeKind::Script,
            graph: None,
            files: Vec::new(),
            catalog_dir: None,
            abstract_node: true,
            comment: None,
            intrinsic: None,
            type_params: vec!["U".to_string()],
            effects: Vec::new(),
            exec_in_names: Vec::new(),
            exec_out_names: Vec::new(),
            type_constraints: BTreeMap::from([("U".to_string(), vec!["int".to_string()])]),
            types: NominalRegistry::new(),
        };
        let mut inner_catalog = IndexMap::new();
        inner_catalog.insert("widget".to_string(), widget);

        let inner_spatial = parse_spatial(json!({
            "nodes": [
                {
                    "id": "start", "title": "start",
                    "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
                    "direction": "left-to-right", "direction_arrow_id": "dir",
                    "pins": [
                        {"id": "s-exec", "node_id": "start", "kind": "exec", "side": "output",
                         "center": {"x": 0.0, "y": 0.0}, "label": null, "label_id": null},
                        {"id": "s-x", "node_id": "start", "kind": "data", "side": "output",
                         "center": {"x": 0.0, "y": 0.0}, "label": "x", "label_id": null}
                    ],
                    "config": null
                },
                {
                    "id": "w", "title": "widget",
                    "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
                    "direction": "left-to-right", "direction_arrow_id": "dir",
                    "pins": [
                        {"id": "w-x", "node_id": "w", "kind": "data", "side": "input",
                         "center": {"x": 0.0, "y": 0.0}, "label": "x", "label_id": null},
                        {"id": "w-y", "node_id": "w", "kind": "data", "side": "output",
                         "center": {"x": 0.0, "y": 0.0}, "label": "y", "label_id": null}
                    ],
                    "config": null
                },
                {
                    "id": "ret", "title": "return",
                    "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
                    "direction": "left-to-right", "direction_arrow_id": "dir",
                    "pins": [
                        {"id": "r-exec", "node_id": "ret", "kind": "exec", "side": "input",
                         "center": {"x": 0.0, "y": 0.0}, "label": null, "label_id": null},
                        {"id": "r-y", "node_id": "ret", "kind": "data", "side": "input",
                         "center": {"x": 0.0, "y": 0.0}, "label": "y", "label_id": null}
                    ],
                    "config": null
                }
            ],
            "wires": [
                {"id": "w-ex", "source_pin_id": "s-exec", "target_pin_id": "r-exec"},
                {"id": "w-in", "source_pin_id": "s-x", "target_pin_id": "w-x"},
                {"id": "w-out", "source_pin_id": "w-y", "target_pin_id": "r-y"}
            ]
        }));
        let signature = crate::bind::GraphSignature {
            inputs: vec![PinSpec::new("x", "T")],
            outputs: vec![PinSpec::new("y", "T")],
        };
        let inner = bind_graph_with_type_params(
            &inner_spatial,
            &inner_catalog,
            Some(signature),
            None,
            None,
            None,
            None,
            false,
            None,
            &["T".to_string()],
        );
        assert!(inner.ok(), "{:?}", inner.diagnostics);
        let template = Arc::new(inner.graph.unwrap());

        let graph_spec = NodeSpec {
            name: "templated".to_string(),
            display_name: None,
            function_name: "templated".to_string(),
            language: None,
            language_version: None,
            script: None,
            exec: ExecSpec {
                inputs: 0,
                outputs: 0,
            },
            inputs: vec![PinSpec::new("x", "T")],
            outputs: vec![PinSpec::new("y", "T")],
            error: None,
            kind: NodeKind::Graph,
            graph: Some(PathBuf::from("inner.excalidraw")),
            files: Vec::new(),
            catalog_dir: None,
            abstract_node: false,
            comment: None,
            intrinsic: None,
            type_params: vec!["T".to_string()],
            effects: Vec::new(),
            exec_in_names: Vec::new(),
            exec_out_names: Vec::new(),
            type_constraints: BTreeMap::new(),
            types: NominalRegistry::new(),
        };
        let mut outer_catalog = IndexMap::new();
        outer_catalog.insert("templated".to_string(), graph_spec);
        let outer_spatial = parse_spatial(json!({
            "nodes": [
                {
                    "id": "start", "title": "start",
                    "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
                    "direction": "left-to-right", "direction_arrow_id": "dir",
                    "pins": [
                        {"id": "s-exec", "node_id": "start", "kind": "exec", "side": "output",
                         "center": {"x": 0.0, "y": 0.0}, "label": null, "label_id": null},
                        {"id": "s-x", "node_id": "start", "kind": "data", "side": "output",
                         "center": {"x": 0.0, "y": 0.0}, "label": "x: bool", "label_id": null}
                    ],
                    "config": null
                },
                {
                    "id": "g", "title": "templated",
                    "rect": {"x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0},
                    "direction": "left-to-right", "direction_arrow_id": "dir",
                    "pins": [
                        {"id": "g-x", "node_id": "g", "kind": "data", "side": "input",
                         "center": {"x": 0.0, "y": 0.0}, "label": "x", "label_id": null},
                        {"id": "g-y", "node_id": "g", "kind": "data", "side": "output",
                         "center": {"x": 0.0, "y": 0.0}, "label": "y", "label_id": null}
                    ],
                    "config": null
                }
            ],
            "wires": [
                {"id": "w-x", "source_pin_id": "s-x", "target_pin_id": "g-x"}
            ]
        }));
        let mut subgraphs = HashMap::new();
        subgraphs.insert("g".to_string(), template);
        let result = crate::bind::bind_graph(
            &outer_spatial,
            &outer_catalog,
            None,
            Some(&subgraphs),
            None,
            None,
            None,
            false,
            None,
        );
        assert!(!result.ok());
        let codes: BTreeSet<&str> = result
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect();
        assert!(
            codes.contains("generic-constraint"),
            "{:?}",
            result.diagnostics
        );
        assert!(
            codes.contains("data-default-invalid"),
            "{:?}",
            result.diagnostics
        );
        assert!(
            codes.contains("data-mock-invalid"),
            "{:?}",
            result.diagnostics
        );
    }
}
