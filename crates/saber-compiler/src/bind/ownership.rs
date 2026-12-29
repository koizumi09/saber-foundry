//! Value-class ownership verification over a bound graph.
//!
//! This pass implements the statically checkable subset of Frozen Semantics
//! section 1.4 ("Value classes" and the ownership rules on wires). It is
//! deliberately conservative: when a pin's effective class cannot be resolved
//! (for example an unresolved generic type parameter or an unknown type), the
//! ownership checks are skipped instead of guessing.
//!
//! Enforced rules:
//! - Effective value-class resolution per data pin (explicit `valueClass`
//!   metadata, else the resolved type through the owning catalog's nominal
//!   registry).
//! - Fan-out: `affine`/`linear` source outputs cannot feed more than one wire.
//! - Fork capture and join transfer: a `linear`/`affine` value may not be
//!   produced outside a parallel `fork` branch and consumed inside it, nor be
//!   produced in one branch and consumed in a sibling branch or after the
//!   matching `join`. Values produced and consumed within the same branch are
//!   allowed. Sequential `sequence` branches are not parallel and do not push
//!   a fork region.
//! - Graph variables: only canonical data or shared `queue<T>` resource
//!   handles may be stored; `affine`/`linear` types and retired/non-shared
//!   resource types are rejected.
//! - Loops/back-edges: a `linear`/`affine` value may not cross a loop
//!   back-edge (produced in one iteration and consumed in a later one), enter
//!   a loop from outside, or escape a loop body. Values produced and consumed
//!   within the same loop iteration are allowed.
//! - Return: `linear`/`affine` values cannot flow to a `return` data input
//!   (graph output).
//!
//! Deferred/not enforced here:
//! - Runtime cleanup/destructors for unused `affine` values (drop cleanup is a
//!   runtime concern; unused affine values are not statically rejected).
//! - Full fixed-point must-consume-on-every-path checking for `linear` values
//!   (an unused linear output with zero wires is not rejected by this slice),
//!   and linear protocol/typestate checks beyond explicit pin metadata rules.
//! - Cancellation-as-consumption is accepted (a `linear` value inside a fork
//!   branch that is cancelled by a `return` is not rejected for being
//!   unconsumed on that exit).
//! - Precise region matching across irreducible CFGs: loop iterations are
//!   ordered by DFS preorder within a strongly connected component, and fork
//!   contexts are tracked as a stack of `(fork node, branch port)` frames.
//!   Re-entering the same fork node along a cycle collapses the duplicate
//!   frame rather than exploring unbounded nested instances.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use saber_schema::TypeSystemIndex;
use saber_wire::{NominalRegistry, TypeSpec, ValueClass};

use super::{BoundNode, BoundWire, DataPinBinding};
use crate::catalog::spec_contains_type_param;
use crate::extract::PinKind;
use crate::variables::GraphVariable;
use crate::Diagnostic;

type ForkFrame = (String, usize);
type ForkContext = Vec<ForkFrame>;

fn ownership_error(
    diagnostics: &mut Vec<Diagnostic>,
    code: &str,
    message: String,
    element_id: Option<&str>,
) {
    let mut diagnostic = Diagnostic::error(code, message);
    diagnostic.element_id = element_id.map(str::to_string);
    diagnostics.push(diagnostic);
}

fn parse_explicit_class(binding: &DataPinBinding) -> Option<ValueClass> {
    binding
        .value_class
        .as_deref()
        .map(str::trim)
        .and_then(ValueClass::parse)
}

/// Resolve a type string to a value class using the shared schema and a
/// nominal registry. Returns `None` for unresolved type parameters or types
/// that cannot be parsed in the supplied context.
fn resolve_type_class(
    type_name: &str,
    registry: &NominalRegistry,
    type_params: &[String],
) -> Option<ValueClass> {
    let schema = TypeSystemIndex::shared();
    let trimmed = type_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let context = registry.type_context_with_params(type_params.iter().cloned());
    let parsed = TypeSpec::parse_in_context(trimmed, schema, &context).ok()?;
    if spec_contains_type_param(&parsed, type_params) {
        // Generic/type-parameter pins without explicit metadata remain
        // class-agnostic until a concrete use is resolved.
        return None;
    }
    Some(registry.value_class(&parsed, schema))
}

