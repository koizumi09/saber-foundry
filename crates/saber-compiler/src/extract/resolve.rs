//! Scene resolution helpers for node titles, comments, directions, and pins.

use super::*;

pub(super) fn is_rotated(angle: f64) -> bool {
    angle.abs() > EPSILON
}

pub(super) fn classify_direction(start: Point, end: Point) -> Option<Direction> {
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

pub(super) fn py_repr_option(value: Option<&str>) -> String {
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

pub(super) fn resolve_node_title(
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

pub(super) fn non_pin_description(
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

pub(super) fn is_comment_area(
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
