//! Python literal type inference for built-in `literal` nodes.
//!
//! Mirrors the Python reference's `ast.literal_eval` + `type(value).__name__`
//! behavior for the supported Python literal subset, falling back to raw
//! text (`string`) when parsing fails.

enum LiteralKind {
    None,
    Bool,
    Int,
    Float,
    Complex,
    String,
    Bytes,
    List,
    Tuple,
    Dict,
    Set,
}

impl LiteralKind {
    fn type_name(&self) -> &'static str {
        match self {
            Self::None => "NoneType",
            Self::Bool => "bool",
            Self::Int => "int",
            Self::Float => "float",
            Self::Complex => "complex",
            Self::String => "string",
            Self::Bytes => "bytes",
            Self::List => "list",
            Self::Tuple => "tuple",
            Self::Dict => "dict",
            Self::Set => "set",
        }
    }
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn new(text: &str) -> Self {
        Self {
            chars: text.chars().collect(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_ws();
        self.chars.get(self.pos).copied()
    }

    fn parse_all(&mut self) -> Result<LiteralKind, ()> {
        let kind = self.parse_value()?;
        self.skip_ws();
        if self.pos != self.chars.len() {
            return Err(());
        }
        Ok(kind)
    }

    fn parse_value(&mut self) -> Result<LiteralKind, ()> {
        self.skip_ws();
        let Some(ch) = self.chars.get(self.pos).copied() else {
            return Err(());
        };
        match ch {
            '[' => self.parse_sequence('[', ']', LiteralKind::List),
            '(' => self.parse_paren(),
            '{' => self.parse_brace(),
            '\'' | '"' => {
                self.parse_string(ch, false)?;
                // Python allows adjacent string literals.
                while matches!(self.peek(), Some('\'') | Some('"')) {
                    let quote = self.peek().unwrap();
                    self.parse_string(quote, false)?;
                }
                Ok(LiteralKind::String)
            }
            '+' | '-' | '.' | '0'..='9' => self.parse_number(),
            _ => {
                let start = self.pos;
                while self.pos < self.chars.len()
                    && (self.chars[self.pos].is_alphanumeric() || self.chars[self.pos] == '_')
                {
                    self.pos += 1;
                }
                let ident: String = self.chars[start..self.pos].iter().collect();
                match ident.as_str() {
                    "None" => Ok(LiteralKind::None),
                    "True" | "False" => Ok(LiteralKind::Bool),
                    _ => {
                        // Check for string/bytes prefixes (b, r, u, f) directly
                        // before the quote character.
                        let mut look = self.pos;
                        while look < self.chars.len() && self.chars[look].is_whitespace() {
                            look += 1;
                        }
                        if let Some(quote) = self
                            .chars
                            .get(look)
                            .copied()
                            .filter(|ch| *ch == '\'' || *ch == '"')
                        {
                            let lower = ident.to_ascii_lowercase();
                            if lower == "b" || lower == "rb" || lower == "br" {
                                self.pos = look;
                                self.parse_string(quote, true)?;
                                return Ok(LiteralKind::Bytes);
                            }
                            if lower == "r" || lower == "u" || lower == "rb" || lower == "br" {
                                self.pos = look;
                                self.parse_string(quote, false)?;
                                return Ok(LiteralKind::String);
                            }
                        }
                        Err(())
                    }
                }
            }
        }
    }

    fn parse_string(&mut self, quote: char, raw: bool) -> Result<(), ()> {
        let triple = self.pos + 2 < self.chars.len()
            && self.chars[self.pos + 1] == quote
            && self.chars[self.pos + 2] == quote;
        if triple {
            self.pos += 3;
        } else {
            self.pos += 1;
        }
        while self.pos < self.chars.len() {
            let ch = self.chars[self.pos];
            if ch == '\\' && !raw {
                self.pos += 1;
                if self.pos >= self.chars.len() {
                    return Err(());
                }
                self.pos += 1;
                continue;
            }
            if ch == quote {
                if triple {
                    if self.pos + 2 < self.chars.len()
                        && self.chars[self.pos + 1] == quote
                        && self.chars[self.pos + 2] == quote
                    {
                        self.pos += 3;
                        return Ok(());
                    }
                    self.pos += 1;
                } else {
                    self.pos += 1;
                    return Ok(());
                }
            } else {
                self.pos += 1;
            }
        }
        Err(())
    }

    fn parse_number(&mut self) -> Result<LiteralKind, ()> {
        let start = self.pos;
        if matches!(self.chars.get(self.pos).copied(), Some('+') | Some('-')) {
            self.pos += 1;
        }
        let digits_start = self.pos;
        while self.pos < self.chars.len()
            && (self.chars[self.pos].is_alphanumeric()
                || self.chars[self.pos] == '_'
                || self.chars[self.pos] == '.'
                || ((self.chars[self.pos] == '+' || self.chars[self.pos] == '-')
                    && self.pos > digits_start
                    && matches!(self.chars.get(self.pos - 1).copied(), Some('e') | Some('E'))))
        {
            self.pos += 1;
        }
        if self.pos == digits_start {
            return Err(());
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        let lower = text.to_ascii_lowercase();
        if lower.ends_with('j') {
            return Ok(LiteralKind::Complex);
        }
        if lower.contains('.') || lower.contains('e') {
            return Ok(LiteralKind::Float);
        }
        // Validate integer forms minimally.
        let body = lower.trim_start_matches(['+', '-']);
        if body.is_empty() {
            return Err(());
        }
        if let Some(rest) = body.strip_prefix("0x") {
            if rest.is_empty() || !rest.chars().all(|ch| ch.is_ascii_hexdigit() || ch == '_') {
                return Err(());
            }
        } else if let Some(rest) = body.strip_prefix("0o") {
            if rest.is_empty() || !rest.chars().all(|ch| ch.is_digit(8) || ch == '_') {
                return Err(());
            }
        } else if let Some(rest) = body.strip_prefix("0b") {
            if rest.is_empty() || !rest.chars().all(|ch| ch == '0' || ch == '1' || ch == '_') {
                return Err(());
            }
        } else if !body.chars().all(|ch| ch.is_ascii_digit() || ch == '_') {
            return Err(());
        }
        Ok(LiteralKind::Int)
    }

    fn parse_sequence(
        &mut self,
        open: char,
        close: char,
        kind: LiteralKind,
    ) -> Result<LiteralKind, ()> {
        if self.chars.get(self.pos).copied() != Some(open) {
            return Err(());
        }
        self.pos += 1;
        self.skip_ws();
        if self.chars.get(self.pos).copied() == Some(close) {
            self.pos += 1;
            return Ok(kind);
        }
        loop {
            let _ = self.parse_value()?;
            self.skip_ws();
            match self.chars.get(self.pos).copied() {
                Some(',') => {
                    self.pos += 1;
                    self.skip_ws();
                    if self.chars.get(self.pos).copied() == Some(close) {
                        self.pos += 1;
                        return Ok(kind);
                    }
                }
                Some(ch) if ch == close => {
                    self.pos += 1;
                    return Ok(kind);
                }
                _ => return Err(()),
            }
        }
    }

    fn parse_paren(&mut self) -> Result<LiteralKind, ()> {
        self.pos += 1;
        self.skip_ws();
        if self.chars.get(self.pos).copied() == Some(')') {
            self.pos += 1;
            return Ok(LiteralKind::Tuple);
        }
        let first = self.parse_value()?;
        self.skip_ws();
        match self.chars.get(self.pos).copied() {
            Some(',') => {
                self.pos += 1;
                self.skip_ws();
                while self.chars.get(self.pos).copied() != Some(')') {
                    if self.pos >= self.chars.len() {
                        return Err(());
                    }
                    let _ = self.parse_value()?;
                    self.skip_ws();
                    if self.chars.get(self.pos).copied() == Some(',') {
                        self.pos += 1;
                        self.skip_ws();
                    } else {
                        break;
                    }
                }
                if self.chars.get(self.pos).copied() != Some(')') {
                    return Err(());
                }
                self.pos += 1;
                Ok(LiteralKind::Tuple)
            }
            Some(')') => {
                self.pos += 1;
                Ok(first)
            }
            _ => Err(()),
        }
    }

    fn parse_brace(&mut self) -> Result<LiteralKind, ()> {
        self.pos += 1;
        self.skip_ws();
        if self.chars.get(self.pos).copied() == Some('}') {
            self.pos += 1;
            return Ok(LiteralKind::Dict);
        }
        let _ = self.parse_value()?;
        self.skip_ws();
        let kind = if self.chars.get(self.pos).copied() == Some(':') {
            self.pos += 1;
            let _ = self.parse_value()?;
            LiteralKind::Dict
        } else {
            LiteralKind::Set
        };
        self.skip_ws();
        while self.chars.get(self.pos).copied() == Some(',') {
            self.pos += 1;
            self.skip_ws();
            if self.chars.get(self.pos).copied() == Some('}') {
                break;
            }
            let _ = self.parse_value()?;
            self.skip_ws();
            if kind_type_is_dict(&kind) || self.chars.get(self.pos).copied() == Some(':') {
                if self.chars.get(self.pos).copied() != Some(':') {
                    return Err(());
                }
                self.pos += 1;
                let _ = self.parse_value()?;
                self.skip_ws();
            }
        }
        if self.chars.get(self.pos).copied() != Some('}') {
            return Err(());
        }
        self.pos += 1;
        Ok(kind)
    }
}

fn kind_type_is_dict(kind: &LiteralKind) -> bool {
    matches!(kind, LiteralKind::Dict)
}

pub fn infer_literal_type(text: &str) -> String {
    let mut parser = Parser::new(text);
    match parser.parse_all() {
        Ok(kind) => kind.type_name().to_string(),
        Err(()) => "string".to_string(),
    }
}

/// Return the raw text used as a literal value fallback; kept as a named
/// helper for bind/runtime parity.
pub fn parse_literal_value(text: &str) -> String {
    text.to_string()
}