/// Effective value class for one bound data pin.
fn binding_class(node: &BoundNode, binding: &DataPinBinding) -> Option<ValueClass> {
    if let Some(class) = parse_explicit_class(binding) {
        return Some(class);
    }
    let empty = NominalRegistry::new();
    let registry = node
        .definition
        .as_ref()
        .map(|definition| &definition.types)
        .unwrap_or(&empty);
    resolve_type_class(&binding.type_name, registry, &node.type_params)
}

fn combine_wire_class(
    source: Option<ValueClass>,
    target: Option<ValueClass>,
) -> Option<ValueClass> {
    // Prefer an ownership-restricting endpoint if the two endpoints disagree;
    // valid catalogs make them identical.
    for candidate in [ValueClass::Linear, ValueClass::Affine] {
        if source == Some(candidate) || target == Some(candidate) {
            return Some(candidate);
        }
    }
    source.or(target)
}

fn consumption_rule(class: ValueClass) -> &'static str {
    match class {
        ValueClass::Linear => "linear values must be consumed exactly once",
        ValueClass::Affine => "affine values may be consumed at most once and cannot be copied",
        ValueClass::Shared => "shared values may be cloned",
        ValueClass::Immutable => "immutable values may be shared",
        ValueClass::Copy => "copy values may be duplicated",
    }
}

fn node_has_exec_pins(node: &BoundNode) -> bool {
    !node.exec_inputs.is_empty() || !node.exec_outputs.is_empty()
}

fn data_output_binding(node: &BoundNode, port: usize) -> Option<&DataPinBinding> {
    node.data_outputs
        .iter()
        .find(|binding| binding.ordinal == port)
}

fn data_input_binding(node: &BoundNode, port: usize) -> Option<&DataPinBinding> {
    node.data_inputs
        .iter()
        .find(|binding| binding.ordinal == port)
}

fn validate_variables(variables: &[GraphVariable], diagnostics: &mut Vec<Diagnostic>) {
    let schema = TypeSystemIndex::shared();
    let registry = NominalRegistry::new();
    let context = registry.type_context();
    for variable in variables {
        let trimmed = variable.r#type.trim();
        let Ok(parsed) = TypeSpec::parse_in_context(trimmed, schema, &context) else {
            continue;
        };
        let class = registry.value_class(&parsed, schema);
        let is_resource = parsed.is_resource() || parsed.contains_resource();
        let disallowed = matches!(class, ValueClass::Linear | ValueClass::Affine)
            || (is_resource && class != ValueClass::Shared);
        if !disallowed {
            continue;
        }
        ownership_error(
            diagnostics,
            "ownership-variable",
            format!(
                "graph variable '{}' has type '{}' (value class '{}'); only canonical data or shared resource handles (for example 'queue') may be stored in graph variables",
                variable.name,
                variable.r#type,
                class.as_str()
            ),
            None,
        );
    }
}

struct LoopStructure {
    id_to_index: HashMap<String, usize>,
    component_of: Vec<usize>,
    cyclic: Vec<bool>,
    preorder: Vec<usize>,
}

