//! Public extracted graph, pin, node, and wire types.

use crate::Diagnostic;
use crate::geometry::{Point, Rect};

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

