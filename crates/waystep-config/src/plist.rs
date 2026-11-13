// SPDX-License-Identifier: GPL-3.0-or-later
//! Listes de propriétés GNUstep au format texte (OpenStep), celui des
//! fichiers de `~/GNUstep/Defaults` de Window Maker :
//! `{ Clé = valeur; }`, `( a, b )`, chaînes entre guillemets ou nues,
//! données `<0fbd>`, commentaires `//` et `/* */`.

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Plist {
    String(String),
    Array(Vec<Plist>),
    /// Paires dans l'ordre du fichier.
    Dict(Vec<(String, Plist)>),
    Data(Vec<u8>),
}

impl Plist {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Plist::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Plist]> {
        match self {
            Plist::Array(a) => Some(a),
            _ => None,
        }
    }

    /// Valeur de la clé `key` d'un dictionnaire (la dernière si répétée).
    pub fn get(&self, key: &str) -> Option<&Plist> {
        match self {
            Plist::Dict(d) => d.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Chaîne de la clé `key`.
    pub fn str_of(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Plist::as_str)
    }

    /// Booléen à la Window Maker : `Yes`, `YES`, `y`, `true`, `1`.
    pub fn bool_of(&self, key: &str) -> bool {
        self.str_of(key)
            .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "yes" | "y" | "true" | "1"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlistError {
    /// Ligne (à partir de 1).
    pub line: usize,
    pub message: String,
}

impl fmt::Display for PlistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ligne {} : {}", self.line, self.message)
    }
}

impl std::error::Error for PlistError {}

/// Lit une liste de propriétés (une seule valeur, éventuellement suivie
/// d'espaces et de commentaires).
pub fn parse(text: &str) -> Result<Plist, PlistError> {
    let mut p = Parser {
        chars: text.chars().collect(),
        pos: 0,
    };
    let value = p.value()?;
    p.skip();
    if p.pos < p.chars.len() {
        return Err(p.error("texte en trop après la valeur"));
    }
    Ok(value)
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

/// Caractères permis dans une chaîne sans guillemets.
fn bare(c: char) -> bool {
    c.is_alphanumeric() || "_$+/:.-#".contains(c)
}

impl Parser {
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

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    /// Espaces et commentaires.
    fn skip(&mut self) {
        loop {
            match (self.peek(), self.chars.get(self.pos + 1)) {
                (Some(c), _) if c.is_whitespace() => self.pos += 1,
                (Some('/'), Some('/')) => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.pos += 1;
                    }
                }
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

    fn expect(&mut self, c: char) -> Result<(), PlistError> {
        self.skip();
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error(format!("« {c} » attendu")))
        }
    }

    fn value(&mut self) -> Result<Plist, PlistError> {
        self.skip();
        match self.peek() {
            Some('{') => self.dict(),
            Some('(') => self.array(),
            Some('<') => self.data(),
            Some('"') => self.quoted().map(Plist::String),
            Some(c) if bare(c) => Ok(Plist::String(self.bare())),
            Some(c) => Err(self.error(format!("caractère inattendu « {c} »"))),
            None => Err(self.error("valeur attendue, fin du texte")),
        }
    }

    fn bare(&mut self) -> String {
        let start = self.pos;
        while self.peek().is_some_and(bare) {
            self.pos += 1;
        }
        self.chars[start..self.pos].iter().collect()
    }

    fn quoted(&mut self) -> Result<String, PlistError> {
        self.pos += 1;
        // Octets : un échappement octal (`\303\251`) est un octet UTF-8.
        let mut out: Vec<u8> = Vec::new();
        let push = |out: &mut Vec<u8>, c: char| {
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes())
        };
        loop {
            let Some(c) = self.peek() else {
                return Err(self.error("guillemet fermant manquant"));
            };
            self.pos += 1;
            match c {
                '"' => return Ok(String::from_utf8_lossy(&out).into_owned()),
                '\\' => {
                    let Some(e) = self.peek() else {
                        return Err(self.error("échappement incomplet"));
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

    fn key(&mut self) -> Result<String, PlistError> {
        self.skip();
        match self.peek() {
            Some('"') => self.quoted(),
            Some(c) if bare(c) => Ok(self.bare()),
            _ => Err(self.error("clé attendue")),
        }
    }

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
                // Le dernier « ; » est parfois omis.
                Some('}') => {}
                _ => return Err(self.error("« ; » attendu")),
            }
        }
    }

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
                _ => return Err(self.error("« , » ou « ) » attendu")),
            }
        }
    }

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
                _ => return Err(self.error("données hexadécimales invalides")),
            }
            self.pos += 1;
        }
        if hex.len() % 2 != 0 {
            return Err(self.error("nombre impair de chiffres hexadécimaux"));
        }
        let bytes = (0..hex.len())
            .step_by(2)
            .filter_map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
            .collect();
        Ok(Plist::Data(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
