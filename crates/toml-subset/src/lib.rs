//! A strict TOML subset (ADR-0118 section 4.1): `[table]` and `[[array]]` headers, `key = value`
//! with bare keys, basic strings, unsigned decimal integers, booleans and flat arrays of strings
//! or of integers, `#` comments. Every other TOML form is refused with its line.
//! [`parse_lenient`] reads every TOML form (ADR-0136), keeping only the values of [`Value`], for
//! the files of other programs.
//!
//! ```toml
//! allowed_uids = [1000]
//!
//! [backup]
//! core = true
//!
//! [[state]]
//! exclude = [
//!   "*.lock",  # rebuilt
//!   "index",
//! ]
//! ```

/// A value of the subset.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A basic string with its escapes resolved.
    Str(String),
    /// A decimal integer from 0 to `i64::MAX`.
    Int(u64),
    /// `true` or `false`.
    Bool(bool),
    /// An array of strings; the empty array `[]` is this.
    Strs(Vec<String>),
    /// A non-empty array of integers.
    Ints(Vec<u64>),
    /// A finite float such as `10.0`, `-1.5` or `1e3`; only [`parse_lenient`] gives it.
    Float(f64),
}

/// One `key = value`.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The bare key, or under [`parse_lenient`] its dotted keys as in [`Table::name`].
    pub key: String,
    /// Its value.
    pub value: Value,
    /// The line of the key, from 1.
    pub line: usize,
}

/// One `[name]` or `[[name]]` header and the entries under it.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    /// The name between the brackets: a bare key, or under [`parse_lenient`] its dotted keys
    /// joined by `.`, a key that is not bare quoted as a basic string (`prices.model-a`,
    /// `fronts.clients`, `a."b.c"`).
    pub name: String,
    /// Whether the header is `[[name]]`, one element of an array of tables.
    pub array: bool,
    /// The line of the header, from 1.
    pub line: usize,
    /// Its entries in file order, each key once.
    pub entries: Vec<Entry>,
}

/// A parsed file.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    /// The entries before the first header, each key once.
    pub root: Vec<Entry>,
    /// The tables in file order; a `[name]` occurs once, a `[[name]]` once per header.
    pub tables: Vec<Table>,
}

/// Why a text is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// The line of the fault, from 1.
    pub line: usize,
    /// The fault, one line without the file or line.
    pub reason: String,
}

/// Parses `text`.
///
/// # Errors
/// The first fault: a form outside the subset, a key given twice in one table, a `[name]` given
/// twice or a name used both as `[name]` and `[[name]]` or as a top-level key.
pub fn parse(text: &str) -> Result<Document, Error> {
    Parser::new(text, Mode::Strict).document()
}

/// Parses a TOML file of another program (ADR-0136 section 5): every TOML form is read, and only
/// the entries whose value [`Value`] holds are kept, so a caller sees the keys it needs and is
/// not refused for the others.
///
/// On top of [`parse`] it reads a decimal float outside an array as [`Value::Float`]: an optional
/// sign, an integer part without a leading zero, then a fraction `.digits`, an exponent
/// `e[sign]digits` or both, underscores only between digits; a float out of range is refused. It
/// reads keys quoted as basic or literal strings and dotted keys, in headers
/// (`[prices."model-a"]`, `[[fronts.clients]]`) and in entries; literal strings, multi-line
/// strings and every escape of TOML as [`Value::Str`]; and it skips, after reading to their end,
/// inline tables, nested or mixed arrays, arrays of floats, signed, hexadecimal, octal and binary
/// integers, integers with underscores, `inf`, `nan`, dates and times. Inline tables and arrays
/// may span lines. A text that is not TOML is still refused with its line: an unterminated
/// string, array or inline table, an unknown escape or bare value, a key twice in one table, a
/// `[name]` twice. TOML's other rules on defining tables are the other program's to check.
///
/// # Errors
/// The first fault that makes the text no TOML, as above.
pub fn parse_lenient(text: &str) -> Result<Document, Error> {
    Parser::new(text, Mode::Lenient).document()
}

/// What a [`Parser`] reads beyond the subset.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The subset only ([`parse`]).
    Strict,
    /// Every TOML form ([`parse_lenient`]).
    Lenient,
}

