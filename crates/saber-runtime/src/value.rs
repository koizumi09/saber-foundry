//! Runtime values and parent-linked persistent scopes.

use std::collections::BTreeMap;
use std::sync::Arc;

use saber_wire::CanonicalValue;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QueueRef {
    pub activation_id: u64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeValue {
    Canonical(CanonicalValue),
    Queue(QueueRef),
    Job(u64),
    CallableRef {
        activation_id: u64,
        target_id: String,
    },
    QueuedCallable(u64),
}

impl RuntimeValue {
    pub fn as_canonical(&self) -> Option<&CanonicalValue> {
        match self {
            Self::Canonical(value) => Some(value),
            _ => None,
        }
    }

    pub fn into_canonical(self) -> Result<CanonicalValue, String> {
        match self {
            Self::Canonical(value) => Ok(value),
            other => Err(format!(
                "expected a canonical value, got {}",
                other.describe()
            )),
        }
    }

    pub fn describe(&self) -> &'static str {
        match self {
            Self::Canonical(value) => value.type_name(),
            Self::Queue(_) => "queue",
            Self::Job(_) => "job",
            Self::CallableRef { .. } | Self::QueuedCallable(_) => "callable",
        }
    }
}

pub type ScopeKey = (String, usize);

#[derive(Debug, Clone)]
pub(crate) struct ScopeNode {
    pub id: u64,
    pub parent: Option<Arc<ScopeNode>>,
    pub overlay: BTreeMap<ScopeKey, RuntimeValue>,
}

pub(crate) type Scope = Arc<ScopeNode>;

impl ScopeNode {
    pub fn lookup(&self, key: &ScopeKey) -> Option<&RuntimeValue> {
        let mut current = Some(self);
        while let Some(scope) = current {
            if let Some(value) = scope.overlay.get(key) {
                return Some(value);
            }
            current = scope.parent.as_deref();
        }
        None
    }

    /// Collect overwritten keys from this scope back to (but excluding) the
    /// given base scope id. Latest write on each branch wins.
    pub fn delta_since(&self, base_id: u64) -> BTreeMap<ScopeKey, RuntimeValue> {
        let mut delta = BTreeMap::new();
        let mut current = Some(self);
        while let Some(scope) = current {
            if scope.id == base_id {
                break;
            }
            for (key, value) in &scope.overlay {
                delta.entry(key.clone()).or_insert_with(|| value.clone());
            }
            current = scope.parent.as_deref();
        }
        delta
    }
}
