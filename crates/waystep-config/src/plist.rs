// SPDX-License-Identifier: GPL-3.0-or-later
//! GNUstep property lists in text (OpenStep) format, the format of the
//! files in Window Maker's `~/GNUstep/Defaults`:
//! `{ Key = value; }`, `( a, b )`, quoted or bare strings,
//! data `<0fbd>`, comments `//` and `/* */`.
//!
//! Role in the whole: this module only serves the import of Window Maker's
//! settings ([`crate::wmaker`]). It turns the text of a GNUstep file into
//! a tree of [`Plist`] values, which `wmaker.rs` then walks to derive KDL
//! configuration from it. The writing side ([`write`]) serves the export
//! towards Window Maker ([`crate::wmexport`]): it turns a [`Plist`] tree
//! back into OpenStep text, with the exact mirror of the parser's rules
//! so that anything parsed and written parses back unchanged.
//!
//! Structure: a hand-written "recursive descent" parser. One function per
//! kind of value (dictionary, array, string, data); each one reads its
//! value and, for containers, calls `Parser::value` again on every
//! element. No external library is needed.
//!
//! Rust notions met here:
//! - an `enum` carrying data (each [`Plist`] variant holds its own value)
//!   and `match` to tell them apart;
//! - `Option<T>` (a value or nothing) and `Result<T, E>` (a value or an
//!   error), with the `?` operator that propagates the error to the caller;
//! - implementing standard traits (`Display`, `Error`) so that the error
//!   can be displayed and combined with the project's other errors;
//! - closures (`|x| …`) and iterator chains.

use std::fmt;

/// A property list value: the tree produced by [`parse`].
///
/// In Rust, an `enum` is a "sum" type: a `Plist` value is exactly one of
/// these four variants, each with its own data. The OpenStep format has
/// neither numbers nor booleans: `Yes`, `30` or `"0,1"` are all strings,
/// which the caller interprets (see
/// [`Plist::bool_of`]).
///
/// `#[derive(...)]` asks the compiler to write common implementations
/// automatically: `Debug` (debug display), `Clone` (explicit deep copy)
/// and `PartialEq` (`==` comparison, used by the
/// tests).
#[derive(Debug, Clone, PartialEq)]
pub enum Plist {
    /// String, quoted or bare in the file.
    String(String),
    /// Array `( a, b, … )`. The type is recursive: a `Vec` (dynamic
    /// array) of other `Plist` values.
    Array(Vec<Plist>),
    /// Pairs in file order.
    ///
    /// A `Vec` of pairs rather than a hash table: the order is preserved
    /// and the files are small, so a linear search is enough.
    Dict(Vec<(String, Plist)>),
    /// Binary data `<0fbd …>`, already converted to bytes.
    Data(Vec<u8>),
}

// `impl` block: the methods attached to the `Plist` type. They are lenient
// accessors: they return `None` (or `false`) when the value does not have
// the expected shape, which lets `wmaker.rs` chain accesses
// (`p.get("Dock")?.get("Applications")…`) without handling every error
// case: a missing or malformed setting is simply ignored.
impl Plist {
    /// Contents of the string, or `None` if the value is not a string.
    ///
    /// `&self`: the method borrows the value for reading, without taking it.
    /// The returned `&str` is itself a borrow of the contained string: no
    /// copy, and the compiler checks that it does not outlive `self`.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Plist::String(s) => Some(s),
            _ => None,
        }
    }

    /// Elements of the array, or `None` if the value is not an array.
    /// `&[Plist]` is a "slice": a borrowed view over the `Vec`.
    pub fn as_array(&self) -> Option<&[Plist]> {
        match self {
            Plist::Array(a) => Some(a),
            _ => None,
        }
    }

    /// Value of the key `key` of a dictionary (the last one if repeated).
    ///
    /// Iterator chain: the pairs are walked backwards (`rev`), the first
    /// one whose key matches is kept (`find`), then only its value is
    /// retained (`map`). The closure `|(k, _)| k == key` destructures each
    /// pair; `_` ignores the unneeded part.
    pub fn get(&self, key: &str) -> Option<&Plist> {
        match self {
            Plist::Dict(d) => d.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// String of the key `key`.
    ///
    /// `and_then` chains two operations that can each fail: if `get`
    /// gives `None`, the result is `None` without calling `as_str`.
    pub fn str_of(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Plist::as_str)
    }

    /// Window Maker-style boolean: `Yes`, `YES`, `y`, `true`, `1`.
    ///
    /// Any other value, or a missing key, counts as `false`. The `matches!`
    /// macro tests whether a value matches a pattern; `|` separates the
    /// alternatives there.
    pub fn bool_of(&self, key: &str) -> bool {
        self.str_of(key)
            .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "yes" | "y" | "true" | "1"))
    }
}

