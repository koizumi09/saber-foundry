//! Canonical Saber pin type grammar.
//!
//! ```text
//! bool | int | float | string | bytes | Value
//! list<T>
//! map<string, T>
//! Result<T> | Error            (prelude nominal types)
//! <Nominal> | <Nominal><T, ...> (user nominal types, via TypeContext)
//! ```
//!
//! Queue is the shared `queue<T>` resource capability: it is accepted only as
//! a top-level type (never nested in containers or generic type arguments).
//! The retired `callable`/`job` resources and bare `queue` are rejected.
//!
//! The retired primitive `any` is rejected with an explicit message pointing
//! at `Value`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use saber_schema::TypeSystemIndex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeParseError {
    pub message: String,
}

impl TypeParseError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for TypeParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TypeParseError {}

/// Frozen value classes from Frozen Semantics 1.4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ValueClass {
    Copy,
    Immutable,
    Shared,
    Affine,
    Linear,
}

impl ValueClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Immutable => "immutable",
            Self::Shared => "shared",
            Self::Affine => "affine",
            Self::Linear => "linear",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "copy" => Some(Self::Copy),
            "immutable" => Some(Self::Immutable),
            "shared" => Some(Self::Shared),
            "affine" => Some(Self::Affine),
            "linear" => Some(Self::Linear),
            _ => None,
        }
    }
}

impl fmt::Display for ValueClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Parsing context for type expressions that may reference type parameters
/// and user-declared nominal types.
///
/// Plain [`TypeSpec::parse`] deliberately uses the canonical/prelude context
/// only and rejects unknown names; richer catalog declarations use
/// [`TypeSpec::parse_in_context`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TypeContext {
    type_params: Vec<String>,
    nominal_arities: BTreeMap<String, usize>,
}

