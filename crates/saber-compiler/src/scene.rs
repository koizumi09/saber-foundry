//! Typed parsing of Excalidraw JSON scenes.

use std::fmt;
use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::geometry::{Point, Rect};

const SUPPORTED_SHAPES: [&str; 3] = ["rectangle", "diamond", "ellipse"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneError {
    pub message: String,
}

impl SceneError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for SceneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SceneError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundElement {
    pub r#type: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ShapeElement {
    pub id: String,
    pub r#type: String,
    pub rect: Rect,
    pub angle: f64,
    pub bound_elements: Vec<BoundElement>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArrowElement {
    pub id: String,
    pub start: Point,
    pub end: Point,
    pub start_binding_id: Option<String>,
    pub end_binding_id: Option<String>,
    pub angle: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextElement {
    pub id: String,
    pub rect: Rect,
    pub text: String,
    pub container_id: Option<String>,
    pub angle: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SceneElement {
    Shape(ShapeElement),
    Arrow(ArrowElement),
    Text(TextElement),
}

impl SceneElement {
    pub fn id(&self) -> &str {
        match self {
            Self::Shape(element) => &element.id,
            Self::Arrow(element) => &element.id,
            Self::Text(element) => &element.id,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub elements: Vec<SceneElement>,
}

fn object<'a>(value: &'a Value, context: &str) -> Result<&'a serde_json::Map<String, Value>, SceneError> {
    value
        .as_object()
        .ok_or_else(|| SceneError::new(format!("{context} must be an object")))
}

fn number(
    raw: &serde_json::Map<String, Value>,
    key: &str,
    context: &str,
    default: Option<f64>,
    positive: bool,
    nonnegative: bool,
) -> Result<f64, SceneError> {
    let Some(value) = raw.get(key) else {
        if let Some(default) = default {
            return Ok(default);
        }
        return Err(SceneError::new(format!("{context}.{key} is required")));
    };
    let number = match value {
        Value::Number(number) => number.as_f64(),
        _ => None,
    }
    .ok_or_else(|| SceneError::new(format!("{context}.{key} must be a number")))?;
    if !number.is_finite() {
        return Err(SceneError::new(format!("{context}.{key} must be finite")));
    }
    if positive && number <= 0.0 {
        return Err(SceneError::new(format!("{context}.{key} must be positive")));
    }
    if nonnegative && number < 0.0 {
        return Err(SceneError::new(format!(
            "{context}.{key} must be non-negative"
        )));
    }
    Ok(number)
}

fn require_string(raw: &serde_json::Map<String, Value>, key: &str, context: &str) -> Result<String, SceneError> {
    match raw.get(key) {
        Some(Value::String(value)) if !value.is_empty() => Ok(value.clone()),
        _ => Err(SceneError::new(format!(
            "{context}.{key} must be a non-empty string"
        ))),
    }
}

fn optional_string(
    raw: &serde_json::Map<String, Value>,
    key: &str,
    context: &str,
) -> Result<Option<String>, SceneError> {
    match raw.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) if !value.is_empty() => Ok(Some(value.clone())),
        _ => Err(SceneError::new(format!(
            "{context}.{key} must be a non-empty string or null"
        ))),
    }
}

fn parse_bound_elements(
    raw: &serde_json::Map<String, Value>,
    context: &str,
) -> Result<Vec<BoundElement>, SceneError> {
    let Some(value) = raw.get("boundElements") else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(items) = value.as_array() else {
        return Err(SceneError::new(format!(
            "{context}.boundElements must be an array or null"
        )));
    };
    let mut result = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let item_context = format!("{context}.boundElements[{index}]");
        let item = object(item, &item_context)?;
        let element_type = require_string(item, "type", &item_context)?;
        let element_id = require_string(item, "id", &item_context)?;
        result.push(BoundElement {
            r#type: element_type,
            id: element_id,
        });
    }
    Ok(result)
}

fn parse_binding(
    raw: &serde_json::Map<String, Value>,
    key: &str,
    context: &str,
) -> Result<Option<String>, SceneError> {
    match raw.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(value)) => match value.get("elementId") {
            Some(Value::String(element_id)) if !element_id.is_empty() => {
                Ok(Some(element_id.clone()))
            }
            _ => Err(SceneError::new(format!(
                "{context}.{key}.elementId must be a non-empty string"
            ))),
        },
        _ => Err(SceneError::new(format!(
            "{context}.{key} must be an object or null"
        ))),
    }
}