/// Parse error: where (line) and what (message in French).
///
/// `wmaker.rs` converts it into `ConfigError::Invalid`, prefixing the name
/// of the offending GNUstep file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlistError {
    /// Line (starting from 1).
    pub line: usize,
    /// Description of what was expected or of what was found.
    pub message: String,
}

// A trait is an interface: a set of methods that a type promises to
// provide. `impl fmt::Display for PlistError` gives the error its
// readable text (used by `to_string()` and `{}` in `format!`).
impl fmt::Display for PlistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

// `Error` is the common trait of errors in Rust; its methods have default
// implementations, hence the empty block. Declaring it is enough for
// `PlistError` to travel like any other error.
impl std::error::Error for PlistError {}

/// Parses a property list (a single value, possibly followed by
/// whitespace and comments).
///
/// Public entry point of the module, called by `wmaker.rs` for each file
/// of `~/GNUstep/Defaults`. A complete value is read, then we check that
/// nothing but whitespace remains: a text that goes on after the value is
/// probably a malformed file.
///
/// `?` after `p.value()`: if parsing fails, the function stops and
/// returns the error as is; otherwise we get the value.
pub fn parse(text: &str) -> Result<Plist, PlistError> {
    let mut p = Parser {
        chars: text.chars().collect(),
        pos: 0,
        depth: 0,
    };
    let value = p.value()?;
    p.skip();
    if p.pos < p.chars.len() {
        return Err(p.error("extra text after the value"));
    }
    Ok(value)
}

/// Parser state: the text and the current read position.
///
/// The text is first split into a `Vec<char>`: in Rust a `String` is
/// UTF-8 and cannot be indexed by character (a character may take several
/// bytes). With an array of `char`, `pos` designates a character and
/// looking ahead (`pos + 1`) is simple. Without `pub`, this type stays
/// private to the module: only [`parse`] is visible from outside.
struct Parser {
    chars: Vec<char>,
    pos: usize,
    /// Current nesting depth (dictionaries inside arrays inside…). Bounded:
    /// the parser recurses once per level, and the input may be hostile (a
    /// menu printed by a pipe program, a hand-edited Window Maker file) —
    /// an unbounded recursion would exhaust the stack and kill the process.
    depth: usize,
}

/// Deepest nesting the parser accepts. Window Maker settings never go past
/// a handful of levels; a menu may nest a few more. Well below the stack.
const MAX_DEPTH: usize = 100;

/// Characters allowed in an unquoted string.
fn bare(c: char) -> bool {
    c.is_alphanumeric() || "_$+/:.-#".contains(c)
}

// Reading methods. Common convention: each method starts where `pos` is,
// consumes its construct and leaves `pos` just after it.
// `&mut self`: the method borrows the parser mutably, in order to advance.
impl Parser {
    /// Builds an error located at the current position.
    ///
    /// The line is not tracked during parsing: it is recomputed here by
    /// counting the line breaks already read, which only costs something
    /// when an error occurs. `impl Into<String>` accepts a literal `&str`
    /// as well as a `String` already built by `format!`.
    fn error(&self, message: impl Into<String>) -> PlistError {
        let line = 1 + self.chars[..self.pos.min(self.chars.len())]
            .iter()
            .filter(|&&c| c == '\n')
            .count();
        PlistError {
            line,
            message: message.into(),
        }
    }