struct Parser<'a> {
    text: &'a str,
    pos: usize,
    line: usize,
    mode: Mode,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str, mode: Mode) -> Self {
        Parser {
            text,
            pos: 0,
            line: 1,
            mode,
        }
    }

    fn lenient(&self) -> bool {
        self.mode == Mode::Lenient
    }

    fn rest(&self) -> &str {
        &self.text[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) {
        if let Some(c) = self.peek() {
            self.pos += c.len_utf8();
            if c == '\n' {
                self.line += 1;
            }
        }
    }

    fn eat(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        if found {
            self.bump();
        }
        found
    }

    fn fail<T>(&self, reason: impl Into<String>) -> Result<T, Error> {
        Err(Error {
            line: self.line,
            reason: reason.into(),
        })
    }

    fn skip_blank(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.bump();
        }
    }

    fn skip_comment(&mut self) {
        if self.peek() == Some('#') {
            while !matches!(self.peek(), None | Some('\n')) {
                self.bump();
            }
        }
    }

    fn eat_newline(&mut self) -> bool {
        if self.rest().starts_with("\r\n") {
            self.bump();
        }
        self.eat('\n')
    }

    /// Blanks, an optional comment and the end of the line or of the text.
    fn end_of_line(&mut self, after: &str) -> Result<(), Error> {
        self.skip_blank();
        self.skip_comment();
        if self.peek().is_none() || self.eat_newline() {
            Ok(())
        } else {
            self.fail(format!("unexpected text after the {after}"))
        }
    }

    fn document(mut self) -> Result<Document, Error> {
        let mut doc = Document {
            root: Vec::new(),
            tables: Vec::new(),
        };
        loop {
            self.skip_blank();
            match self.peek() {
                None => return Ok(doc),
                Some('#' | '\n' | '\r') => self.end_of_line("value")?,
                Some('[') => {
                    let table = self.header(&doc)?;
                    doc.tables.push(table);
                }
                Some(_) => {
                    let Some(entry) = self.entry()? else {
                        continue;
                    };
                    let entries = match doc.tables.last_mut() {
                        Some(table) => &mut table.entries,
                        None => &mut doc.root,
                    };
                    if entries.iter().any(|e| e.key == entry.key) {
                        return Err(Error {
                            line: entry.line,
                            reason: format!("duplicate key {}", entry.key),
                        });
                    }
                    entries.push(entry);
                }
            }
        }
    }

    fn header(&mut self, doc: &Document) -> Result<Table, Error> {
        let line = self.line;
        self.bump();
        let array = self.eat('[');
        self.skip_blank();
        let name = self.key()?;
        if !self.eat(']') || (array && !self.eat(']')) {
            let close = if array { "]]" } else { "]" };
            return self.fail(format!("expected {close} after the table name"));
        }
        self.end_of_line("header")?;
        let clash = if doc.root.iter().any(|e| e.key == name) {
            Some(format!("{name} is both a key and a table"))
        } else {
            doc.tables
                .iter()
                .find(|t| t.name == name && !(array && t.array))
                .map(|t| {
                    if t.array == array {
                        format!("table [{name}] given twice")
                    } else {
                        format!("{name} is both a table and an array of tables")
                    }
                })
        };
        if let Some(reason) = clash {
            return Err(Error { line, reason });
        }
        Ok(Table {
            name,
            array,
            line,
            entries: Vec::new(),
        })
    }

    /// A key and the blanks after it: a bare key, or under [`parse_lenient`] dotted keys, each
    /// bare or quoted, joined as [`Table::name`] says.
    fn key(&mut self) -> Result<String, Error> {
        if !self.lenient() {
            let key = self.bare_key()?;
            self.skip_blank();
            if self.peek() == Some('.') {
                return self.fail("dotted keys are not supported");
            }
            return Ok(key);
        }
        let mut parts = Vec::new();
        loop {
            let multi = self.rest().starts_with("\"\"\"") || self.rest().starts_with("'''");
            let part = match self.peek() {
                Some('"') if !multi => name_part(self.basic_string()?),
                Some('\'') if !multi => name_part(self.literal_string()?),
                _ => self.bare_key()?,
            };
            parts.push(part);
            self.skip_blank();
            if !self.eat('.') {
                return Ok(parts.join("."));
            }
            self.skip_blank();
        }
    }

    /// A bare key of `[A-Za-z0-9_-]`.
    fn bare_key(&mut self) -> Result<String, Error> {
        let len = self
            .rest()
            .find(|c: char| !is_bare(c))
            .unwrap_or(self.rest().len());
        if len == 0 {
            return match self.peek() {
                Some('"' | '\'') if !self.lenient() => self.fail("quoted keys are not supported"),
                _ => self.fail("expected a bare key of [A-Za-z0-9_-]"),
            };
        }
        let key = self.rest()[..len].to_owned();
        self.pos += len;
        Ok(key)
    }

    /// One `key = value` line, or `None` when [`parse_lenient`] skips its value.
    fn entry(&mut self) -> Result<Option<Entry>, Error> {
        let line = self.line;
        let key = self.key()?;
        if !self.eat('=') {
            return self.fail("expected key = value");
        }
        self.skip_blank();
        let value = self.value()?;
        self.end_of_line("value")?;
        Ok(value.map(|value| Entry { key, value, line }))
    }

    /// A value, or `None` for one [`parse_lenient`] reads to its end and skips.
    fn value(&mut self) -> Result<Option<Value>, Error> {
        if self.rest().starts_with("\"\"\"") || self.rest().starts_with("'''") {
            if !self.lenient() {
                return self.fail("multi-line strings are not supported");
            }
            return self.multi_line_string().map(|s| Some(Value::Str(s)));
        }
        match self.peek() {
            Some('"') => self.basic_string().map(|s| Some(Value::Str(s))),
            Some('\'') if self.lenient() => self.literal_string().map(|s| Some(Value::Str(s))),
            Some('\'') => self.fail("literal strings are not supported"),
            Some('{') if self.lenient() => self.inline_table().map(|()| None),
            Some('{') => self.fail("inline tables are not supported"),
            Some('[') => self.array(),
            _ => self.scalar(),
        }
    }

    fn basic_string(&mut self) -> Result<String, Error> {
        self.bump();
        let mut out = String::new();
        loop {
            match self.peek() {
                None | Some('\n') => return self.fail("unterminated string"),
                Some('"') => {
                    self.bump();
                    return Ok(out);
                }
                Some('\\') => {
                    self.bump();
                    let c = self.escape()?;
                    out.push(c);
                }
                Some('\t') if self.lenient() => {
                    self.bump();
                    out.push('\t');
                }
                Some(c) if c.is_control() => return self.fail("control character in a string"),
                Some(c) => {
                    self.bump();
                    out.push(c);
                }
            }
        }
    }

    /// The character of the escape after a `\`: `\t \n \" \\`, and under
    /// [`parse_lenient`] also `\b \f \r \e \uXXXX \UXXXXXXXX`.
    fn escape(&mut self) -> Result<char, Error> {
        let lenient = self.lenient();
        let c = match self.peek() {
            Some('t') => '\t',
            Some('n') => '\n',
            Some('"') => '"',
            Some('\\') => '\\',
            Some('b') if lenient => '\u{8}',
            Some('f') if lenient => '\u{c}',
            Some('r') if lenient => '\r',
            Some('e') if lenient => '\u{1b}',
            Some(u @ ('u' | 'U')) if lenient => {
                let len = if u == 'u' { 4 } else { 8 };
                let c = self
                    .rest()
                    .get(1..=len)
                    .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .and_then(char::from_u32);
                let Some(c) = c else {
                    return self.fail("malformed unicode escape");
                };
                self.pos += 1 + len;
                return Ok(c);
            }
            _ if lenient => return self.fail("unsupported escape"),
            _ => return self.fail("unsupported escape (only \\t \\n \\\" \\\\)"),
        };
        self.bump();
        Ok(c)
    }

    /// A literal string `'...'` ([`parse_lenient`]): no escapes.
    fn literal_string(&mut self) -> Result<String, Error> {
        self.bump();
        let mut out = String::new();
        loop {
            match self.peek() {
                None | Some('\n') => return self.fail("unterminated string"),
                Some('\'') => {
                    self.bump();
                    return Ok(out);
                }
                Some(c) if c.is_control() && c != '\t' => {
                    return self.fail("control character in a string");
                }
                Some(c) => {
                    self.bump();
                    out.push(c);
                }
            }
        }
    }

    /// A multi-line basic `"""..."""` or literal `'''...'''` string ([`parse_lenient`]): a line end
    /// right after the opening quotes is dropped, a basic one's `\` at a line end drops the blanks
    /// and line ends after it, and one or two quotes before the closing three are text.
    fn multi_line_string(&mut self) -> Result<String, Error> {
        let start = self.line;
        let quote = if self.rest().starts_with('"') {
            '"'
        } else {
            '\''
        };
        let close: &str = if quote == '"' { "\"\"\"" } else { "'''" };
        self.pos += 3;
        self.eat_newline();
        let mut out = String::new();
        loop {
            let rest = self.rest();
            if rest.starts_with(close) {
                let extra = rest[3..]
                    .chars()
                    .take(2)
                    .take_while(|&c| c == quote)
                    .count();
                out.extend(std::iter::repeat_n(quote, extra));
                self.pos += 3 + extra;
                return Ok(out);
            }
            match self.peek() {
                None => {
                    return Err(Error {
                        line: start,
                        reason: "unterminated multi-line string".into(),
                    });
                }
                Some('\\') if quote == '"' => {
                    self.bump();
                    if matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
                        self.skip_blank();
                        if !self.eat_newline() {
                            return self.fail("unsupported escape");
                        }
                        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
                            self.bump();
                        }
                    } else {
                        let c = self.escape()?;
                        out.push(c);
                    }
                }
                Some(c) if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {
                    return self.fail("control character in a string");
                }
                Some(c) => {
                    self.bump();
                    out.push(c);
                }
            }
        }
    }

    /// An inline table `{ key = value, ... }` ([`parse_lenient`]), read to its end and skipped;
    /// it may span lines.
    fn inline_table(&mut self) -> Result<(), Error> {
        let start = self.line;
        let unterminated = || Error {
            line: start,
            reason: "unterminated inline table".into(),
        };
        self.bump();
        loop {
            self.skip_array_space();
            match self.peek() {
                None => return Err(unterminated()),
                Some('}') => {
                    self.bump();
                    return Ok(());
                }
                Some(_) => {}
            }
            self.key()?;
            if !self.eat('=') {
                return self.fail("expected key = value");
            }
            self.skip_blank();
            self.value()?;
            self.skip_array_space();
            match self.peek() {
                None => return Err(unterminated()),
                Some(',') => self.bump(),
                Some('}') => {
                    self.bump();
                    return Ok(());
                }
                Some(_) => return self.fail("expected , or } in an inline table"),
            }
        }
    }

    /// Blanks, comments and line ends inside an array.
    fn skip_array_space(&mut self) {
        loop {
            self.skip_blank();
            self.skip_comment();
            if !self.eat_newline() {
                return;
            }
        }
    }

    /// An array; under [`parse_lenient`] `None` unless it holds only strings or only integers.
    fn array(&mut self) -> Result<Option<Value>, Error> {
        let start = self.line;
        let unterminated = || Error {
            line: start,
            reason: "unterminated array".into(),
        };
        self.bump();
        let mut strs = Vec::new();
        let mut ints = Vec::new();
        let mut other = false;
        loop {
            self.skip_array_space();
            match self.peek() {
                None => return Err(unterminated()),
                Some(']') => {
                    self.bump();
                    break;
                }
                Some('[') if !self.lenient() => {
                    return self.fail("nested arrays are not supported");
                }
                Some(_) => {}
            }
            match self.value()? {
                Some(Value::Str(s)) => strs.push(s),
                Some(Value::Int(n)) => ints.push(n),
                _ if self.lenient() => other = true,
                _ => return self.fail("an array holds only strings or only integers"),
            }
            if !strs.is_empty() && !ints.is_empty() {
                if !self.lenient() {
                    return self.fail("an array mixes strings and integers");
                }
                other = true;
            }
            self.skip_array_space();
            match self.peek() {
                None => return Err(unterminated()),
                Some(',') => self.bump(),
                Some(']') => {
                    self.bump();
                    break;
                }
                Some(_) => return self.fail("expected , or ] in an array"),
            }
        }
        Ok(if other {
            None
        } else if ints.is_empty() {
            Some(Value::Strs(strs))
        } else {
            Some(Value::Ints(ints))
        })
    }

    /// An integer, `true` or `false`; a float, date or other bare word is refused by its kind,
    /// or, under [`parse_lenient`], a float is read and another number, date or time skipped.
    fn scalar(&mut self) -> Result<Option<Value>, Error> {
        let lenient = self.lenient();
        let ends: &[char] = if lenient {
            &[' ', '\t', ',', ']', '}', '#', '\n', '\r']
        } else {
            &[' ', '\t', ',', ']', '#', '\n', '\r']
        };
        let len = self.rest().find(ends).unwrap_or(self.rest().len());
        let token = &self.rest()[..len];
        let value = match token {
            "" => return self.fail("expected a value"),
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ if token.bytes().all(|b| b.is_ascii_digit())
                && (len == 1 || !token.starts_with('0')) =>
            {
                let n = token
                    .parse::<u64>()
                    .ok()
                    .filter(|&n| i64::try_from(n).is_ok());
                match n {
                    Some(n) => Value::Int(n),
                    None => return self.fail("integer out of range"),
                }
            }
            _ if lenient && is_date(token) => {
                self.pos += len;
                self.skip_time_after_date(len);
                return Ok(None);
            }
            _ if is_date(token) => return self.fail("dates are not supported"),
            _ if lenient && is_float(token) && !is_inf_nan(token) => match float_of(token) {
                Some(n) if n.is_finite() => Value::Float(n),
                Some(_) => return self.fail("float out of range"),
                None => return self.fail("malformed float"),
            },
            _ if lenient && is_other_number(token) => {
                self.pos += len;
                return Ok(None);
            }
            _ if is_float(token) => return self.fail("floats are not supported"),
            _ if token.starts_with(|c: char| c.is_ascii_digit() || c == '+' || c == '-') => {
                return self.fail(
                    "an integer is decimal digits without a sign, a leading zero or an underscore",
                );
            }
            _ => return self.fail("unsupported value"),
        };
        self.pos += len;
        Ok(Some(value))
    }

    /// After a date of `len` bytes, the time a blank may part from it (`1979-05-27 07:32:00Z`).
    fn skip_time_after_date(&mut self, len: usize) {
        let Some(time) = self.rest().strip_prefix(' ') else {
            return;
        };
        let b = time.as_bytes();
        if len == 10 && b.len() > 2 && b[..2].iter().all(u8::is_ascii_digit) && b[2] == b':' {
            let end = time
                .find([' ', '\t', ',', ']', '}', '#', '\n', '\r'])
                .unwrap_or(time.len());
            self.pos += 1 + end;
        }
    }
}

