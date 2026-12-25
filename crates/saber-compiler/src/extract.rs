//! Spatial extraction: Excalidraw scene -> typed graph with diagnostics.

use std::collections::{HashMap, HashSet};

use crate::geometry::{Point, Rect};
use crate::scene::{ArrowElement, Scene, SceneElement, ShapeElement, TextElement};
use crate::Diagnostic;

const AXIS_TOLERANCE: f64 = 1.0;
const EPSILON: f64 = 1e-9;
pub const CONFIG_TEXT_PREFIX: &str = "@saber-config:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PinKind {
    Exec,
    Data,
}

impl PinKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exec => "exec",
            Self::Data => "data",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PinSide {
    Input,
    Output,
}

impl PinSide {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Output => "output",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Direction {
    LeftToRight,
    RightToLeft,
    TopToBottom,
    BottomToTop,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LeftToRight => "left-to-right",
            Self::RightToLeft => "right-to-left",
            Self::TopToBottom => "top-to-bottom",
            Self::BottomToTop => "bottom-to-top",
        }
    }

    pub fn vector(self) -> (f64, f64) {
        match self {
            Self::LeftToRight => (1.0, 0.0),
            Self::RightToLeft => (-1.0, 0.0),
            Self::TopToBottom => (0.0, 1.0),
            Self::BottomToTop => (0.0, -1.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GraphPin {
    pub id: String,
    pub node_id: String,
    pub kind: PinKind,
    pub side: PinSide,
    pub center: Point,
    pub label: Option<String>,
    pub label_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GraphNode {
    pub id: String,
    pub title: String,
    pub rect: Rect,
    pub direction: Direction,
    pub direction_arrow_id: String,
    pub pins: Vec<GraphPin>,
    pub config: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GraphWire {
    pub id: String,
    pub source_pin_id: String,
    pub target_pin_id: String,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SpatialGraph {
    pub nodes: Vec<GraphNode>,
    pub wires: Vec<GraphWire>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GraphExtraction {
    pub graph: Option<SpatialGraph>,
    pub diagnostics: Vec<Diagnostic>,
}

impl GraphExtraction {
    pub fn ok(&self) -> bool {
        self.graph.is_some()
    }
}

struct NodeDraft {
    id: String,
    title: Option<String>,
    rect: Rect,
    config: Option<String>,
    direction: Option<Direction>,
    direction_arrow_id: Option<String>,
    pins: Vec<PinDraft>,
}

struct PinDraft {
    id: String,
    node_id: String,
    kind: PinKind,
    side: PinSide,
    center: Point,
    label: Option<String>,
    label_id: Option<String>,
}

fn diag(diagnostics: &mut Vec<Diagnostic>, code: &str, message: impl Into<String>, element_id: Option<&str>) {
    let mut diagnostic = Diagnostic::error(code, message);
    diagnostic.element_id = element_id.map(str::to_string);
    diagnostics.push(diagnostic);
}

fn warn(diagnostics: &mut Vec<Diagnostic>, code: &str, message: impl Into<String>, element_id: Option<&str>) {
    let mut diagnostic = Diagnostic::warning(code, message);
    diagnostic.element_id = element_id.map(str::to_string);
    diagnostics.push(diagnostic);
}

fn is_rotated(angle: f64) -> bool {
    angle.abs() > EPSILON
}

fn classify_direction(start: Point, end: Point) -> Option<Direction> {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    if dy.abs() <= AXIS_TOLERANCE && dx.abs() > AXIS_TOLERANCE {
        return Some(if dx > 0.0 {
            Direction::LeftToRight
        } else {
            Direction::RightToLeft
        });
    }
    if dx.abs() <= AXIS_TOLERANCE && dy.abs() > AXIS_TOLERANCE {
        return Some(if dy > 0.0 {
            Direction::TopToBottom
        } else {
            Direction::BottomToTop
        });
    }
    None
}

fn py_repr_option(value: Option<&str>) -> String {
    match value {
        Some(text) => format!("'{text}'"),
        None => "None".to_string(),
    }
}

fn element_by_id<'a>(
    elements: &'a [SceneElement],
    by_id: &HashMap<String, usize>,
    id: &str,
) -> Option<&'a SceneElement> {
    by_id.get(id).map(|index| &elements[*index])
}

fn resolve_node_title(
    rect: &ShapeElement,
    elements: &[SceneElement],
    by_id: &HashMap<String, usize>,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Option<String>, Option<String>) {
    let mut text_ids: Vec<String> = Vec::new();
    let mut config_ids: Vec<String> = Vec::new();
    for bound in &rect.bound_elements {
        if bound.r#type != "text" {
            continue;
        }
        let element = element_by_id(elements, by_id, &bound.id);
        if let Some(SceneElement::Text(text)) = element {
            if text.text.trim().starts_with(CONFIG_TEXT_PREFIX) {
                if !config_ids.contains(&bound.id) {
                    config_ids.push(bound.id.clone());
                }
                continue;
            }
        }
        if !text_ids.contains(&bound.id) {
            text_ids.push(bound.id.clone());
        }
    }

    let mut config = None;
    if config_ids.len() > 1 {
        diag(
            diagnostics,
            "node-config-multiple",
            format!(
                "node rectangle '{}' has multiple Saber config text elements: {}",
                rect.id,
                config_ids.join(", ")
            ),
            Some(&rect.id),
        );
    } else if let Some(config_id) = config_ids.first() {
        if let Some(SceneElement::Text(config_element)) =
            element_by_id(elements, by_id, config_id)
        {
            if config_element.container_id.as_deref() != Some(rect.id.as_str()) {
                diag(
                    diagnostics,
                    "node-config-binding-mismatch",
                    format!(
                        "config text '{}' belongs to node '{}' but its containerId is {}",
                        config_id,
                        rect.id,
                        py_repr_option(config_element.container_id.as_deref())
                    ),
                    Some(config_id),
                );
            } else if is_rotated(config_element.angle) {
                diag(
                    diagnostics,
                    "rotated-element",
                    format!(
                        "config text '{}' is rotated; rotation is not supported",
                        config_id
                    ),
                    Some(config_id),
                );
            } else {
                let trimmed = config_element.text.trim();
                let suffix = trimmed
                    .strip_prefix(CONFIG_TEXT_PREFIX)
                    .unwrap_or(trimmed)
                    .trim();
                config = Some(suffix.to_string());
            }
        }
    }

    if text_ids.is_empty() {
        diag(
            diagnostics,
            "node-title-missing",
            format!("node rectangle '{}' has no bound title text", rect.id),
            Some(&rect.id),
        );
        return (None, config);
    }
    if text_ids.len() > 1 {
        diag(
            diagnostics,
            "node-title-multiple",
            format!(
                "node rectangle '{}' has multiple bound title text elements: {}",
                rect.id,
                text_ids.join(", ")
            ),
            Some(&rect.id),
        );
        return (None, config);
    }
    let title_id = &text_ids[0];
    let Some(SceneElement::Text(title_element)) = element_by_id(elements, by_id, title_id) else {
        diag(
            diagnostics,
            "node-title-unresolved",
            format!(
                "node rectangle '{}' is bound to missing text element '{}'",
                rect.id, title_id
            ),
            Some(&rect.id),
        );
        return (None, config);
    };
    if title_element.container_id.as_deref() != Some(rect.id.as_str()) {
        diag(
            diagnostics,
            "node-title-binding-mismatch",
            format!(
                "title text '{}' belongs to node '{}' but its containerId is {}",
                title_id,
                rect.id,
                py_repr_option(title_element.container_id.as_deref())
            ),
            Some(title_id),
        );
        return (None, config);
    }
    if is_rotated(title_element.angle) {
        diag(
            diagnostics,
            "rotated-element",
            format!(
                "title text '{}' is rotated; rotation is not supported",
                title_id
            ),
            Some(title_id),
        );
        return (None, config);
    }
    let title = title_element.text.trim();
    if title.is_empty() {
        diag(
            diagnostics,
            "node-title-empty",
            format!("title text '{}' is empty", title_id),
            Some(title_id),
        );
        return (None, config);
    }
    (Some(title.to_string()), config)
}

fn non_pin_description(
    element_id: &str,
    elements: &[SceneElement],
    by_id: &HashMap<String, usize>,
) -> String {
    match element_by_id(elements, by_id, element_id) {
        None => format!("missing element '{element_id}'"),
        Some(SceneElement::Shape(shape)) => {
            format!("element '{element_id}' is a {}, not a pin", shape.r#type)
        }
        Some(SceneElement::Arrow(_)) => {
            format!("element '{element_id}' is an arrow, not a pin")
        }
        Some(SceneElement::Text(_)) => {
            format!("element '{element_id}' is text, not a pin")
        }
    }
}

fn is_comment_area(
    shape: &ShapeElement,
    elements: &[SceneElement],
    by_id: &HashMap<String, usize>,
) -> bool {
    for bound in &shape.bound_elements {
        if bound.r#type != "text" {
            continue;
        }
        if let Some(SceneElement::Text(text)) = element_by_id(elements, by_id, &bound.id) {
            if text.container_id.as_deref() == Some(shape.id.as_str())
                && text.text.trim().starts_with('#')
            {
                return true;
            }
        }
    }
    false
}

/// Extract nodes, pins, labels and wires from a parsed Excalidraw scene.
pub fn extract_graph(scene: &Scene) -> GraphExtraction {
    let mut by_id: HashMap<String, usize> = HashMap::new();
    for (index, element) in scene.elements.iter().enumerate() {
        by_id.insert(element.id().to_string(), index);
    }
    let shapes: Vec<&ShapeElement> = scene
        .elements
        .iter()
        .filter_map(|element| match element {
            SceneElement::Shape(shape) => Some(shape),
            _ => None,
        })
        .collect();
    let arrows: Vec<&ArrowElement> = scene
        .elements
        .iter()
        .filter_map(|element| match element {
            SceneElement::Arrow(arrow) => Some(arrow),
            _ => None,
        })
        .collect();
    let texts: Vec<&TextElement> = scene
        .elements
        .iter()
        .filter_map(|element| match element {
            SceneElement::Text(text) => Some(text),
            _ => None,
        })
        .collect();

    let mut diagnostics: Vec<Diagnostic> = Vec::new();

    // 1. Node rectangles and their bound titles.
    let mut nodes: Vec<NodeDraft> = Vec::new();
    let mut node_index: HashMap<String, usize> = HashMap::new();
    for shape in &shapes {
        if shape.r#type != "rectangle" {
            continue;
        }
        if is_comment_area(shape, &scene.elements, &by_id) {
            continue;
        }
        if is_rotated(shape.angle) {
            diag(
                &mut diagnostics,
                "rotated-element",
                format!(
                    "rectangle '{}' is rotated; rotation is not supported",
                    shape.id
                ),
                Some(&shape.id),
            );
            continue;
        }
        let (title, config) = resolve_node_title(shape, &scene.elements, &by_id, &mut diagnostics);
        node_index.insert(shape.id.clone(), nodes.len());
        nodes.push(NodeDraft {
            id: shape.id.clone(),
            title,
            rect: shape.rect,
            config,
            direction: None,
            direction_arrow_id: None,
            pins: Vec::new(),
        });
    }

    // 2. Direction arrows (unbound arrows fully inside exactly one node).
    let mut direction_candidates: Vec<Vec<&ArrowElement>> = vec![Vec::new(); nodes.len()];
    let mut wire_arrows: Vec<&ArrowElement> = Vec::new();
    for arrow in &arrows {
        if is_rotated(arrow.angle) {
            diag(
                &mut diagnostics,
                "rotated-element",
                format!("arrow '{}' is rotated; rotation is not supported", arrow.id),
                Some(&arrow.id),
            );
            continue;
        }
        if arrow.start_binding_id.is_some() || arrow.end_binding_id.is_some() {
            wire_arrows.push(arrow);
            continue;
        }
        let owner_ids: Vec<&str> = nodes
            .iter()
            .filter(|node| node.rect.contains(arrow.start) && node.rect.contains(arrow.end))
            .map(|node| node.id.as_str())
            .collect();
        if owner_ids.is_empty() {
            warn(
                &mut diagnostics,
                "dangling-wire",
                format!(
                    "unbound arrow '{}' is not inside any node and was ignored",
                    arrow.id
                ),
                Some(&arrow.id),
            );
        } else if owner_ids.len() > 1 {
            diag(
                &mut diagnostics,
                "arrow-ambiguous-owner",
                format!(
                    "unbound arrow '{}' is inside multiple nodes: {}",
                    arrow.id,
                    owner_ids.join(", ")
                ),
                Some(&arrow.id),
            );
        } else {
            direction_candidates[node_index[owner_ids[0]]].push(arrow);
        }
    }

    for node in nodes.iter_mut() {
        let Some(index) = node_index.get(&node.id).copied() else {
            continue;
        };
        let candidates = &direction_candidates[index];
        if candidates.is_empty() {
            diag(
                &mut diagnostics,
                "node-missing-direction",
                format!("node '{}' has no direction arrow", node.id),
                Some(&node.id),
            );
            continue;
        }
        if candidates.len() > 1 {
            diag(
                &mut diagnostics,
                "node-multiple-direction-arrows",
                format!(
                    "node '{}' has multiple direction arrows: {}",
                    node.id,
                    candidates
                        .iter()
                        .map(|arrow| arrow.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                Some(&node.id),
            );
        }
        for arrow in candidates {
            let Some(direction) = classify_direction(arrow.start, arrow.end) else {
                diag(
                    &mut diagnostics,
                    "direction-not-cardinal",
                    format!(
                        "direction arrow '{}' must be horizontal or vertical with non-zero length",
                        arrow.id
                    ),
                    Some(&arrow.id),
                );
                continue;
            };
            if node.direction.is_none() {
                node.direction = Some(direction);
                node.direction_arrow_id = Some(arrow.id.clone());
            }
        }
    }

    // 3. Pins: ownership by center containment; kind by shape; side by direction.
    let mut pin_drafts: HashMap<String, PinDraft> = HashMap::new();
    for shape in &shapes {
        if shape.r#type != "diamond" && shape.r#type != "ellipse" {
            continue;
        }
        if is_rotated(shape.angle) {
            diag(
                &mut diagnostics,
                "rotated-element",
                format!(
                    "pin shape '{}' is rotated; rotation is not supported",
                    shape.id
                ),
                Some(&shape.id),
            );
            continue;
        }
        let center = shape.rect.center();
        let owner_ids: Vec<&str> = nodes
            .iter()
            .filter(|node| node.rect.contains(center))
            .map(|node| node.id.as_str())
            .collect();
        if owner_ids.is_empty() {
            diag(
                &mut diagnostics,
                "pin-outside-node",
                format!(
                    "pin '{}' center is not inside any node rectangle",
                    shape.id
                ),
                Some(&shape.id),
            );
            continue;
        }
        if owner_ids.len() > 1 {
            diag(
                &mut diagnostics,
                "pin-ambiguous-owner",
                format!(
                    "pin '{}' center is inside multiple nodes: {}",
                    shape.id,
                    owner_ids.join(", ")
                ),
                Some(&shape.id),
            );
            continue;
        }
        let node_idx = node_index[owner_ids[0]];
        let node = &mut nodes[node_idx];
        if !node.rect.contains_rect(shape.rect) {
            diag(
                &mut diagnostics,
                "pin-not-contained",
                format!(
                    "pin shape '{}' extends outside node rectangle '{}'",
                    shape.id, node.id
                ),
                Some(&shape.id),
            );
        }
        let kind = if shape.r#type == "diamond" {
            PinKind::Exec
        } else {
            PinKind::Data
        };
        let Some(direction) = node.direction else {
            continue;
        };
        let (vx, vy) = direction.vector();
        let center_node = node.rect.center();
        let projection = (center.x - center_node.x) * vx + (center.y - center_node.y) * vy;
        if projection.abs() <= EPSILON {
            diag(
                &mut diagnostics,
                "pin-on-centerline",
                format!(
                    "pin '{}' lies on the centerline of node '{}' and has no input/output side",
                    shape.id, node.id
                ),
                Some(&shape.id),
            );
            continue;
        }
        let side = if projection < 0.0 {
            PinSide::Input
        } else {
            PinSide::Output
        };
        let pin = PinDraft {
            id: shape.id.clone(),
            node_id: node.id.clone(),
            kind,
            side,
            center,
            label: None,
            label_id: None,
        };
        pin_drafts.insert(pin.id.clone(), PinDraft {
            id: pin.id.clone(),
            node_id: pin.node_id.clone(),
            kind: pin.kind,
            side: pin.side,
            center: pin.center,
            label: pin.label.clone(),
            label_id: pin.label_id.clone(),
        });
        node.pins.push(pin);
    }

    // 4. Labels: unbound, non-comment text inside exactly one node.
    let mut labels_by_node: Vec<Vec<&TextElement>> = vec![Vec::new(); nodes.len()];
    for text in &texts {
        if text.container_id.is_some() {
            continue;
        }
        if is_rotated(text.angle) {
            diag(
                &mut diagnostics,
                "rotated-element",
                format!(
                    "text element '{}' is rotated; rotation is not supported",
                    text.id
                ),
                Some(&text.id),
            );
            continue;
        }
        let stripped = text.text.trim();
        if stripped.is_empty() || stripped.starts_with('#') {
            continue;
        }
        let owner_ids: Vec<&str> = nodes
            .iter()
            .filter(|node| node.rect.contains(text.rect.center()))
            .map(|node| node.id.as_str())
            .collect();
        if owner_ids.is_empty() {
            continue;
        }
        if owner_ids.len() > 1 {
            diag(
                &mut diagnostics,
                "label-ambiguous-owner",
                format!(
                    "label '{}' is inside multiple nodes: {}",
                    text.id,
                    owner_ids.join(", ")
                ),
                Some(&text.id),
            );
            continue;
        }
        labels_by_node[node_index[owner_ids[0]]].push(text);
    }

    // Attach the nearest label to each labelable pin.
    let mut label_assignments: Vec<(String, Vec<String>)> = Vec::new();
    for (node_idx, node) in nodes.iter_mut().enumerate() {
        let exec_in_count = node
            .pins
            .iter()
            .filter(|pin| pin.kind == PinKind::Exec && pin.side == PinSide::Input)
            .count();
        let exec_out_count = node
            .pins
            .iter()
            .filter(|pin| pin.kind == PinKind::Exec && pin.side == PinSide::Output)
            .count();
        let labelable: Vec<usize> = node
            .pins
            .iter()
            .enumerate()
            .filter_map(|(index, pin)| {
                if pin.kind == PinKind::Data
                    || (pin.side == PinSide::Input && exec_in_count > 1)
                    || (pin.side == PinSide::Output && exec_out_count > 1)
                {
                    Some(index)
                } else {
                    None
                }
            })
            .collect();
        let labels = &labels_by_node[node_idx];
        if labels.is_empty() {
            continue;
        }
        for pin_index in labelable {
            let mut ranked: Vec<(f64, &TextElement)> = labels
                .iter()
                .map(|label| (label.rect.distance_to(node.pins[pin_index].center), *label))
                .collect();
            ranked.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let (best_distance, best_label) = ranked[0];
            if ranked.len() > 1 && (ranked[1].0 - best_distance).abs() <= EPSILON {
                let pin_id = node.pins[pin_index].id.clone();
                diag(
                    &mut diagnostics,
                    "label-ambiguous-nearest",
                    format!(
                        "pin '{}' has multiple equally near labels: '{}' and '{}'",
                        pin_id, best_label.id, ranked[1].1.id
                    ),
                    Some(&pin_id),
                );
                continue;
            }
            let pin = &mut node.pins[pin_index];
            pin.label = Some(best_label.text.trim().to_string());
            pin.label_id = Some(best_label.id.clone());
            if let Some(pin_entry) = pin_drafts.get_mut(&pin.id) {
                pin_entry.label = pin.label.clone();
                pin_entry.label_id = pin.label_id.clone();
            }
            if let Some(existing) = label_assignments
                .iter_mut()
                .find(|(label_id, _)| label_id == &best_label.id)
            {
                existing.1.push(pin.id.clone());
            } else {
                label_assignments.push((best_label.id.clone(), vec![pin.id.clone()]));
            }
        }
    }
    for (label_id, assigned_pins) in &label_assignments {
        if assigned_pins.len() > 1 {
            diag(
                &mut diagnostics,
                "label-shared",
                format!(
                    "label '{}' is the nearest label for multiple pins: {}",
                    label_id,
                    assigned_pins.join(", ")
                ),
                Some(label_id),
            );
        }
    }

    // 5. Wires: bindings are authoritative; endpoints must be pins.
    let mut wires: Vec<GraphWire> = Vec::new();
    let mut wire_counts: HashMap<String, usize> = HashMap::new();

    for arrow in &wire_arrows {
        let (Some(start_binding), Some(end_binding)) = (
            arrow.start_binding_id.as_deref(),
            arrow.end_binding_id.as_deref(),
        ) else {
            warn(
                &mut diagnostics,
                "dangling-wire",
                format!(
                    "wire arrow '{}' is dangling (missing startBinding or endBinding) and was ignored",
                    arrow.id
                ),
                Some(&arrow.id),
            );
            continue;
        };
        let source = pin_drafts.get(start_binding);
        let target = pin_drafts.get(end_binding);
        if source.is_none() || target.is_none() {
            let mut reasons: Vec<String> = Vec::new();
            if source.is_none() {
                reasons.push(format!(
                    "startBinding {}",
                    non_pin_description(start_binding, &scene.elements, &by_id)
                ));
            }
            if target.is_none() {
                reasons.push(format!(
                    "endBinding {}",
                    non_pin_description(end_binding, &scene.elements, &by_id)
                ));
            }
            warn(
                &mut diagnostics,
                "dangling-wire",
                format!(
                    "wire arrow '{}' is dangling and was ignored: {}",
                    arrow.id,
                    reasons.join("; ")
                ),
                Some(&arrow.id),
            );
            continue;
        }
        let source = source.unwrap();
        let target = target.unwrap();
        let mut structurally_valid = true;
        if source.side != PinSide::Output {
            diag(
                &mut diagnostics,
                "wire-source-not-output",
                format!(
                    "wire arrow '{}' starts at input pin '{}'",
                    arrow.id, source.id
                ),
                Some(&arrow.id),
            );
            structurally_valid = false;
        }
        if target.side != PinSide::Input {
            diag(
                &mut diagnostics,
                "wire-target-not-input",
                format!(
                    "wire arrow '{}' ends at output pin '{}'",
                    arrow.id, target.id
                ),
                Some(&arrow.id),
            );
            structurally_valid = false;
        }
        if source.kind != target.kind {
            diag(
                &mut diagnostics,
                "wire-kind-mismatch",
                format!(
                    "wire arrow '{}' connects {} pin '{}' to {} pin '{}'",
                    arrow.id,
                    source.kind.as_str(),
                    source.id,
                    target.kind.as_str(),
                    target.id
                ),
                Some(&arrow.id),
            );
            structurally_valid = false;
        }
        if !structurally_valid {
            continue;
        }
        if source.kind == PinKind::Exec {
            if wire_counts.get(&source.id).copied().unwrap_or(0) >= 1 {
                diag(
                    &mut diagnostics,
                    "exec-pin-wire-limit",
                    format!(
                        "exec pin '{}' is already connected to another wire",
                        source.id
                    ),
                    Some(&source.id),
                );
            }
            *wire_counts.entry(source.id.clone()).or_insert(0) += 1;
        }
        if target.kind != PinKind::Exec {
            if wire_counts.get(&target.id).copied().unwrap_or(0) >= 1 {
                diag(
                    &mut diagnostics,
                    "data-input-multiple-wires",
                    format!(
                        "data input pin '{}' already has an incoming wire",
                        target.id
                    ),
                    Some(&target.id),
                );
            }
            *wire_counts.entry(target.id.clone()).or_insert(0) += 1;
        }
        wires.push(GraphWire {
            id: arrow.id.clone(),
            source_pin_id: source.id.clone(),
            target_pin_id: target.id.clone(),
        });
    }

    if diagnostics.iter().any(Diagnostic::is_error) {
        return GraphExtraction {
            graph: None,
            diagnostics,
        };
    }

    let mut graph_nodes = Vec::with_capacity(nodes.len());
    for node in nodes {
        let title = node.title.expect("validated node title");
        let direction = node.direction.expect("validated node direction");
        let direction_arrow_id = node
            .direction_arrow_id
            .expect("validated direction arrow id");
        let graph_pins = node
            .pins
            .into_iter()
            .map(|pin| GraphPin {
                id: pin.id,
                node_id: pin.node_id,
                kind: pin.kind,
                side: pin.side,
                center: pin.center,
                label: pin.label,
                label_id: pin.label_id,
            })
            .collect();
        graph_nodes.push(GraphNode {
            id: node.id,
            title,
            rect: node.rect,
            direction,
            direction_arrow_id,
            pins: graph_pins,
            config: node.config,
        });
    }
    let _ = texts.len();
    let _ = HashSet::<String>::new();

    GraphExtraction {
        graph: Some(SpatialGraph {
            nodes: graph_nodes,
            wires,
        }),
        diagnostics,
    }
}