    /// Current character without advancing; `None` at the end of the text.
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    /// Whitespace and comments.
    ///
    /// Called before each token: whitespace and comments can appear
    /// anywhere between two tokens. The pair (current character, next
    /// character) is examined in a single `match`; the guard
    /// `if c.is_whitespace()` refines a pattern with a condition.
    fn skip(&mut self) {
        loop {
            match (self.peek(), self.chars.get(self.pos + 1)) {
                (Some(c), _) if c.is_whitespace() => self.pos += 1,
                // `//` comment: up to the end of the line.
                (Some('/'), Some('/')) => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.pos += 1;
                    }
                }
                // `/* */` comment: up to the `*/`, or up to the end of the
                // text if it is not closed (without an error).
                (Some('/'), Some('*')) => {
                    self.pos += 2;
                    while self.pos < self.chars.len()
                        && !(self.chars[self.pos] == '*'
                            && self.chars.get(self.pos + 1) == Some(&'/'))
                    {
                        self.pos += 1;
                    }
                    self.pos = (self.pos + 2).min(self.chars.len());
                }
                _ => return,
            }
        }
    }

    /// Consumes the character `c` (after whitespace), or returns an error.
    /// `Result<(), _>`: on success there is nothing to return, `()` is
    /// the empty type.
    fn expect(&mut self, c: char) -> Result<(), PlistError> {
        self.skip();
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error(format!("\"{c}\" expected")))
        }
    }

    /// Reads any value.
    ///
    /// Dispatches on the first character: each kind of value has its
    /// opening delimiter (`{`, `(`, `<`, `"`), except the bare string,
    /// recognised by its allowed characters. `self.quoted().map(Plist::String)`
    /// wraps the string read in the `Plist::String` variant if parsing succeeds.
    fn value(&mut self) -> Result<Plist, PlistError> {
        // The depth check happens before recursing, and the counter is
        // restored even when the value fails to parse (`?` inside).
        if self.depth >= MAX_DEPTH {
            return Err(self.error("nesting too deep"));
        }
        self.depth += 1;
        let result = self.value_unchecked();
        self.depth -= 1;
        result
    }

    /// Body of [`Self::value`], called with the depth already incremented.
    fn value_unchecked(&mut self) -> Result<Plist, PlistError> {
        self.skip();
        match self.peek() {
            Some('{') => self.dict(),
            Some('(') => self.array(),
            Some('<') => self.data(),
            Some('"') => self.quoted().map(Plist::String),
            Some(c) if bare(c) => Ok(Plist::String(self.bare())),
            Some(c) => Err(self.error(format!("unexpected character \"{c}\""))),
            None => Err(self.error("value expected, end of text")),
        }
    }

    /// Unquoted string: the longest run of allowed characters. The first
    /// character has already been checked by the caller.
    fn bare(&mut self) -> String {
        let start = self.pos;
        while self.peek().is_some_and(bare) {
            self.pos += 1;
        }
        self.chars[start..self.pos].iter().collect()
    }

    /// Quoted string, with its escapes.
    ///
    /// Window Maker writes non-ASCII characters as UTF-8 bytes in octal
    /// (`\303\251` for "é"). Those bytes only make sense together: we
    /// therefore accumulate bytes, and the conversion to text only happens
    /// at the closing quote. `from_utf8_lossy` replaces an invalid
    /// sequence with `�` rather than failing.
    fn quoted(&mut self) -> Result<String, PlistError> {
        // The opening quote, already seen by the caller.
        self.pos += 1;
        // Bytes: an octal escape (`\303\251`) is one UTF-8 byte.
        let mut out: Vec<u8> = Vec::new();
        // Closure (anonymous function) that appends a UTF-8 encoded
        // character to the buffer. It receives `out` as a parameter rather
        // than capturing it: otherwise it would borrow it permanently and
        // the loop could no longer write to it directly (`out.push`).
        let push = |out: &mut Vec<u8>, c: char| {
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes())
        };
        loop {
            // `let … else`: if the pattern does not match (end of text),
            // the `else` branch must leave the function.
            let Some(c) = self.peek() else {
                return Err(self.error("missing closing quote"));
            };
            self.pos += 1;
            match c {
                '"' => return Ok(String::from_utf8_lossy(&out).into_owned()),
                // Escapes: the C ones, `\U` followed by 4 hexadecimal
                // digits (Unicode code point), octal with 1 to 3 digits
                // (one byte), otherwise the character itself (`\"`,
                // `\\`). Invalid sequences are ignored without an error.
                '\\' => {
                    let Some(e) = self.peek() else {
                        return Err(self.error("incomplete escape"));
                    };
                    self.pos += 1;
                    match e {
                        'n' => out.push(b'\n'),
                        't' => out.push(b'\t'),
                        'r' => out.push(b'\r'),
                        'a' => out.push(7),
                        'b' => out.push(8),
                        'f' => out.push(12),
                        'v' => out.push(11),
                        'U' => {
                            let hex: String = self.chars[self.pos..]
                                .iter()
                                .take(4)
                                .take_while(|c| c.is_ascii_hexdigit())
                                .collect();
                            self.pos += hex.len();
                            if let Some(c) =
                                u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                            {
                                push(&mut out, c);
                            }
                        }
                        '0'..='7' => {
                            let mut oct = String::from(e);
                            while oct.len() < 3 && self.peek().is_some_and(|c| c.is_digit(8)) {
                                oct.push(self.chars[self.pos]);
                                self.pos += 1;
                            }
                            if let Ok(b) = u8::from_str_radix(&oct, 8) {
                                out.push(b);
                            }
                        }
                        other => push(&mut out, other),
                    }
                }
                c => push(&mut out, c),
            }
        }
    }

    /// Dictionary key: a string, quoted or not.
    fn key(&mut self) -> Result<String, PlistError> {
        self.skip();
        match self.peek() {
            Some('"') => self.quoted(),
            Some(c) if bare(c) => Ok(self.bare()),
            _ => Err(self.error("key expected")),
        }
    }

    /// Dictionary `{ key = value; … }`.
    ///
    /// On each iteration: end of the dictionary (`}`), otherwise a
    /// `key = value` pair followed by `;`. The call to `self.value()` is
    /// recursive: the value can itself be a dictionary or an array.
    fn dict(&mut self) -> Result<Plist, PlistError> {
        self.pos += 1;
        let mut pairs = Vec::new();
        loop {
            self.skip();
            if self.peek() == Some('}') {
                self.pos += 1;
                return Ok(Plist::Dict(pairs));
            }
            let key = self.key()?;
            self.expect('=')?;
            let value = self.value()?;
            pairs.push((key, value));
            self.skip();
            match self.peek() {
                Some(';') => self.pos += 1,
                // The last ";" is sometimes omitted.
                Some('}') => {}
                _ => return Err(self.error("\";\" expected")),
            }
        }
    }

    /// Array `( a, b, … )`. Same scheme as [`Parser::dict`], with `,` as
    /// the separator; a trailing comma before `)` is accepted.
    fn array(&mut self) -> Result<Plist, PlistError> {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip();
            if self.peek() == Some(')') {
                self.pos += 1;
                return Ok(Plist::Array(items));
            }
            items.push(self.value()?);
            self.skip();
            match self.peek() {
                Some(',') => self.pos += 1,
                Some(')') => {}
                _ => return Err(self.error("\",\" or \")\" expected")),
            }
        }
    }

    /// Data `<0fbd 77>`: hexadecimal digits, whitespace allowed.
    ///
    /// Step 1: collect the digits up to the `>`, skipping whitespace.
    /// Step 2: convert them two by two into bytes.
    fn data(&mut self) -> Result<Plist, PlistError> {
        self.pos += 1;
        let mut hex = String::new();
        loop {
            match self.peek() {
                Some('>') => {
                    self.pos += 1;
                    break;
                }
                Some(c) if c.is_ascii_hexdigit() => hex.push(c),
                Some(c) if c.is_whitespace() => {}
                _ => return Err(self.error("invalid hexadecimal data")),
            }
            self.pos += 1;
        }
        if hex.len() % 2 != 0 {
            return Err(self.error("odd number of hexadecimal digits"));
        }
        // Indices 0, 2, 4…; each slice `hex[i..i + 2]` is one byte.
        // `collect()` gathers everything into the `Vec<u8>` expected by
        // `Plist::Data` (the target type is inferred by the compiler).
        let bytes = (0..hex.len())
            .step_by(2)
            .filter_map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
            .collect();
        Ok(Plist::Data(bytes))
    }
}