impl TypeContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_type_params<I, S>(params: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut context = Self::new();
        for param in params {
            context.declare_type_param(param);
        }
        context
    }

    pub fn declare_type_param(&mut self, name: impl Into<String>) {
        let name = name.into();
        if !self.type_params.iter().any(|existing| existing == &name) {
            self.type_params.push(name);
        }
    }

    pub fn declare_nominal(&mut self, name: impl Into<String>, arity: usize) {
        self.nominal_arities.insert(name.into(), arity);
    }

    pub fn type_params(&self) -> &[String] {
        &self.type_params
    }

    pub fn is_type_param(&self, name: &str) -> bool {
        self.type_params.iter().any(|param| param == name)
    }

    pub fn nominal_arity(&self, name: &str) -> Option<usize> {
        self.nominal_arities.get(name).copied()
    }

    pub fn nominal_names(&self) -> impl Iterator<Item = &str> {
        self.nominal_arities.keys().map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeSpec {
    Bool,
    Int,
    Float,
    String,
    Bytes,
    /// Dynamic canonical value (prelude `Value`; replaces the retired `any`).
    Value,
    /// Runtime-typed Python script pin type (`dynamic`). Allowed only as a
    /// top-level pin type on non-abstract Python script nodes; encoded like
    /// `Value` on the wire.
    Dynamic,
    List(Box<TypeSpec>),
    Map(Box<TypeSpec>),
    /// Parameterized `queue<T>` shared capability resource.
    Queue(Box<TypeSpec>),
    /// Nominal reference: prelude `Result<T>`/`Error`, user records/enums/
    /// aliases, or a type variable (empty args, name declared in the context).
    Nominal {
        name: String,
        args: Vec<TypeSpec>,
    },
}

impl TypeSpec {
    /// Parse a canonical pin type string using the shared schema.
    ///
    /// This is the canonical/prelude parser: it accepts primitives, `Value`,
    /// containers, resources, and arity-checked prelude `Result<T>`/`Error`.
    /// Unknown nominal names and type parameters require
    /// [`TypeSpec::parse_in_context`].
    pub fn parse(text: &str) -> Result<Self, TypeParseError> {
        Self::parse_with_schema(text, TypeSystemIndex::shared())
    }

    /// Parse a canonical pin type string against a supplied schema index.
    pub fn parse_with_schema(text: &str, schema: &TypeSystemIndex) -> Result<Self, TypeParseError> {
        TypeParser::new(text, schema, None).parse()
    }

    /// Parse a type string in a declaration context that may reference type
    /// parameters and user nominal types with their declared arities.
    pub fn parse_in_context(
        text: &str,
        schema: &TypeSystemIndex,
        context: &TypeContext,
    ) -> Result<Self, TypeParseError> {
        TypeParser::new(text, schema, Some(context)).parse()
    }

    pub fn is_message(&self) -> bool {
        matches!(
            self,
            Self::Value | Self::Dynamic | Self::List(_) | Self::Map(_) | Self::Nominal { .. }
        )
    }

    /// True when this is the `dynamic` top-level pin type.
    pub fn is_dynamic(&self) -> bool {
        matches!(self, Self::Dynamic)
    }

    /// True when this type is or contains the `dynamic` pin type.
    pub fn contains_dynamic(&self) -> bool {
        match self {
            Self::Dynamic => true,
            Self::List(item) | Self::Map(item) | Self::Queue(item) => item.contains_dynamic(),
            Self::Nominal { args, .. } => args.iter().any(TypeSpec::contains_dynamic),
            _ => false,
        }
    }

    /// True when this is a resource capability type (`queue<T>`).
    pub fn is_resource(&self) -> bool {
        matches!(self, Self::Queue(_))
    }

    /// True when this is the `queue<T>` capability type.
    pub fn is_queue(&self) -> bool {
        matches!(self, Self::Queue(_))
    }

    /// Element type of a `queue<T>`, if this is a queue capability.
    pub fn queue_element(&self) -> Option<&TypeSpec> {
        match self {
            Self::Queue(item) => Some(item),
            _ => None,
        }
    }

    pub fn contains_resource(&self) -> bool {
        match self {
            Self::Queue(_) => true,
            Self::List(item) | Self::Map(item) => item.contains_resource(),
            Self::Nominal { args, .. } => args.iter().any(TypeSpec::contains_resource),
            _ => false,
        }
    }

    /// True when the type contains a nominal reference (including prelude
    /// `Result<T>`/`Error` or a type variable).
    pub fn contains_nominal(&self) -> bool {
        match self {
            Self::Nominal { .. } => true,
            Self::List(item) | Self::Map(item) | Self::Queue(item) => item.contains_nominal(),
            _ => false,
        }
    }

    /// Replace type-variable references (empty-arg nominals whose name is in
    /// `bindings`) with their bound type, recursively.
    pub fn substitute(&self, bindings: &BTreeMap<String, TypeSpec>) -> TypeSpec {
        self.substitute_inner(bindings, &mut BTreeSet::new())
    }

    fn substitute_inner(
        &self,
        bindings: &BTreeMap<String, TypeSpec>,
        active: &mut BTreeSet<String>,
    ) -> TypeSpec {
        match self {
            Self::List(item) => Self::List(Box::new(item.substitute_inner(bindings, active))),
            Self::Map(item) => Self::Map(Box::new(item.substitute_inner(bindings, active))),
            Self::Queue(item) => Self::Queue(Box::new(item.substitute_inner(bindings, active))),
            Self::Nominal { name, args } => {
                if args.is_empty() && !active.contains(name) {
                    if let Some(replacement) = bindings.get(name) {
                        active.insert(name.clone());
                        let substituted = replacement.substitute_inner(bindings, active);
                        active.remove(name);
                        return substituted;
                    }
                }
                Self::Nominal {
                    name: name.clone(),
                    args: args
                        .iter()
                        .map(|arg| arg.substitute_inner(bindings, active))
                        .collect(),
                }
            }
            other => other.clone(),
        }
    }

    /// Frozen value class derived from the shared schema plus prelude rules.
    ///
    /// Canonical data (`bool`/`int`/`float` copy; `string`/`bytes`/`Value`/
    /// containers/records/enums immutable) and resources come from the schema.
    /// Nominal aliases are resolved by the registry-aware helper in
    /// [`crate::nominal::NominalRegistry::value_class`].
    pub fn value_class(&self, schema: &TypeSystemIndex) -> ValueClass {
        let lookup = |name: &str| -> ValueClass {
            schema
                .value_class(name)
                .and_then(ValueClass::parse)
                .unwrap_or(ValueClass::Immutable)
        };
        match self {
            Self::Bool => lookup("bool"),
            Self::Int => lookup("int"),
            Self::Float => lookup("float"),
            Self::String => lookup("string"),
            Self::Bytes => lookup("bytes"),
            Self::Value => lookup("Value"),
            Self::Dynamic => ValueClass::Immutable,
            Self::List(_) => lookup("list"),
            Self::Map(_) => lookup("map"),
            Self::Queue(_) => lookup("queue"),
            Self::Nominal { name, .. } => match name.as_str() {
                "Value" => lookup("Value"),
                // Result<T>, Error, records, enums, and unresolved type
                // variables are immutable canonical data.
                _ => ValueClass::Immutable,
            },
        }
    }

    /// Short kind name, matching the Python `TypeSpec.kind` string.
    pub fn kind_name(&self) -> &str {
        match self {
            Self::Bool => "bool",
            Self::Int => "int",
            Self::Float => "float",
            Self::String => "string",
            Self::Bytes => "bytes",
            Self::Value => "Value",
            Self::Dynamic => "dynamic",
            Self::List(_) => "list",
            Self::Map(_) => "map",
            Self::Queue(_) => "queue",
            Self::Nominal { name, .. } => name,
        }
    }

    /// Canonical type string (`list<int>`, `map<string, T>`, ...).
    pub fn format(&self) -> String {
        match self {
            Self::Bool => "bool".to_string(),
            Self::Int => "int".to_string(),
            Self::Float => "float".to_string(),
            Self::String => "string".to_string(),
            Self::Bytes => "bytes".to_string(),
            Self::Value => "Value".to_string(),
            Self::Dynamic => "dynamic".to_string(),
            Self::List(item) => format!("list<{}>", item.format()),
            Self::Map(item) => format!("map<string, {}>", item.format()),
            Self::Queue(item) => format!("queue<{}>", item.format()),
            Self::Nominal { name, args } => {
                if args.is_empty() {
                    name.clone()
                } else {
                    let rendered: Vec<String> = args.iter().map(TypeSpec::format).collect();
                    format!("{}<{}>", name, rendered.join(", "))
                }
            }
        }
    }
}

impl fmt::Display for TypeSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format())
    }
}