fn is_bare(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// One part of a dotted name: a bare key as it is, any other quoted as a basic string.
fn name_part(key: String) -> String {
    if !key.is_empty() && key.chars().all(is_bare) {
        key
    } else {
        format!("{key:?}")
    }
}

/// A TOML integer outside the subset or an `inf` or `nan`: a sign, underscores, `0x`, `0o`, `0b`.
fn is_other_number(token: &str) -> bool {
    if is_inf_nan(token) {
        return true;
    }
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(d) = token.strip_prefix(prefix) {
            return !d.is_empty()
                && !d.starts_with('_')
                && !d.ends_with('_')
                && !d.contains("__")
                && d.chars().all(|c| c == '_' || c.is_digit(radix));
        }
    }
    let unsigned = token.strip_prefix(['+', '-']).unwrap_or(token);
    digits(unsigned) && (unsigned == "0" || !unsigned.starts_with('0'))
}

/// `YYYY-MM-DD...` or `HH:MM...`: a TOML date, date-time or time.
fn is_date(token: &str) -> bool {
    let b = token.as_bytes();
    let digits =
        |r: std::ops::Range<usize>| b.get(r).is_some_and(|d| d.iter().all(u8::is_ascii_digit));
    (digits(0..4) && b.get(4) == Some(&b'-')) || (digits(0..2) && b.get(2) == Some(&b':'))
}

