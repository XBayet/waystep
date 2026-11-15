// SPDX-License-Identifier: GPL-3.0-or-later
//! Listes de propriétés GNUstep au format texte (OpenStep), celui des
//! fichiers de `~/GNUstep/Defaults` de Window Maker :
//! `{ Clé = valeur; }`, `( a, b )`, chaînes entre guillemets ou nues,
//! données `<0fbd>`, commentaires `//` et `/* */`.
//!
//! Rôle dans l'ensemble : ce module ne sert qu'à l'import des réglages de
//! Window Maker ([`crate::wmaker`]). Il transforme le texte d'un fichier
//! GNUstep en un arbre de valeurs [`Plist`], que `wmaker.rs` parcourt
//! ensuite pour en tirer de la configuration KDL. Il n'écrit jamais de
//! plist : Waystep lit les fichiers de Window Maker, sans les modifier.
//!
//! Structure : un analyseur « à descente récursive » écrit à la main. Une
//! fonction par sorte de valeur (dictionnaire, tableau, chaîne, données) ;
//! chacune lit sa valeur et, pour les conteneurs, rappelle `Parser::value`
//! sur chaque élément. Aucune bibliothèque externe n'est nécessaire.
//!
//! Notions Rust rencontrées ici :
//! - `enum` portant des données (chaque variante de [`Plist`] contient sa
//!   propre valeur) et `match` pour les distinguer ;
//! - `Option<T>` (une valeur ou rien) et `Result<T, E>` (une valeur ou une
//!   erreur), avec l'opérateur `?` qui propage l'erreur à l'appelant ;
//! - implémentation de traits standard (`Display`, `Error`) pour que
//!   l'erreur s'affiche et se combine avec les autres erreurs du projet ;
//! - fermetures (`|x| …`) et itérateurs chaînés.

use std::fmt;

/// Une valeur de liste de propriétés : l'arbre produit par [`parse`].
///
/// En Rust, un `enum` est un type « somme » : une valeur `Plist` est
/// exactement l'une de ces quatre variantes, chacune avec ses données. Le
/// format OpenStep n'a pas de nombres ni de booléens : `Yes`, `30` ou
/// `"0,1"` sont tous des chaînes, que l'appelant interprète (voir
/// [`Plist::bool_of`]).
///
/// `#[derive(...)]` demande au compilateur d'écrire automatiquement des
/// implémentations courantes : `Debug` (affichage de débogage), `Clone`
/// (copie profonde explicite) et `PartialEq` (comparaison `==`, utilisée
/// par les tests).
#[derive(Debug, Clone, PartialEq)]
pub enum Plist {
    /// Chaîne, entre guillemets ou nue dans le fichier.
    String(String),
    /// Tableau `( a, b, … )`. Le type est récursif : un `Vec` (tableau
    /// dynamique) d'autres `Plist`.
    Array(Vec<Plist>),
    /// Paires dans l'ordre du fichier.
    ///
    /// Un `Vec` de couples plutôt qu'une table de hachage : l'ordre est
    /// conservé et les fichiers sont petits, une recherche linéaire suffit.
    Dict(Vec<(String, Plist)>),
    /// Données binaires `<0fbd …>`, déjà converties en octets.
    Data(Vec<u8>),
}

// Bloc `impl` : les méthodes attachées au type `Plist`. Ce sont des
// accesseurs tolérants : ils renvoient `None` (ou `false`) quand la valeur
// n'a pas la forme attendue, ce qui permet à `wmaker.rs` d'enchaîner les
// accès (`p.get("Dock")?.get("Applications")…`) sans gérer chaque cas
// d'erreur : un réglage absent ou mal formé est simplement ignoré.
impl Plist {
    /// Contenu de la chaîne, ou `None` si la valeur n'est pas une chaîne.
    ///
    /// `&self` : la méthode emprunte la valeur en lecture, sans la prendre.
    /// Le `&str` renvoyé est lui-même un emprunt de la chaîne contenue : pas
    /// de copie, et le compilateur vérifie qu'il ne survit pas à `self`.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Plist::String(s) => Some(s),
            _ => None,
        }
    }

    /// Éléments du tableau, ou `None` si la valeur n'est pas un tableau.
    /// `&[Plist]` est une « tranche » : une vue empruntée sur le `Vec`.
    pub fn as_array(&self) -> Option<&[Plist]> {
        match self {
            Plist::Array(a) => Some(a),
            _ => None,
        }
    }

    /// Valeur de la clé `key` d'un dictionnaire (la dernière si répétée).
    ///
    /// Itérateur chaîné : on parcourt les paires à l'envers (`rev`), on
    /// garde la première dont la clé correspond (`find`), puis on n'en
    /// retient que la valeur (`map`). La fermeture `|(k, _)| k == key`
    /// déstructure chaque couple ; `_` ignore la partie inutile.
    pub fn get(&self, key: &str) -> Option<&Plist> {
        match self {
            Plist::Dict(d) => d.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Chaîne de la clé `key`.
    ///
    /// `and_then` enchaîne deux opérations qui peuvent chacune échouer :
    /// si `get` donne `None`, le résultat est `None` sans appeler `as_str`.
    pub fn str_of(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(Plist::as_str)
    }

    /// Booléen à la Window Maker : `Yes`, `YES`, `y`, `true`, `1`.
    ///
    /// Toute autre valeur, ou une clé absente, vaut `false`. La macro
    /// `matches!` teste si une valeur correspond à un motif ; `|` y sépare
    /// les alternatives.
    pub fn bool_of(&self, key: &str) -> bool {
        self.str_of(key)
            .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "yes" | "y" | "true" | "1"))
    }
}