pub fn parse_type(text: &str) -> Result<TypeSpec, TypeParseError> {
    TypeSpec::parse(text)
}

pub fn format_type(spec: &TypeSpec) -> String {
    spec.format()
}

struct TypeParser<'a> {
    text: &'a str,
    chars: Vec<char>,
    pos: usize,
    schema: &'a TypeSystemIndex,
    context: Option<&'a TypeContext>,
}

impl<'a> TypeParser<'a> {
    fn new(text: &'a str, schema: &'a TypeSystemIndex, context: Option<&'a TypeContext>) -> Self {
        Self {
            text,
            chars: text.chars().collect(),
            pos: 0,
            schema,
            context,
        }
    }

    fn parse(&mut self) -> Result<TypeSpec, TypeParseError> {
        self.skip_ws();
        let spec = self.parse_type_inner(0)?;
        self.skip_ws();
        if self.pos != self.chars.len() {
            return Err(self.error(format!(
                "unexpected trailing input at position {}",
                self.pos + 1
            )));
        }
        Ok(spec)
    }

    fn error(&self, message: impl Into<String>) -> TypeParseError {
        TypeParseError::new(format!("invalid type {:?}: {}", self.text, message.into()))
    }

    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn peek_char(&mut self) -> Option<char> {
        self.skip_ws();
        self.chars.get(self.pos).copied()
    }

    fn expect(&mut self, expected: char) -> Result<(), TypeParseError> {
        self.skip_ws();
        if self.pos >= self.chars.len() || self.chars[self.pos] != expected {
            return Err(self.error(format!(
                "expected {:?} at position {}",
                expected.to_string(),
                self.pos + 1
            )));
        }
        self.pos += 1;
        Ok(())
    }

