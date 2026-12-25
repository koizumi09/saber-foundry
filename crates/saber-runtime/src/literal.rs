//! Python-literal parsing into canonical values for CLI inputs and `literal` nodes.

use std::collections::BTreeMap;

use saber_wire::CanonicalValue;

struct Parser<'a> {
    chars: Vec<char>,
    pos: usize,
    _text: &'a str,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            chars: text.chars().collect(),
            pos: 0,
            _text: text,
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

    fn parse_all(mut self) -> Result<CanonicalValue, ()> {
        let value = self.parse_value()?;
        self.skip_ws();
        if self.pos != self.chars.len() {
            return Err(());
        }
        Ok(value)
    }

    fn parse_value(&mut self) -> Result<CanonicalValue, ()> {
        self.skip_ws();
        let Some(ch) = self.chars.get(self.pos).copied() else {
            return Err(());
        };
        match ch {
            '[' => self.parse_sequence('[', ']'),
            '(' => self.parse_paren(),
            '{' => self.parse_brace(),
            '\'' | '"' => {
                let first = self.parse_string(ch, false)?;
                let mut out = match first {
                    StringBytes::String(text) => text,
                    StringBytes::Bytes(_) => return Err(()),
                };
                while matches!(self.peek(), Some('\'') | Some('"')) {
                    let quote = self.peek().unwrap();
                    match self.parse_string(quote, false)? {
                        StringBytes::String(more) => out.push_str(&more),
                        StringBytes::Bytes(_) => return Err(()),
                    }
                }
                Ok(CanonicalValue::String(out))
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
                    "None" => Ok(CanonicalValue::Null),
                    "True" => Ok(CanonicalValue::Bool(true)),
                    "False" => Ok(CanonicalValue::Bool(false)),
                    _ => {
                        let mut look = self.pos;
                        while look < self.chars.len() && self.chars[look].is_whitespace() {
                            look += 1;
                        }
                        let Some(quote) = self
                            .chars
                            .get(look)
                            .copied()
                            .filter(|ch| *ch == '\'' || *ch == '"')
                        else {
                            return Err(());
                        };
                        let lower = ident.to_ascii_lowercase();
                        if matches!(lower.as_str(), "b" | "rb" | "br") {
                            self.pos = look;
                            return match self.parse_string(quote, true)? {
                                StringBytes::Bytes(bytes) => Ok(CanonicalValue::Bytes(bytes)),
                                StringBytes::String(_) => Err(()),
                            };
                        }
                        if matches!(lower.as_str(), "r" | "u" | "rb" | "br") {
                            self.pos = look;
                            return match self.parse_string(quote, false)? {
                                StringBytes::String(text) => {
                                    // After a prefixed first segment adjacent
                                    // string literals are still allowed.
                                    let mut out = text;
                                    while matches!(self.peek(), Some('\'') | Some('"')) {
                                        let q = self.peek().unwrap();
                                        match self.parse_string(q, false)? {
                                            StringBytes::String(more) => out.push_str(&more),
                                            StringBytes::Bytes(_) => return Err(()),
                                        }
                                    }
                                    Ok(CanonicalValue::String(out))
                                }
                                StringBytes::Bytes(_) => Err(()),
                            };
                        }
                        Err(())
                    }
                }
            }
        }
    }

    fn parse_string(&mut self, quote: char, bytes: bool) -> Result<StringBytes, ()> {
        let raw = false;
        let triple = self.pos + 2 < self.chars.len()
            && self.chars[self.pos + 1] == quote
            && self.chars[self.pos + 2] == quote;
        if triple {
            self.pos += 3;
        } else {
            self.pos += 1;
        }
        let mut out = String::new();
        let mut byte_out: Vec<u8> = Vec::new();
        while self.pos < self.chars.len() {
            let ch = self.chars[self.pos];
            if ch == quote {
                if triple {
                    if self.pos + 2 < self.chars.len()
                        && self.chars[self.pos + 1] == quote
                        && self.chars[self.pos + 2] == quote
                    {
                        self.pos += 3;
                        return Ok(if bytes {
                            StringBytes::Bytes(byte_out)
                        } else {
                            StringBytes::String(out)
                        });
                    }
                    if bytes {
                        let mut buf = [0u8; 4];
                        let encoded = ch.encode_utf8(&mut buf);
                        byte_out.extend_from_slice(encoded.as_bytes());
                    } else {
                        out.push(ch);
                    }
                    self.pos += 1;
                } else {
                    self.pos += 1;
                    return Ok(if bytes {
                        StringBytes::Bytes(byte_out)
                    } else {
                        StringBytes::String(out)
                    });
                }
            } else if ch == '\\' && !raw {
                self.pos += 1;
                if self.pos >= self.chars.len() {
                    return Err(());
                }
                let escaped = self.chars[self.pos];
                self.pos += 1;
                match escaped {
                    '\\' => push_char(&mut out, &mut byte_out, bytes, '\\'),
                    '\'' => push_char(&mut out, &mut byte_out, bytes, '\''),
                    '"' => push_char(&mut out, &mut byte_out, bytes, '"'),
                    'n' => push_char(&mut out, &mut byte_out, bytes, '\n'),
                    'r' => push_char(&mut out, &mut byte_out, bytes, '\r'),
                    't' => push_char(&mut out, &mut byte_out, bytes, '\t'),
                    'b' => push_char(&mut out, &mut byte_out, bytes, '\x08'),
                    'f' => push_char(&mut out, &mut byte_out, bytes, '\x0c'),
                    '0' => push_char(&mut out, &mut byte_out, bytes, '\0'),
                    'x' => {
                        let value = self.read_hex(2)?;
                        if bytes {
                            byte_out.push(value as u8);
                        } else {
                            out.push(char::from_u32(value as u32).ok_or(())?);
                        }
                    }
                    'u' if !bytes => {
                        let value = self.read_hex(4)?;
                        out.push(char::from_u32(value).ok_or(())?);
                    }
                    'U' if !bytes => {
                        let value = self.read_hex(8)?;
                        out.push(char::from_u32(value).ok_or(())?);
                    }
                    '\n' => {}
                    other => push_char(&mut out, &mut byte_out, bytes, other),
                }
            } else {
                push_char(&mut out, &mut byte_out, bytes, ch);
                self.pos += 1;
            }
        }
        Err(())
    }

    fn read_hex(&mut self, count: usize) -> Result<u32, ()> {
        let mut value = 0u32;
        for _ in 0..count {
            let ch = *self.chars.get(self.pos).ok_or(())?;
            let digit = ch.to_digit(16).ok_or(())?;
            value = value * 16 + digit;
            self.pos += 1;
        }
        Ok(value)
    }

    fn parse_number(&mut self) -> Result<CanonicalValue, ()> {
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
                    && matches!(
                        self.chars.get(self.pos - 1).copied(),
                        Some('e') | Some('E')
                    )))
        {
            self.pos += 1;
        }
        if self.pos == digits_start {
            return Err(());
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        let lower = text.to_ascii_lowercase();
        if lower.ends_with('j') {
            return Err(());
        }
        let unsigned = lower.trim_start_matches(['+', '-']);
        let negative = lower.starts_with('-');
        if lower.contains('.') || lower.contains('e') {
            let cleaned = lower.replace('_', "");
            let value: f64 = cleaned.parse().map_err(|_| ())?;
            if !value.is_finite() {
                return Err(());
            }
            return Ok(CanonicalValue::Float(value));
        }
        let (radix, body) = if let Some(rest) = unsigned.strip_prefix("0x") {
            (16u32, rest)
        } else if let Some(rest) = unsigned.strip_prefix("0o") {
            (8u32, rest)
        } else if let Some(rest) = unsigned.strip_prefix("0b") {
            (2u32, rest)
        } else {
            (10u32, unsigned)
        };
        if body.is_empty() {
            return Err(());
        }
        let cleaned = body.replace('_', "");
        let magnitude = u64::from_str_radix(&cleaned, radix).map_err(|_| ())?;
        if negative {
            let value = if magnitude == (i64::MAX as u64) + 1 {
                i64::MIN
            } else {
                let signed = i64::try_from(magnitude).map_err(|_| ())?;
                -signed
            };
            Ok(CanonicalValue::Int(value))
        } else {
            let signed = i64::try_from(magnitude).map_err(|_| ())?;
            Ok(CanonicalValue::Int(signed))
        }
    }

    fn parse_sequence_char(&mut self, close: char) -> Result<Vec<CanonicalValue>, ()> {
        self.pos += 1;
        self.skip_ws();
        let mut items = Vec::new();
        if self.chars.get(self.pos).copied() == Some(close) {
            self.pos += 1;
            return Ok(items);
        }
        loop {
            let value = self.parse_value()?;
            items.push(value);
            self.skip_ws();
            match self.chars.get(self.pos).copied() {
                Some(',') => {
                    self.pos += 1;
                    self.skip_ws();
                    if self.chars.get(self.pos).copied() == Some(close) {
                        self.pos += 1;
                        return Ok(items);
                    }
                }
                Some(ch) if ch == close => {
                    self.pos += 1;
                    return Ok(items);
                }
                _ => return Err(()),
            }
        }
    }

    fn parse_sequence(&mut self, _open: char, close: char) -> Result<CanonicalValue, ()> {
        Ok(CanonicalValue::List(self.parse_sequence_char(close)?))
    }

    fn parse_paren(&mut self) -> Result<CanonicalValue, ()> {
        self.pos += 1;
        self.skip_ws();
        if self.chars.get(self.pos).copied() == Some(')') {
            self.pos += 1;
            return Ok(CanonicalValue::List(Vec::new()));
        }
        let first = self.parse_value()?;
        self.skip_ws();
        match self.chars.get(self.pos).copied() {
            Some(',') => {
                self.pos += 1;
                self.skip_ws();
                let mut items = vec![first];
                while self.chars.get(self.pos).copied() != Some(')') {
                    if self.pos >= self.chars.len() {
                        return Err(());
                    }
                    items.push(self.parse_value()?);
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
                Ok(CanonicalValue::List(items))
            }
            Some(')') => {
                self.pos += 1;
                Ok(first)
            }
            _ => Err(()),
        }
    }

    fn parse_brace(&mut self) -> Result<CanonicalValue, ()> {
        self.pos += 1;
        self.skip_ws();
        let mut entries = BTreeMap::new();
        if self.chars.get(self.pos).copied() == Some('}') {
            self.pos += 1;
            return Ok(CanonicalValue::Map(entries));
        }
        loop {
            let key = self.parse_value()?;
            let CanonicalValue::String(key) = key else {
                return Err(());
            };
            self.skip_ws();
            if self.chars.get(self.pos).copied() != Some(':') {
                return Err(());
            }
            self.pos += 1;
            let value = self.parse_value()?;
            entries.insert(key, value);
            self.skip_ws();
            match self.chars.get(self.pos).copied() {
                Some(',') => {
                    self.pos += 1;
                    self.skip_ws();
                    if self.chars.get(self.pos).copied() == Some('}') {
                        self.pos += 1;
                        return Ok(CanonicalValue::Map(entries));
                    }
                }
                Some('}') => {
                    self.pos += 1;
                    return Ok(CanonicalValue::Map(entries));
                }
                _ => return Err(()),
            }
        }
    }
}

enum StringBytes {
    String(String),
    Bytes(Vec<u8>),
}

fn push_char(out: &mut String, bytes: &mut Vec<u8>, is_bytes: bool, ch: char) {
    if is_bytes {
        let mut buf = [0u8; 4];
        bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
    } else {
        out.push(ch);
    }
}

/// Parse Python literal text into a canonical value, returning raw text as a
/// string when the input is not a valid Python literal (matching the reference
/// `ast.literal_eval` fallback behavior).
pub fn parse_literal_value(text: &str) -> CanonicalValue {
    Parser::new(text)
        .parse_all()
        .unwrap_or_else(|_| CanonicalValue::String(text.to_string()))
}