fn parse_shape(
    raw: &serde_json::Map<String, Value>,
    element_id: &str,
    element_type: &str,
    context: &str,
) -> Result<ShapeElement, SceneError> {
    let rect = Rect::new(
        number(raw, "x", context, None, false, false)?,
        number(raw, "y", context, None, false, false)?,
        number(raw, "width", context, None, true, false)?,
        number(raw, "height", context, None, true, false)?,
    );
    Ok(ShapeElement {
        id: element_id.to_string(),
        r#type: element_type.to_string(),
        rect,
        angle: number(raw, "angle", context, Some(0.0), false, false)?,
        bound_elements: parse_bound_elements(raw, context)?,
    })
}

fn parse_arrow(
    raw: &serde_json::Map<String, Value>,
    element_id: &str,
    context: &str,
) -> Result<ArrowElement, SceneError> {
    let x = number(raw, "x", context, None, false, false)?;
    let y = number(raw, "y", context, None, false, false)?;
    let Some(raw_points) = raw.get("points").and_then(Value::as_array) else {
        return Err(SceneError::new(format!(
            "{context}.points must be an array with at least two points"
        )));
    };
    if raw_points.len() < 2 {
        return Err(SceneError::new(format!(
            "{context}.points must be an array with at least two points"
        )));
    }
    let mut points = Vec::with_capacity(raw_points.len());
    for (index, raw_point) in raw_points.iter().enumerate() {
        let point_context = format!("{context}.points[{index}]");
        let Some(pair) = raw_point.as_array() else {
            return Err(SceneError::new(format!(
                "{point_context} must be a pair of numbers"
            )));
        };
        if pair.len() != 2 {
            return Err(SceneError::new(format!(
                "{point_context} must be a pair of numbers"
            )));
        }
        let px = number_from_json(&pair[0]).ok_or_else(|| {
            SceneError::new(format!("{point_context} must be a pair of finite numbers"))
        })?;
        let py = number_from_json(&pair[1]).ok_or_else(|| {
            SceneError::new(format!("{point_context} must be a pair of finite numbers"))
        })?;
        points.push((px, py));
    }
    let first = points[0];
    let last = *points.last().unwrap();
    Ok(ArrowElement {
        id: element_id.to_string(),
        start: Point::new(x + first.0, y + first.1),
        end: Point::new(x + last.0, y + last.1),
        start_binding_id: parse_binding(raw, "startBinding", context)?,
        end_binding_id: parse_binding(raw, "endBinding", context)?,
        angle: number(raw, "angle", context, Some(0.0), false, false)?,
    })
}

fn number_from_json(value: &Value) -> Option<f64> {
    let number = match value {
        Value::Number(number) => number.as_f64()?,
        _ => return None,
    };
    if number.is_finite() {
        Some(number)
    } else {
        None
    }
}

fn parse_text(
    raw: &serde_json::Map<String, Value>,
    element_id: &str,
    context: &str,
) -> Result<TextElement, SceneError> {
    let text = match raw.get("text") {
        Some(Value::String(value)) => value.clone(),
        _ => {
            return Err(SceneError::new(format!(
                "{context}.text must be a string"
            )))
        }
    };
    Ok(TextElement {
        id: element_id.to_string(),
        rect: Rect::new(
            number(raw, "x", context, None, false, false)?,
            number(raw, "y", context, None, false, false)?,
            number(raw, "width", context, None, false, true)?,
            number(raw, "height", context, None, false, true)?,
        ),
        text,
        container_id: optional_string(raw, "containerId", context)?,
        angle: number(raw, "angle", context, Some(0.0), false, false)?,
    })
}