/// Erreur de lecture : où (ligne) et quoi (message en français).
///
/// `wmaker.rs` la convertit en `ConfigError::Invalid` en préfixant le nom
/// du fichier GNUstep fautif.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlistError {
    /// Ligne (à partir de 1).
    pub line: usize,
    /// Description de ce qui était attendu ou de ce qui a été trouvé.
    pub message: String,
}

// Un trait est une interface : un ensemble de méthodes qu'un type promet de
// fournir. `impl fmt::Display for PlistError` donne à l'erreur son texte
// lisible (utilisé par `to_string()` et `{}` dans `format!`).
impl fmt::Display for PlistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ligne {} : {}", self.line, self.message)
    }
}

// `Error` est le trait commun des erreurs en Rust ; ses méthodes ont des
// implémentations par défaut, d'où le bloc vide. Il suffit de le déclarer
// pour que `PlistError` puisse circuler comme n'importe quelle erreur.
impl std::error::Error for PlistError {}

/// Lit une liste de propriétés (une seule valeur, éventuellement suivie
/// d'espaces et de commentaires).
///
/// Point d'entrée public du module, appelé par `wmaker.rs` pour chaque
/// fichier de `~/GNUstep/Defaults`. On lit une valeur complète, puis on
/// vérifie qu'il ne reste rien d'autre que des blancs : un texte qui
/// continue après la valeur est probablement un fichier mal formé.
///
/// `?` après `p.value()` : si la lecture échoue, la fonction s'arrête et
/// renvoie l'erreur telle quelle ; sinon on récupère la valeur.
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

/// État de l'analyseur : le texte et la position de lecture courante.
///
/// Le texte est d'abord découpé en `Vec<char>` : en Rust une `String` est
/// en UTF-8 et ne s'indexe pas par caractère (un caractère peut occuper
/// plusieurs octets). Avec un tableau de `char`, `pos` désigne un caractère
/// et l'on peut regarder en avant (`pos + 1`) simplement. Sans `pub`, ce
/// type reste privé au module : seul [`parse`] est visible de l'extérieur.
struct Parser {
    chars: Vec<char>,
    pos: usize,
}

/// Caractères permis dans une chaîne sans guillemets.
fn bare(c: char) -> bool {
    c.is_alphanumeric() || "_$+/:.-#".contains(c)
}

// Méthodes de lecture. Convention commune : chaque méthode commence là où
// se trouve `pos`, consomme sa construction et laisse `pos` juste après.
// `&mut self` : la méthode emprunte l'analyseur en écriture, pour avancer.
impl Parser {
    /// Construit une erreur située à la position courante.
    ///
    /// La ligne n'est pas suivie pendant la lecture : on la recalcule ici
    /// en comptant les retours à la ligne déjà lus, ce qui ne coûte que
    /// lorsqu'une erreur survient. `impl Into<String>` accepte aussi bien
    /// un `&str` littéral qu'une `String` déjà construite par `format!`.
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

    /// Caractère courant sans avancer ; `None` en fin de texte.
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    /// Espaces et commentaires.
    ///
    /// Appelée avant chaque élément lexical : les blancs et commentaires
    /// peuvent apparaître partout entre deux éléments. On examine le
    /// couple (caractère courant, caractère suivant) dans un seul `match` ;
    /// la garde `if c.is_whitespace()` affine un motif par une condition.
    fn skip(&mut self) {
        loop {
            match (self.peek(), self.chars.get(self.pos + 1)) {
                (Some(c), _) if c.is_whitespace() => self.pos += 1,
                // Commentaire `//` : jusqu'à la fin de la ligne.
                (Some('/'), Some('/')) => {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.pos += 1;
                    }
                }
                // Commentaire `/* */` : jusqu'au `*/`, ou jusqu'à la fin du
                // texte s'il n'est pas fermé (sans erreur).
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

    /// Consomme le caractère `c` (après les blancs), ou renvoie une erreur.
    /// `Result<(), _>` : en cas de succès il n'y a rien à rendre, `()` est
    /// le type vide.
    fn expect(&mut self, c: char) -> Result<(), PlistError> {
        self.skip();
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error(format!("« {c} » attendu")))
        }
    }