// --- Writing -----------------------------------------------------------------

/// Writes a plist back to OpenStep text: the reverse of [`parse`].
///
/// Public entry point of the writing side, used by the Window Maker
/// export ([`crate::wmexport`]). Layout: a dictionary or an array whose
/// elements are all strings or data stays on one line (`{ A = 1; }`,
/// `( a, b )`); the others are written one element per line, like Window
/// Maker's own files. Both shapes parse back identically.
///
/// The pair (`parse`, `write`) is a round trip: for every `Plist` value,
/// `parse(&write(&v))` gives back `v` — the tests check it.
pub fn write(value: &Plist) -> String {
    let mut out = String::new();
    write_value(value, 0, &mut out);
    out
}

/// Can `value` be written on one line? Strings and data always; a
/// container too when every element inside is itself flat. The `all`
/// iterator method stops at the first element that fails.
fn flat(value: &Plist) -> bool {
    match value {
        Plist::String(_) | Plist::Data(_) => true,
        Plist::Array(items) => items.iter().all(flat),
        Plist::Dict(pairs) => pairs.iter().all(|(_, v)| flat(v)),
    }
}

/// Writes `value` at indentation level `indent` (two spaces per level)
/// into `out`.
///
/// The recursive twin of `Parser::value`: one arm per kind of value, and
/// for the containers two arms each — the guard `if flat(value)` selects
/// the one-line shape, the fall-through arm the multi-line one.
fn write_value(value: &Plist, indent: usize, out: &mut String) {
    match value {
        Plist::String(s) => out.push_str(&write_string(s)),
        Plist::Data(bytes) => {
            out.push('<');
            for (i, b) in bytes.iter().enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                out.push_str(&format!("{b:02x}"));
            }
            out.push('>');
        }
        Plist::Array(items) if flat(value) => {
            out.push_str("( ");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_value(item, indent, out);
            }
            out.push_str(" )");
        }
        Plist::Array(items) => {
            out.push_str("(\n");
            for item in items {
                out.push_str(&"  ".repeat(indent + 1));
                write_value(item, indent + 1, out);
                out.push_str(",\n");
            }
            out.push_str(&"  ".repeat(indent));
            out.push(')');
        }
        Plist::Dict(pairs) if flat(value) => {
            out.push_str("{ ");
            for (k, v) in pairs {
                out.push_str(&write_string(k));
                out.push_str(" = ");
                write_value(v, indent, out);
                out.push_str("; ");
            }
            out.push('}');
        }
        Plist::Dict(pairs) => {
            out.push_str("{\n");
            for (k, v) in pairs {
                out.push_str(&"  ".repeat(indent + 1));
                out.push_str(&write_string(k));
                out.push_str(" = ");
                write_value(v, indent + 1, out);
                out.push_str(";\n");
            }
            out.push_str(&"  ".repeat(indent));
            out.push('}');
        }
    }
}