/// Parse an Excalidraw JSON value into a typed scene.
pub fn parse_scene(data: &Value) -> Result<Scene, SceneError> {
    let Some(root) = data.as_object() else {
        return Err(SceneError::new("scene must be a JSON object"));
    };
    if root.get("type").and_then(Value::as_str) != Some("excalidraw") {
        return Err(SceneError::new("scene.type must be 'excalidraw'"));
    }
    let Some(raw_elements) = root.get("elements").and_then(Value::as_array) else {
        return Err(SceneError::new("scene.elements must be an array"));
    };

    let mut elements = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();

    for (index, raw) in raw_elements.iter().enumerate() {
        let raw_context = format!("elements[{index}]");
        let raw = object(raw, &raw_context)?;
        let element_id = require_string(raw, "id", &raw_context)
            .map_err(|_| SceneError::new(format!("{raw_context}.id must be a non-empty string")))?;
        let element_type = require_string(raw, "type", &raw_context)
            .map_err(|_| SceneError::new(format!("{raw_context}.type must be a non-empty string")))?;
        let context = format!("element '{element_id}'");

        let is_deleted = match raw.get("isDeleted") {
            None => false,
            Some(Value::Bool(value)) => *value,
            _ => {
                return Err(SceneError::new(format!(
                    "{context}.isDeleted must be a boolean"
                )))
            }
        };
        if is_deleted {
            continue;
        }
        if !seen_ids.insert(element_id.clone()) {
            return Err(SceneError::new(format!(
                "duplicate element id '{element_id}'"
            )));
        }
        if SUPPORTED_SHAPES.contains(&element_type.as_str()) {
            elements.push(SceneElement::Shape(parse_shape(
                raw,
                &element_id,
                &element_type,
                &context,
            )?));
        } else if element_type == "arrow" {
            elements.push(SceneElement::Arrow(parse_arrow(
                raw,
                &element_id,
                &context,
            )?));
        } else if element_type == "text" {
            elements.push(SceneElement::Text(parse_text(
                raw,
                &element_id,
                &context,
            )?));
        }
    }
    Ok(Scene { elements })
}

/// Read and parse an `.excalidraw` JSON file.
pub fn load_scene(path: &Path) -> Result<Scene, SceneError> {
    let raw = fs::read_to_string(path).map_err(|error| {
        SceneError::new(format!(
            "{}: cannot read scene: {}",
            path.display(),
            error
        ))
    })?;
    let data: Value = serde_json::from_str(&raw).map_err(|error| {
        SceneError::new(format!(
            "{}: invalid JSON at line {}, column {}: {}",
            path.display(),
            error.line(),
            error.column(),
            error
        ))
    })?;
    parse_scene(&data).map_err(|error| {
        SceneError::new(format!("{}: {}", path.display(), error.message))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_deleted_and_unknown_elements() {
        let scene = parse_scene(&json!({
            "type": "excalidraw",
            "elements": [
                {"id":"gone","type":"rectangle","x":0,"y":0,"width":10,"height":10,"isDeleted":true},
                {"id":"img","type":"image","x":0,"y":0}
            ]
        })).unwrap();
        assert!(scene.elements.is_empty());
    }

    #[test]
    fn rejects_bad_scene_shapes() {
        assert!(parse_scene(&json!({"type":"not-excalidraw","elements":[]}))
            .unwrap_err()
            .message
            .contains("scene.type"));
        let shape = json!({"id":"same","type":"rectangle","x":0,"y":0,"width":10,"height":10});
        let err = parse_scene(&json!({"type":"excalidraw","elements":[shape, shape]})).unwrap_err();
        assert!(err.message.contains("duplicate element id"));
    }

    #[test]
    fn parses_arrow_absolute_endpoints_and_bindings() {
        let scene = parse_scene(&json!({
            "type":"excalidraw",
            "elements":[{
                "id":"a","type":"arrow","x":10,"y":20,
                "points":[[1,2],[3,4]],
                "startBinding":{"elementId":"p1"},
                "endBinding":null
            }]
        })).unwrap();
        let SceneElement::Arrow(arrow) = &scene.elements[0] else { panic!() };
        assert_eq!(arrow.start, Point::new(11.0, 22.0));
        assert_eq!(arrow.end, Point::new(13.0, 24.0));
        assert_eq!(arrow.start_binding_id.as_deref(), Some("p1"));
        assert_eq!(arrow.end_binding_id, None);
    }
}