/// Pure/on-demand nodes execute in the loop scope of the nodes that consume
/// their outputs. Propagate loop positions backwards through data wires from
/// consumers to pure producers, mirroring fork-context propagation.
fn effective_loop_points(
    loops: &LoopStructure,
    nodes: &[BoundNode],
    wires: &[BoundWire],
) -> Vec<BTreeSet<(usize, usize)>> {
    let mut points = vec![BTreeSet::new(); nodes.len()];
    for (index, node) in nodes.iter().enumerate() {
        if node_has_exec_pins(node) || node.is_start {
            points[index].insert((loops.component_of[index], loops.preorder[index]));
        }
    }
    loop {
        let mut changed = false;
        for wire in wires {
            if wire.kind != PinKind::Data {
                continue;
            }
            let (Some(source_index), Some(target_index)) = (
                loops.id_to_index.get(&wire.source_node_id).copied(),
                loops.id_to_index.get(&wire.target_node_id).copied(),
            ) else {
                continue;
            };
            let Some(source) = nodes.get(source_index) else {
                continue;
            };
            if node_has_exec_pins(source) || source.is_start {
                continue;
            }
            let target_points: Vec<(usize, usize)> = points[target_index].iter().copied().collect();
            for point in target_points {
                if points[source_index].insert(point) {
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    points
}

fn loop_points_for_check(
    points: &[BTreeSet<(usize, usize)>],
    index: usize,
    loops: &LoopStructure,
) -> Vec<(usize, usize)> {
    if points.get(index).map(|set| set.is_empty()).unwrap_or(true) {
        vec![(loops.component_of[index], loops.preorder[index])]
    } else {
        points[index].iter().copied().collect()
    }
}

fn collect_loop_structure(nodes: &[BoundNode], wires: &[BoundWire]) -> LoopStructure {
    let node_index: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| (node.id.as_str(), index))
        .collect();
    let count = nodes.len();
    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut self_loop: Vec<bool> = vec![false; count];
    for wire in wires {
        if wire.kind != PinKind::Exec {
            continue;
        }
        let (Some(source), Some(target)) = (
            node_index.get(wire.source_node_id.as_str()).copied(),
            node_index.get(wire.target_node_id.as_str()).copied(),
        ) else {
            continue;
        };
        adjacency[source].push(target);
        if source == target {
            self_loop[source] = true;
        }
    }
    for targets in &mut adjacency {
        targets.sort_unstable();
        targets.dedup();
    }

    struct Tarjan<'a> {
        adjacency: &'a [Vec<usize>],
        next_index: usize,
        indices: Vec<Option<usize>>,
        lowlink: Vec<usize>,
        on_stack: Vec<bool>,
        stack: Vec<usize>,
        component_of: Vec<usize>,
        components: Vec<Vec<usize>>,
    }
    fn strongconnect(v: usize, state: &mut Tarjan<'_>) {
        state.indices[v] = Some(state.next_index);
        state.lowlink[v] = state.next_index;
        state.next_index += 1;
        state.stack.push(v);
        state.on_stack[v] = true;
        let neighbors = state.adjacency[v].clone();
        for w in neighbors {
            if state.indices[w].is_none() {
                strongconnect(w, state);
                state.lowlink[v] = state.lowlink[v].min(state.lowlink[w]);
            } else if state.on_stack[w] {
                state.lowlink[v] = state.lowlink[v].min(state.indices[w].unwrap_or(0));
            }
        }
        if state.lowlink[v] == state.indices[v].unwrap_or(0) {
            let component_id = state.components.len();
            let mut component = Vec::new();
            while let Some(w) = state.stack.pop() {
                state.on_stack[w] = false;
                state.component_of[w] = component_id;
                component.push(w);
                if w == v {
                    break;
                }
            }
            state.components.push(component);
        }
    }
    let mut tarjan = Tarjan {
        adjacency: &adjacency,
        next_index: 0,
        indices: vec![None; count],
        lowlink: vec![0; count],
        on_stack: vec![false; count],
        stack: Vec::new(),
        component_of: vec![0; count],
        components: Vec::new(),
    };
    for v in 0..count {
        if tarjan.indices[v].is_none() {
            strongconnect(v, &mut tarjan);
        }
    }
    let mut cyclic = vec![false; tarjan.components.len()];
    for (component_id, component) in tarjan.components.iter().enumerate() {
        cyclic[component_id] = component.len() > 1 || component.iter().any(|node| self_loop[*node]);
    }

    let mut preorder: Vec<usize> = vec![usize::MAX; count];
    let mut counter = 0usize;
    fn dfs_preorder(
        v: usize,
        adjacency: &[Vec<usize>],
        preorder: &mut [usize],
        counter: &mut usize,
    ) {
        if preorder[v] != usize::MAX {
            return;
        }
        preorder[v] = *counter;
        *counter += 1;
        for w in &adjacency[v] {
            dfs_preorder(*w, adjacency, preorder, counter);
        }
    }
    let mut root_order: Vec<usize> = Vec::with_capacity(count);
    for (index, node) in nodes.iter().enumerate() {
        if node.is_start || node.is_listener() {
            root_order.push(index);
        }
    }
    root_order.extend(0..count);
    for index in root_order {
        dfs_preorder(index, &adjacency, &mut preorder, &mut counter);
    }
    LoopStructure {
        id_to_index: node_index
            .iter()
            .map(|(id, index)| (id.to_string(), *index))
            .collect(),
        component_of: tarjan.component_of,
        cyclic,
        preorder,
    }
}

fn compute_fork_contexts(
    nodes: &[BoundNode],
    wires: &[BoundWire],
    by_id: &HashMap<&str, &BoundNode>,
) -> HashMap<String, BTreeSet<ForkContext>> {
    let mut node_contexts: HashMap<String, BTreeSet<ForkContext>> = HashMap::new();
    let mut incoming_exec: HashSet<String> = HashSet::new();
    let mut exec_from: HashMap<String, Vec<&BoundWire>> = HashMap::new();
    for wire in wires {
        if wire.kind != PinKind::Exec {
            continue;
        }
        incoming_exec.insert(wire.target_node_id.clone());
        exec_from
            .entry(wire.source_node_id.clone())
            .or_default()
            .push(wire);
    }
    for node in nodes {
        if node_has_exec_pins(node) && !incoming_exec.contains(&node.id) {
            node_contexts
                .entry(node.id.clone())
                .or_default()
                .insert(Vec::new());
        }
    }
    let mut queue: VecDeque<String> = node_contexts.keys().cloned().collect();
    let mut queued: HashSet<String> = queue.iter().cloned().collect();
    while let Some(node_id) = queue.pop_front() {
        queued.remove(&node_id);
        let Some(node) = by_id.get(node_id.as_str()).copied() else {
            continue;
        };
        let Some(contexts) = node_contexts.get(&node_id).cloned() else {
            continue;
        };
        let Some(outgoing) = exec_from.get(&node_id) else {
            continue;
        };
        for wire in outgoing {
            let Some(target) = by_id.get(wire.target_node_id.as_str()).copied() else {
                continue;
            };
            for context in &contexts {
                let mut next = context.clone();
                if node.is_fork() {
                    let frame = (node.id.clone(), wire.source_port);
                    if !next.iter().any(|(fork_id, _)| fork_id == &node.id) {
                        next.push(frame);
                    }
                }
                if target.is_join() {
                    next.pop();
                }
                if next.len() > 64 {
                    continue;
                }
                let inserted = node_contexts
                    .entry(target.id.clone())
                    .or_default()
                    .insert(next);
                if inserted && queued.insert(target.id.clone()) {
                    queue.push_back(target.id.clone());
                }
            }
        }
    }

    // Pure/on-demand nodes (no exec pins) execute in the scope of their
    // consumers. Propagate consumer contexts backwards through data wires so
    // ownership checks see them in the branch/loop where they are actually
    // consumed.
    loop {
        let mut changed = false;
        for wire in wires {
            if wire.kind != PinKind::Data {
                continue;
            }
            let (Some(source), Some(target)) = (
                by_id.get(wire.source_node_id.as_str()).copied(),
                by_id.get(wire.target_node_id.as_str()).copied(),
            ) else {
                continue;
            };
            if node_has_exec_pins(source) || source.is_start {
                continue;
            }
            let Some(target_contexts) = node_contexts.get(&target.id).cloned() else {
                continue;
            };
            if target_contexts.is_empty() {
                continue;
            }
            let entry = node_contexts.entry(source.id.clone()).or_default();
            for context in target_contexts {
                if entry.insert(context) {
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    node_contexts
}

#[derive(Debug, Clone)]
enum ForkViolation {
    Capture { fork_id: String },
    BranchCross { fork_id: String },
    JoinCross { fork_id: String },
}

fn fork_violation(source: &ForkContext, target: &ForkContext) -> Option<ForkViolation> {
    for (fork_id, target_port) in target {
        match source.iter().find(|(id, _)| id == fork_id) {
            None => {
                return Some(ForkViolation::Capture {
                    fork_id: fork_id.clone(),
                })
            }
            Some((_, source_port)) if source_port != target_port => {
                return Some(ForkViolation::BranchCross {
                    fork_id: fork_id.clone(),
                })
            }
            Some(_) => {}
        }
    }
    for (fork_id, source_port) in source {
        if !target
            .iter()
            .any(|(id, port)| id == fork_id && port == source_port)
        {
            return Some(ForkViolation::JoinCross {
                fork_id: fork_id.clone(),
            });
        }
    }
    None
}

fn contexts_for_checks(
    contexts: &HashMap<String, BTreeSet<ForkContext>>,
    node_id: &str,
) -> Vec<ForkContext> {
    match contexts.get(node_id) {
        Some(set) if !set.is_empty() => set.iter().cloned().collect(),
        _ => vec![Vec::new()],
    }
}

fn format_targets(wires: &[&BoundWire], by_id: &HashMap<&str, &BoundNode>) -> String {
    wires
        .iter()
        .map(|wire| {
            let target_pin = by_id
                .get(wire.target_node_id.as_str())
                .and_then(|node| data_input_binding(node, wire.target_port))
                .map(|binding| binding.name.clone())
                .unwrap_or_else(|| "?".to_string());
            format!("node '{}' input '{}'", wire.target_node_id, target_pin)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn validate_ownership(
    nodes: &[BoundNode],
    wires: &[BoundWire],
    variables: &[GraphVariable],
    diagnostics: &mut Vec<Diagnostic>,
) {
    let by_id: HashMap<&str, &BoundNode> =
        nodes.iter().map(|node| (node.id.as_str(), node)).collect();

    validate_variables(variables, diagnostics);

    // Fan-out check: group data wires by source output pin.
    let mut by_source: BTreeMap<(String, usize), Vec<&BoundWire>> = BTreeMap::new();
    for wire in wires {
        if wire.kind != PinKind::Data {
            continue;
        }
        by_source
            .entry((wire.source_node_id.clone(), wire.source_port))
            .or_default()
            .push(wire);
    }
    let mut fanout_violations: HashSet<(String, usize)> = HashSet::new();
    for ((source_id, source_port), outgoing) in &by_source {
        if outgoing.len() <= 1 {
            continue;
        }
        let Some(source_node) = by_id.get(source_id.as_str()).copied() else {
            continue;
        };
        let Some(source_binding) = data_output_binding(source_node, *source_port) else {
            continue;
        };
        let Some(class) = binding_class(source_node, source_binding) else {
            continue;
        };
        if !matches!(class, ValueClass::Affine | ValueClass::Linear) {
            continue;
        }
        let targets = format_targets(outgoing, &by_id);
        ownership_error(
            diagnostics,
            "ownership-fanout",
            format!(
                "{} value '{}' from node '{}' output '{}' cannot fan out to {} wires ({}) without an explicit split/clone/consume operation; {}",
                class.as_str(),
                source_binding.type_name,
                source_id,
                source_binding.name,
                outgoing.len(),
                targets,
                consumption_rule(class)
            ),
            outgoing
                .first()
                .map(|wire| wire.source_pin_id.as_str()),
        );
        fanout_violations.insert((source_id.clone(), *source_port));
    }

    let fork_contexts = compute_fork_contexts(nodes, wires, &by_id);
    let loops = collect_loop_structure(nodes, wires);
    let loop_points = effective_loop_points(&loops, nodes, wires);

    for wire in wires {
        if wire.kind != PinKind::Data {
            continue;
        }
        let (Some(source), Some(target)) = (
            by_id.get(wire.source_node_id.as_str()).copied(),
            by_id.get(wire.target_node_id.as_str()).copied(),
        ) else {
            continue;
        };
        let (Some(source_binding), Some(target_binding)) = (
            data_output_binding(source, wire.source_port),
            data_input_binding(target, wire.target_port),
        ) else {
            continue;
        };
        let source_class = binding_class(source, source_binding);
        let target_class = binding_class(target, target_binding);
        let Some(class) = combine_wire_class(source_class, target_class) else {
            continue;
        };
        if !matches!(class, ValueClass::Affine | ValueClass::Linear) {
            continue;
        }
        if fanout_violations.contains(&(source.id.clone(), wire.source_port)) {
            continue;
        }
        let base = format!(
            "{} value '{}' from node '{}' output '{}'",
            class.as_str(),
            source_binding.type_name.trim(),
            source.id,
            source_binding.name
        );

        if target.is_return() {
            ownership_error(
                diagnostics,
                "ownership-return",
                format!(
                    "{} cannot flow to return node '{}' input '{}' (graph output); {}",
                    base,
                    target.id,
                    target_binding.name,
                    consumption_rule(class)
                ),
                Some(&wire.id),
            );
            continue;
        }

        if target.is_join() {
            ownership_error(
                diagnostics,
                "ownership-join",
                format!(
                    "{} cannot feed join node '{}' input '{}'; branch-produced values must be consumed within the branch before the join and {}",
                    base,
                    target.id,
                    target_binding.name,
                    consumption_rule(class)
                ),
                Some(&wire.id),
            );
            continue;
        }

        // Loop/back-edge checks over effective loop positions (including pure
        // on-demand nodes that inherit the scope of their consumers).
        let loop_violation = match (
            loops.id_to_index.get(&source.id).copied(),
            loops.id_to_index.get(&target.id).copied(),
        ) {
            (Some(source_index), Some(target_index)) => {
                let source_points = loop_points_for_check(&loop_points, source_index, &loops);
                let target_points = loop_points_for_check(&loop_points, target_index, &loops);
                let mut violation: Option<(&str, String)> = None;
                'points: for (source_component, source_position) in &source_points {
                    for (target_component, target_position) in &target_points {
                        if source_component == target_component && loops.cyclic[*source_component] {
                            if source.id == target.id || target_position < source_position {
                                violation = Some((
                                    "ownership-loop-backedge",
                                    format!(
                                        "{} crosses a loop back-edge to node '{}' input '{}' (produced in one iteration and consumed in a later iteration); {} within the same loop iteration",
                                        base,
                                        target.id,
                                        target_binding.name,
                                        consumption_rule(class)
                                    ),
                                ));
                                break 'points;
                            }
                        } else if source_component != target_component
                            && loops.cyclic[*source_component]
                        {
                            violation = Some((
                                "ownership-loop-escape",
                                format!(
                                    "{} escapes a loop body to node '{}' input '{}'; {} and must be consumed within the same loop iteration",
                                    base,
                                    target.id,
                                    target_binding.name,
                                    consumption_rule(class)
                                ),
                            ));
                            break 'points;
                        } else if source_component != target_component
                            && loops.cyclic[*target_component]
                        {
                            violation = Some((
                                "ownership-loop-capture",
                                format!(
                                    "{} enters a loop at node '{}' input '{}' from outside the loop body; {} and must be produced and consumed within the same loop iteration",
                                    base,
                                    target.id,
                                    target_binding.name,
                                    consumption_rule(class)
                                ),
                            ));
                            break 'points;
                        }
                    }
                }
                violation
            }
            _ => None,
        };
        if let Some((code, message)) = loop_violation {
            ownership_error(diagnostics, code, message, Some(&wire.id));
            continue;
        }

        // Fork capture / join crossing checks.
        let source_contexts = contexts_for_checks(&fork_contexts, &source.id);
        let target_contexts = contexts_for_checks(&fork_contexts, &target.id);
        let mut violation: Option<ForkViolation> = None;
        'contexts: for source_context in &source_contexts {
            for target_context in &target_contexts {
                if let Some(found) = fork_violation(source_context, target_context) {
                    violation = Some(found);
                    break 'contexts;
                }
            }
        }
        if let Some(found) = violation {
            match found {
                ForkViolation::Capture { fork_id } => {
                    ownership_error(
                        diagnostics,
                        "ownership-fork-capture",
                        format!(
                            "{} cannot be captured into a parallel branch of fork node '{}' (consumed by node '{}' input '{}'); {} and affine/linear values cannot enter parallel branches without explicit transfer",
                            base,
                            fork_id,
                            target.id,
                            target_binding.name,
                            consumption_rule(class)
                        ),
                        Some(&wire.id),
                    );
                }
                ForkViolation::BranchCross { fork_id } => {
                    ownership_error(
                        diagnostics,
                        "ownership-join",
                        format!(
                            "{} crosses between parallel branches of fork node '{}' (consumed by node '{}' input '{}'); branch-produced values must be consumed within their branch and {}",
                            base,
                            fork_id,
                            target.id,
                            target_binding.name,
                            consumption_rule(class)
                        ),
                        Some(&wire.id),
                    );
                }
                ForkViolation::JoinCross { fork_id } => {
                    ownership_error(
                        diagnostics,
                        "ownership-join",
                        format!(
                            "{} crosses the join boundary of fork node '{}' to node '{}' input '{}'; branch-produced values must be consumed within the branch before the join and {}",
                            base,
                            fork_id,
                            target.id,
                            target_binding.name,
                            consumption_rule(class)
                        ),
                        Some(&wire.id),
                    );
                }
            }
        }
    }
}
