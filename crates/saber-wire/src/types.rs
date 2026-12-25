//! Canonical Saber pin type grammar.
//!
//! ```text
//! bool | int | float | string | bytes | any
//! list<T>
//! map<string, T>
//! ```
//!
//! Resource names come from the shared schema (`queue`, `callable`, `job`).
//! They are accepted as top-level types but cannot be nested in containers.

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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TypeSpec {
    Bool,
    Int,
    Float,
    String,
    Bytes,
    Any,
    List(Box<TypeSpec>),
    Map(Box<TypeSpec>),
    Resource(String),
}

impl TypeSpec {
    /// Parse a canonical pin type string using the shared schema.
    pub fn parse(text: &str) -> Result<Self, TypeParseError> {
        Self::parse_with_schema(text, TypeSystemIndex::shared())
    }

    /// Parse a canonical pin type string against a supplied schema index.
    pub fn parse_with_schema(
        text: &str,
        schema: &TypeSystemIndex,
    ) -> Result<Self, TypeParseError> {
        TypeParser::new(text, schema).parse()
    }

    pub fn is_message(&self) -> bool {
        matches!(self, Self::Any | Self::List(_) | Self::Map(_))
    }

    pub fn is_resource(&self) -> bool {
        matches!(self, Self::Resource(_))
    }

    pub fn contains_resource(&self) -> bool {
        match self {
            Self::Resource(_) => true,
            Self::List(item) | Self::Map(item) => item.contains_resource(),
            _ => false,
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
            Self::Any => "any",
            Self::List(_) => "list",
            Self::Map(_) => "map",
            Self::Resource(name) => name,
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
            Self::Any => "any".to_string(),
            Self::List(item) => format!("list<{}>", item.format()),
            Self::Map(item) => format!("map<string, {}>", item.format()),
            Self::Resource(name) => name.clone(),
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
}

impl<'a> TypeParser<'a> {
    fn new(text: &'a str, schema: &'a TypeSystemIndex) -> Self {
        Self {
            text,
            chars: text.chars().collect(),
            pos: 0,
            schema,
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
            return Err(self.error(format!(
                "expected a type name at position {}",
                self.pos + 1
            )));
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    fn parse_type_inner(&mut self, depth: usize) -> Result<TypeSpec, TypeParseError> {
        if depth > 128 {
            return Err(self.error("type nesting depth exceeds 128"));
        }
        let name = self.identifier()?;
        if self.schema.is_primitive(&name) {
            return Ok(match name.as_str() {
                "bool" => TypeSpec::Bool,
                "int" => TypeSpec::Int,
                "float" => TypeSpec::Float,
                "string" => TypeSpec::String,
                "bytes" => TypeSpec::Bytes,
                "any" => TypeSpec::Any,
                other => TypeSpec::Resource(other.to_string()),
            });
        }
        if self.schema.is_resource(&name) {
            return Ok(TypeSpec::Resource(name));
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
        names.push("list<T>");
        names.push("map<string, T>");
        names.extend(self.schema.resources().iter().map(|item| item.name.as_str()));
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
            "any",
            "list<int>",
            "list< list < map < string , string > > >",
            "map<string, list<bytes>>",
            "queue",
            "callable",
            "job",
        ] {
            let spec = parse_type(text).unwrap();
            let formatted = format_type(&spec);
            assert_eq!(parse_type(&formatted).unwrap(), spec);
        }
        assert_eq!(
            format_type(&parse_type("list< map < string , int > >").unwrap()),
            "list<map<string, int>>"
        );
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
            "map<queue, string>",
            "list<queue>",
            "map<string, queue>",
            "list<list<queue>>",
            "list<int> trailing",
            "list<int, int>",
            "map<string, int, bool>",
        ] {
            assert!(parse_type(text).is_err(), "expected failure for {text:?}");
        }
    }

    #[test]
    fn type_helpers_match_kinds() {
        assert!(parse_type("any").unwrap().is_message());
        assert!(parse_type("list<int>").unwrap().is_message());
        assert!(!parse_type("int").unwrap().is_message());
        assert!(parse_type("queue").unwrap().is_resource());
        assert!(parse_type("queue").unwrap().contains_resource());
        assert_eq!(parse_type("list<int>").unwrap().kind_name(), "list");
        assert_eq!(parse_type("map<string, int>").unwrap().kind_name(), "map");
        assert_eq!(parse_type("queue").unwrap().kind_name(), "queue");
    }
}