fn is_inf_nan(token: &str) -> bool {
    matches!(token.trim_start_matches(['+', '-']), "inf" | "nan")
}

/// The value of a TOML decimal float, or `None` when `token` is not one.
fn float_of(token: &str) -> Option<f64> {
    let unsigned = token
        .strip_prefix('+')
        .or_else(|| token.strip_prefix('-'))
        .unwrap_or(token);
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e)),
        None => (unsigned, None),
    };
    let (int, fraction) = match mantissa.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (mantissa, None),
    };
    let int_ok = digits(int) && (int == "0" || !int.starts_with('0'));
    let exponent_ok = exponent.is_none_or(|e| {
        digits(
            e.strip_prefix('+')
                .or_else(|| e.strip_prefix('-'))
                .unwrap_or(e),
        )
    });
    if !int_ok
        || (fraction.is_none() && exponent.is_none())
        || !fraction.is_none_or(digits)
        || !exponent_ok
    {
        return None;
    }
    token.replace('_', "").parse().ok()
}

/// Decimal digits, with single underscores only between two digits.
fn digits(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| b.is_ascii_digit() || b == b'_')
        && !s.starts_with('_')
        && !s.ends_with('_')
        && !s.contains("__")
}

fn is_float(token: &str) -> bool {
    let unsigned = token.trim_start_matches(['+', '-']);
    if unsigned == "inf" || unsigned == "nan" {
        return true;
    }
    unsigned.starts_with(|c: char| c.is_ascii_digit())
        && unsigned.contains(['.', 'e', 'E'])
        && unsigned
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-' | '_'))
}