    fn identifier(&mut self) -> Result<String, TypeParseError> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.chars.len() {
            let ch = self.chars[self.pos];
            if ch.is_alphanumeric() || ch == '_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        if start == self.pos {
            return Err(self.error(format!("expected a type name at position {}", self.pos + 1)));
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    fn parse_nominal(
        &mut self,
        name: &str,
        arity: usize,
        depth: usize,
    ) -> Result<TypeSpec, TypeParseError> {
        let has_arguments = self.peek_char() == Some('<');
        if arity == 0 {
            if has_arguments {
                return Err(self.error(format!("nominal type '{name}' takes no type arguments")));
            }
            return Ok(TypeSpec::Nominal {
                name: name.to_string(),
                args: Vec::new(),
            });
        }
        if !has_arguments {
            return Err(self.error(format!(
                "nominal type '{name}' expects {arity} type argument(s)"
            )));
        }
        self.expect('<')?;
        let mut args = Vec::with_capacity(arity);
        for index in 0..arity {
            if index > 0 {
                self.expect(',')?;
            }
            let arg = self.parse_type_inner(depth + 1)?;
            if arg.contains_resource() {
                return Err(self
                    .error("resource types cannot be nested in Result or generic type arguments"));
            }
            args.push(arg);
        }
        if self.peek_char() == Some(',') {
            return Err(self.error(format!(
                "nominal type '{name}' takes exactly {arity} type argument(s)"
            )));
        }
        self.expect('>')?;
        Ok(TypeSpec::Nominal {
            name: name.to_string(),
            args,
        })
    }

    fn parse_type_inner(&mut self, depth: usize) -> Result<TypeSpec, TypeParseError> {
        if depth > 128 {
            return Err(self.error("type nesting depth exceeds 128"));
        }
        let name = self.identifier()?;
        if name == "any" {
            return Err(self.error("any is retired; use Value instead"));
        }
        if name == self.schema.dynamic_pin_type() {
            if depth > 0 {
                return Err(self.error(format!("'{name}' is only allowed as a top-level pin type")));
            }
            return Ok(TypeSpec::Dynamic);
        }
        if self.schema.is_primitive(&name) {
            if name == self.schema.dynamic_type() {
                return Ok(TypeSpec::Value);
            }
            return Ok(match name.as_str() {
                "bool" => TypeSpec::Bool,
                "int" => TypeSpec::Int,
                "float" => TypeSpec::Float,
                "string" => TypeSpec::String,
                "bytes" => TypeSpec::Bytes,
                // A primitive declared by a future schema that has no
                // dedicated variant is rejected until the compiler learns it.
                _ => {
                    return Err(self.error(format!("unsupported primitive type '{}'", name)));
                }
            });
        }
        if name == "queue" {
            if self.peek_char() != Some('<') {
                return Err(self.error(
                    "bare 'queue' is no longer supported; use parameterized queue<T> with a canonical element type (for example queue<Value>)",
                ));
            }
            self.expect('<')?;
            let item = self.parse_type_inner(depth + 1)?;
            self.expect('>')?;
            if item.contains_resource() {
                return Err(self.error("queue element type cannot itself be a resource"));
            }
            if item.contains_dynamic() {
                return Err(self.error("queue element type cannot be the 'dynamic' pin type"));
            }
            return Ok(TypeSpec::Queue(Box::new(item)));
        }
        if name == "callable" || name == "job" {
            return Err(self.error(format!(
                "resource type '{name}' has been retired; queues are now parameterized queue<T> data buffers"
            )));
        }
        if name == "list" {
            self.expect('<')?;
            let item = self.parse_type_inner(depth + 1)?;
            self.expect('>')?;
            if item.contains_resource() {
                return Err(self.error("resource types cannot be nested in list or map"));
            }
            return Ok(TypeSpec::List(Box::new(item)));
        }
        if name == "map" {
            self.expect('<')?;
            let key = self.parse_type_inner(depth + 1)?;
            if key != TypeSpec::String {
                return Err(self.error("map keys must be 'string'"));
            }
            self.expect(',')?;
            let value = self.parse_type_inner(depth + 1)?;
            self.expect('>')?;
            if value.contains_resource() {
                return Err(self.error("resource types cannot be nested in list or map"));
            }
            return Ok(TypeSpec::Map(Box::new(value)));
        }
        if name == "Result" {
            let has_arguments = self.peek_char() == Some('<');
            if !has_arguments {
                return Err(self.error("prelude type 'Result' expects 1 type argument: Result<T>"));
            }
            return self.parse_nominal("Result", 1, depth);
        }
        if name == "Error" {
            let has_arguments = self.peek_char() == Some('<');
            if has_arguments {
                return Err(self.error("prelude type 'Error' takes no type arguments"));
            }
            return Ok(TypeSpec::Nominal {
                name: "Error".to_string(),
                args: Vec::new(),
            });
        }
        if let Some(context) = self.context {
            if context.is_type_param(&name) {
                if self.peek_char() == Some('<') {
                    return Err(self.error(format!(
                        "type parameter '{name}' cannot take type arguments"
                    )));
                }
                return Ok(TypeSpec::Nominal {
                    name,
                    args: Vec::new(),
                });
            }
            if let Some(arity) = context.nominal_arity(&name) {
                return self.parse_nominal(&name, arity, depth);
            }
        }
        let supported = self.supported_type_list();
        Err(self.error(format!(
            "unsupported type '{}'; supported types are {}",
            name, supported
        )))
    }

    fn supported_type_list(&self) -> String {
        let mut names: Vec<&str> = self
            .schema
            .primitives()
            .iter()
            .map(|item| item.name.as_str())
            .collect();
        names.push(self.schema.dynamic_pin_type());
        names.push("list<T>");
        names.push("map<string, T>");
        names.push("Result<T>");
        names.push("Error");
        names.push("queue<T>");
        if let Some(context) = self.context {
            names.extend(context.type_params().iter().map(String::as_str));
            names.extend(context.nominal_names());
        }
        match names.split_last() {
            Some((last, rest)) if !rest.is_empty() => {
                format!("{}, and {}", rest.join(", "), last)
            }
            Some((last, _)) => (*last).to_string(),
            None => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_roundtrip() {
        for text in [
            "bool",
            "int",
            "float",
            "string",
            "bytes",
            "Value",
            "dynamic",
            "list<int>",
            "list< list < map < string , string > > >",
            "map<string, list<bytes>>",
            "queue<int>",
            "queue<Value>",
            "queue<list<map<string, int>>>",
            "Result<int>",
            "Result<list<Value>>",
            "Error",
        ] {
            let spec = parse_type(text).unwrap();
            let formatted = format_type(&spec);
            assert_eq!(parse_type(&formatted).unwrap(), spec);
        }
        assert_eq!(
            format_type(&parse_type("list< map < string , int > >").unwrap()),
            "list<map<string, int>>"
        );
        assert_eq!(parse_type("Result<int>").unwrap().format(), "Result<int>");
        assert_eq!(parse_type("queue< int >").unwrap().format(), "queue<int>");
    }

    #[test]
    fn rejects_retired_any_with_helpful_message() {
        for text in ["any", "list<any>", "map<string, any>", "Result<any>"] {
            let err = parse_type(text).unwrap_err();
            assert!(err.message.contains("retired"), "{}", err.message);
            assert!(err.message.contains("Value"), "{}", err.message);
        }
    }

    #[test]
    fn rejects_retired_resources_and_bare_queue() {
        for text in ["queue", "list<queue>", "Result<queue>", "queue<queue<int>>"] {
            assert!(parse_type(text).is_err(), "expected failure for {text:?}");
        }
        for text in ["callable", "job", "list<callable>", "queue<job>"] {
            let err = parse_type(text).unwrap_err();
            assert!(
                err.message.contains("retired") || err.message.contains("unsupported"),
                "{text}: {}",
                err.message
            );
        }
        let err = parse_type("queue").unwrap_err();
        assert!(err.message.contains("queue<T>"), "{}", err.message);
    }

    #[test]
    fn rejects_invalid_types() {
        for text in [
            "",
            "wat",
            "list<>",
            "list<int",
            "map<int>",
            "map<int, string>",
            "map<queue<int>, string>",
            "list<queue<int>>",
            "map<string, queue<int>>",
            "list<list<queue<int>>>",
            "list<int> trailing",
            "list<int, int>",
            "map<string, int, bool>",
            "Result",
            "Result<int, int>",
            "Result<queue<int>>",
            "Error<int>",
            "Point",
            "T",
            "Option<int>",
            "list<dynamic>",
            "map<string, dynamic>",
            "Result<dynamic>",
        ] {
            assert!(parse_type(text).is_err(), "expected failure for {text:?}");
        }
    }

    #[test]
    fn dynamic_is_top_level_only_and_has_value_like_helpers() {
        let schema = TypeSystemIndex::shared();
        let spec = parse_type("dynamic").unwrap();
        assert_eq!(spec, TypeSpec::Dynamic);
        assert_eq!(spec.format(), "dynamic");
        assert_eq!(spec.kind_name(), "dynamic");
        assert!(spec.is_message());
        assert!(spec.is_dynamic());
        assert!(spec.contains_dynamic());
        assert!(!spec.is_resource());
        assert_eq!(spec.value_class(schema), ValueClass::Immutable);
        for text in [
            "list<dynamic>",
            "map<string, dynamic>",
            "Result<dynamic>",
            "queue<dynamic>",
        ] {
            let err = parse_type(text).unwrap_err();
            assert!(
                err.message.contains("top-level") || err.message.contains("dynamic"),
                "{}",
                err.message
            );
        }
    }

    #[test]
    fn parse_in_context_handles_nominals_and_type_params() {
        let schema = TypeSystemIndex::shared();
        let mut context = TypeContext::with_type_params(["T"]);
        context.declare_nominal("Point", 0);
        context.declare_nominal("Pair", 2);
        context.declare_nominal("Box", 1);
        for text in [
            "T",
            "list<T>",
            "map<string, list<T>>",
            "Point",
            "Pair<int, string>",
            "Box<list<T>>",
            "Result<Point>",
            "list<Point>",
            "map<string, Pair<int, bool>>",
            "queue<Point>",
            "queue<T>",
            "queue<list<Point>>",
        ] {
            let spec = TypeSpec::parse_in_context(text, schema, &context).unwrap();
            let formatted = spec.format();
            assert_eq!(
                TypeSpec::parse_in_context(&formatted, schema, &context).unwrap(),
                spec,
                "roundtrip {text}"
            );
        }
        assert_eq!(
            TypeSpec::parse_in_context("Point", schema, &context).unwrap(),
            TypeSpec::Nominal {
                name: "Point".into(),
                args: vec![]
            }
        );
        assert_eq!(
            TypeSpec::parse_in_context("Pair<int, T>", schema, &context).unwrap(),
            TypeSpec::Nominal {
                name: "Pair".into(),
                args: vec![
                    TypeSpec::Int,
                    TypeSpec::Nominal {
                        name: "T".into(),
                        args: vec![]
                    }
                ]
            }
        );
        assert_eq!(
            TypeSpec::parse_in_context("queue<Point>", schema, &context).unwrap(),
            TypeSpec::Queue(Box::new(TypeSpec::Nominal {
                name: "Point".into(),
                args: vec![]
            }))
        );
        for text in [
            "Point<int>",
            "Pair<int>",
            "Pair<int, string, bool>",
            "Pair<queue<int>, string>",
            "Box",
            "Box<queue<int>>",
        ] {
            assert!(
                TypeSpec::parse_in_context(text, schema, &context).is_err(),
                "expected failure for {text:?}"
            );
        }
    }

    #[test]
    fn substitutes_type_params() {
        let schema = TypeSystemIndex::shared();
        let context = TypeContext::with_type_params(["T"]);
        let spec = TypeSpec::parse_in_context("map<string, list<T>>", schema, &context).unwrap();
        let mut bindings = BTreeMap::new();
        bindings.insert("T".to_string(), TypeSpec::Int);
        assert_eq!(
            spec.substitute(&bindings).format(),
            "map<string, list<int>>"
        );
        let queue = TypeSpec::parse_in_context("queue<T>", schema, &context).unwrap();
        assert_eq!(queue.substitute(&bindings).format(), "queue<int>");
    }

    #[test]
    fn type_helpers_match_kinds() {
        assert!(parse_type("Value").unwrap().is_message());
        assert!(parse_type("list<int>").unwrap().is_message());
        assert!(!parse_type("int").unwrap().is_message());
        let queue = parse_type("queue<int>").unwrap();
        assert!(queue.is_resource());
        assert!(queue.is_queue());
        assert!(queue.contains_resource());
        assert_eq!(queue.queue_element(), Some(&TypeSpec::Int));
        assert_eq!(queue.kind_name(), "queue");
        assert_eq!(parse_type("list<int>").unwrap().kind_name(), "list");
        assert_eq!(parse_type("map<string, int>").unwrap().kind_name(), "map");
        assert_eq!(parse_type("Value").unwrap().kind_name(), "Value");
        assert_eq!(parse_type("Error").unwrap().kind_name(), "Error");
        assert_eq!(parse_type("Result<int>").unwrap().kind_name(), "Result");
    }

    #[test]
    fn nominal_and_queue_helpers_cover_message_and_nested_kinds() {
        let nominal = TypeSpec::Nominal {
            name: "Point".into(),
            args: vec![],
        };
        assert!(nominal.is_message());
        assert!(nominal.contains_nominal());
        assert!(!nominal.contains_dynamic());
        assert!(parse_type("Result<int>").unwrap().is_message());
        assert!(parse_type("Error").unwrap().is_message());

        let queue_nominal = TypeSpec::Queue(Box::new(nominal.clone()));
        assert!(!queue_nominal.is_message());
        assert!(queue_nominal.is_queue());
        assert!(queue_nominal.contains_nominal());
        assert!(!queue_nominal.contains_dynamic());

        let list_nominal = TypeSpec::List(Box::new(TypeSpec::Map(Box::new(nominal))));
        assert!(list_nominal.contains_nominal());

        let queue_dynamic = TypeSpec::Queue(Box::new(TypeSpec::Dynamic));
        assert!(queue_dynamic.contains_dynamic());
        let nested_dynamic = TypeSpec::List(Box::new(TypeSpec::Queue(Box::new(TypeSpec::Dynamic))));
        assert!(nested_dynamic.contains_dynamic());
        assert!(!TypeSpec::Int.contains_nominal());
        assert!(!TypeSpec::Int.contains_dynamic());
    }

    #[test]
    fn value_classes_follow_schema_and_prelude_rules() {
        let schema = TypeSystemIndex::shared();
        assert_eq!(
            parse_type("bool").unwrap().value_class(schema),
            ValueClass::Copy
        );
        assert_eq!(
            parse_type("int").unwrap().value_class(schema),
            ValueClass::Copy
        );
        assert_eq!(
            parse_type("float").unwrap().value_class(schema),
            ValueClass::Copy
        );
        assert_eq!(
            parse_type("string").unwrap().value_class(schema),
            ValueClass::Immutable
        );
        assert_eq!(
            parse_type("bytes").unwrap().value_class(schema),
            ValueClass::Immutable
        );
        assert_eq!(
            parse_type("Value").unwrap().value_class(schema),
            ValueClass::Immutable
        );
        assert_eq!(
            parse_type("list<int>").unwrap().value_class(schema),
            ValueClass::Immutable
        );
        assert_eq!(
            parse_type("map<string, int>").unwrap().value_class(schema),
            ValueClass::Immutable
        );
        assert_eq!(
            parse_type("queue<int>").unwrap().value_class(schema),
            ValueClass::Shared
        );
        assert_eq!(
            parse_type("queue<Value>").unwrap().value_class(schema),
            ValueClass::Shared
        );
        assert_eq!(
            parse_type("Result<int>").unwrap().value_class(schema),
            ValueClass::Immutable
        );
        assert_eq!(
            parse_type("Error").unwrap().value_class(schema),
            ValueClass::Immutable
        );
    }
}