/// Text of a string: bare (without quotes) when it is not empty and all
/// its characters are allowed bare, quoted with escapes otherwise — the
/// exact mirror of the parser's rules, so that the round trip holds.
///
/// The escapes are the ones `Parser::quoted` understands: `\"`, `\\`,
/// `\n`, `\t`, `\r`, and `\U00e9`-style for the other control characters
/// (a character is "control" when it is invisible and non-printable).
fn write_string(s: &str) -> String {
    if !s.is_empty() && s.chars().all(bare) {
        return s.to_owned();
    }
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\U{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// Unit tests. `#[cfg(test)]`: this module is compiled only by
// `cargo test`, never into the shipped program. `use super::*` imports the
// whole parent module, private items included (`Parser`). Each function
// marked `#[test]` runs separately; it fails if an `assert!` or an
// `unwrap()` fails.
#[cfg(test)]
mod tests {
    use super::*;

    /// A hostile nesting depth is refused with an error, not a stack
    /// overflow: a pipe-menu program (or a hand-edited Window Maker file)
    /// may carry deeply nested structures.
    #[test]
    fn too_deep_nesting_is_an_error() {
        // Just below the limit: accepted.
        let shallow = format!(
            "{}1{}",
            "(".repeat(MAX_DEPTH - 1),
            ")".repeat(MAX_DEPTH - 1)
        );
        assert!(parse(&shallow).is_ok());
        // Just above: refused.
        let deep = format!(
            "{}1{}",
            "(".repeat(MAX_DEPTH + 1),
            ")".repeat(MAX_DEPTH + 1)
        );
        let err = parse(&deep).unwrap_err();
        assert!(err.to_string().contains("nesting too deep"), "{err}");
        // Same through dictionaries.
        let dicts = "{ a = ".repeat(MAX_DEPTH + 1) + "1" + &"; }".repeat(MAX_DEPTH + 1);
        assert!(parse(&dicts).is_err());
    }

    /// Realistic excerpt of a `WMState`: nested dictionaries, arrays, bare    /// Realistic excerpt of a `WMState`: nested dictionaries, arrays, bare
    /// and quoted strings, final `;` omitted, tabs, a `/* */` comment and
    /// binary data. The `r###"…"###` is a "raw" string: neither `\` nor `"`
    /// is interpreted in it.
    #[test]
    fn window_maker_state() {
        let text = r###"{
  Dock = {
    Applications = (
      {
        Command = "#wprefs#";
        Name = Logo.WMDock;
        Position = "0,0";
        Lock = Yes;
      },
      {
	Command = xterm;
	Name = xterm.XTerm;
	AutoLaunch = No;
	Position = "0,1";
      }
    );
    Position = "-64,0";
  };
  /* bureaux */
  Workspaces = ( { Name = "Main"; Clip = { Applications = (); }; } );
  Data = <0fbd 77>;
}"###;
        let p = parse(text).unwrap();
        let apps = p.get("Dock").unwrap().get("Applications").unwrap();
        let apps = apps.as_array().unwrap();
        assert_eq!(apps[1].str_of("Command"), Some("xterm"));
        assert_eq!(apps[1].str_of("Name"), Some("xterm.XTerm"));
        assert!(apps[0].bool_of("Lock"));
        assert!(!apps[1].bool_of("AutoLaunch"));
        let ws = p.get("Workspaces").unwrap().as_array().unwrap();
        assert_eq!(ws[0].str_of("Name"), Some("Main"));
        assert_eq!(p.get("Data"), Some(&Plist::Data(vec![0x0f, 0xbd, 0x77])));
    }

    /// Format of a `WMRootMenu` (nested arrays, trailing comma, `//`
    /// comment), escapes in strings, errors (unclosed value, extra text)
    /// and decoding of UTF-8 bytes in octal as well as of `\U00e9`: both
    /// must give "é".
    #[test]
    fn menus_and_strings() {
        let p = parse(
            r###"("Applications", // racine
  ("Terminal X", EXEC, "xterm -sb"),
  ("Charge", SHORTCUT, "Mod1+L", SHEXEC, "xload || \"x\"\n"),
  ("Sous", ("Quitter", EXIT)), )"###,
        )
        .unwrap();
        let items = p.as_array().unwrap();
        assert_eq!(items[0].as_str(), Some("Applications"));
        let charge = items[2].as_array().unwrap();
        assert_eq!(charge[4].as_str(), Some("xload || \"x\"\n"));
        assert!(items[3].as_array().unwrap()[1].as_array().is_some());
        assert!(parse("{ A = 1 ").is_err());
        assert_eq!(parse("( a, b ) x").unwrap_err().line, 1);
        assert_eq!(
            parse(r###""\303\251t\U00e9""###).unwrap(),
            Plist::String("été".into())
        );
    }
    /// The writing side: anything parsed is written back and parses again
    /// identically (round trip), bare strings stay bare, and quoting and
    /// escapes come out as the parser expects them.
    #[test]
    fn written_plists_parse_back() {
        let text = r###"{ Name = "xterm.XTerm"; Position = "0,1"; Lock = Yes;
  Cmd = "sh -c \"a b\""; Data = <0fbd 77>; List = ( a, "b c", () ); }"###;
        let p = parse(text).unwrap();
        assert_eq!(parse(&write(&p)).unwrap(), p);
        assert_eq!(write(&Plist::String("xterm".into())), "xterm");
        assert_eq!(write(&Plist::String("a b".into())), "\"a b\"");
        assert_eq!(write(&Plist::String("q\"q".into())), "\"q\\\"q\"");
    }
}