    /// Lit une valeur quelconque.
    ///
    /// Aiguillage sur le premier caractère : chaque sorte de valeur a son
    /// délimiteur ouvrant (`{`, `(`, `<`, `"`), sauf la chaîne nue, reconnue
    /// à ses caractères permis. `self.quoted().map(Plist::String)` emballe
    /// la chaîne lue dans la variante `Plist::String` si la lecture réussit.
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

    /// Chaîne sans guillemets : la plus longue suite de caractères permis.
    /// Le premier caractère a déjà été vérifié par l'appelant.
    fn bare(&mut self) -> String {
        let start = self.pos;
        while self.peek().is_some_and(bare) {
            self.pos += 1;
        }
        self.chars[start..self.pos].iter().collect()
    }

    /// Chaîne entre guillemets, avec ses échappements.
    ///
    /// Window Maker écrit les caractères non ASCII sous forme d'octets
    /// UTF-8 en octal (`\303\251` pour « é »). Ces octets n'ont de sens
    /// qu'ensemble : on accumule donc des octets, et la conversion en texte
    /// n'a lieu qu'au guillemet fermant. `from_utf8_lossy` remplace une
    /// séquence invalide par `�` plutôt que d'échouer.
    fn quoted(&mut self) -> Result<String, PlistError> {
        // Le guillemet ouvrant, déjà vu par l'appelant.
        self.pos += 1;
        // Octets : un échappement octal (`\303\251`) est un octet UTF-8.
        let mut out: Vec<u8> = Vec::new();
        // Fermeture (fonction anonyme) qui ajoute un caractère encodé en
        // UTF-8 au tampon. Elle reçoit `out` en paramètre plutôt que de le
        // capturer : sinon elle l'emprunterait en continu et la boucle ne
        // pourrait plus y écrire directement (`out.push`).
        let push = |out: &mut Vec<u8>, c: char| {
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes())
        };
        loop {
            // `let … else` : si le motif ne correspond pas (fin du texte),
            // la branche `else` doit quitter la fonction.
            let Some(c) = self.peek() else {
                return Err(self.error("guillemet fermant manquant"));
            };
            self.pos += 1;
            match c {
                '"' => return Ok(String::from_utf8_lossy(&out).into_owned()),
                // Échappements : ceux du C, `\U` suivi de 4 chiffres
                // hexadécimaux (point de code Unicode), octal sur 1 à 3
                // chiffres (un octet), sinon le caractère lui-même (`\"`,
                // `\\`). Les séquences invalides sont ignorées sans erreur.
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

    /// Clé de dictionnaire : une chaîne, avec ou sans guillemets.
    fn key(&mut self) -> Result<String, PlistError> {
        self.skip();
        match self.peek() {
            Some('"') => self.quoted(),
            Some(c) if bare(c) => Ok(self.bare()),
            _ => Err(self.error("clé attendue")),
        }
    }

    /// Dictionnaire `{ clé = valeur; … }`.
    ///
    /// À chaque tour : fin du dictionnaire (`}`), sinon une paire
    /// `clé = valeur` suivie de `;`. L'appel à `self.value()` est récursif :
    /// la valeur peut elle-même être un dictionnaire ou un tableau.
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

    /// Tableau `( a, b, … )`. Même schéma que [`Parser::dict`], avec `,`
    /// pour séparateur ; une virgule finale avant `)` est acceptée.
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

    /// Données `<0fbd 77>` : chiffres hexadécimaux, espaces permis.
    ///
    /// Étape 1 : on recueille les chiffres jusqu'au `>` en sautant les
    /// blancs. Étape 2 : on les convertit deux par deux en octets.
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
        // Indices 0, 2, 4… ; chaque tranche `hex[i..i + 2]` est un octet.
        // `collect()` rassemble le tout dans le `Vec<u8>` attendu par
        // `Plist::Data` (le type cible est déduit par le compilateur).
        let bytes = (0..hex.len())
            .step_by(2)
            .filter_map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
            .collect();
        Ok(Plist::Data(bytes))
    }
}

// Tests unitaires. `#[cfg(test)]` : ce module n'est compilé que par
// `cargo test`, jamais dans le programme livré. `use super::*` importe tout
// le module parent, y compris les éléments privés (`Parser`). Chaque
// fonction marquée `#[test]` est exécutée séparément ; elle échoue si un
// `assert!` ou un `unwrap()` échoue.
#[cfg(test)]
mod tests {
    use super::*;

    /// Extrait réaliste d'un `WMState` : dictionnaires imbriqués, tableaux,
    /// chaînes nues et entre guillemets, `;` final omis, tabulations,
    /// commentaire `/* */` et données binaires. Le `r###"…"###` est une
    /// chaîne « brute » : ni `\` ni `"` n'y sont interprétés.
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

    /// Format d'un `WMRootMenu` (tableaux imbriqués, virgule finale,
    /// commentaire `//`), échappements dans les chaînes, erreurs (valeur
    /// non fermée, texte en trop) et décodage des octets UTF-8 en octal
    /// comme de `\U00e9` : les deux doivent donner « é ».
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
