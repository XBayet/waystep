// SPDX-License-Identifier: GPL-3.0-or-later
//! Dispositions, variantes et options clavier connues de XKB
//! (`/usr/share/X11/xkb/rules/evdev.xml`).
//!
//! XKB est la bibliothèque qui décrit les claviers sous X11 comme sous
//! Wayland : une disposition (`fr`), éventuellement une variante (`oss`,
//! `bepo`) et des options (`compose:ralt`). Le compositeur transmet ce
//! choix aux clients Wayland ; l'outil de préférences doit seulement
//! proposer les valeurs possibles. Elles sont lues dans le registre XML
//! installé avec `xkeyboard-config`. Ce module sert la page « Clavier » de
//! `gui.rs` et la commande `list layouts` de `cli.rs`.
//!
//! Notions Rust rencontrées : `#[derive]`, durées de vie sur un type
//! emprunté (`Node<'a, 'i>`), bloc `impl` (méthodes associées à un type),
//! fermetures, `if let`, syntaxe de mise à jour de structure
//! (`..Default::default()`), chaînes brutes `r#"…"#` dans les tests.

use std::path::Path;

/// Emplacement standard du registre des claviers (`xkeyboard-config`).
pub const RULES: &str = "/usr/share/X11/xkb/rules/evdev.xml";

/// Variante d'une disposition (`oss`, `bepo`…) avec son libellé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    pub name: String,
    pub description: String,
}

/// Disposition clavier (`fr`, `us`…), son libellé et ses variantes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub name: String,
    pub description: String,
    pub variants: Vec<Variant>,
}

/// Option XKB (`compose:ralt`…) et le groupe auquel elle appartient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XkbOption {
    pub group: String,
    pub group_description: String,
    pub name: String,
    pub description: String,
}

/// Contenu utile du registre : toutes les dispositions (triées par
/// libellé) et toutes les options. `Default` permet d'obtenir un registre
/// vide quand le fichier est absent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Registry {
    pub layouts: Vec<Layout>,
    pub options: Vec<XkbOption>,
}

/// Premier enfant de `n` portant la balise `tag`.
///
/// Un `Node` de `roxmltree` est une vue empruntée sur le document analysé.
/// Les durées de vie `'a` et `'i` (document et texte source) indiquent que
/// le nœud renvoyé dépend des mêmes données que `n` : le compilateur
/// vérifie ainsi qu'on ne l'utilise pas après la libération du document.
fn child<'a, 'i>(n: roxmltree::Node<'a, 'i>, tag: &str) -> Option<roxmltree::Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name(tag))
}

/// Méthodes de `Registry`. Un bloc `impl Type` regroupe les fonctions
/// associées au type ; celles sans `self` (`load`, `parse`) s'appellent
/// comme des constructeurs : `Registry::load()`.
impl Registry {
    /// Registre du système, ou registre vide si le fichier est absent ou
    /// illisible : l'interface affiche alors des listes vides.
    pub fn load() -> Registry {
        Self::load_from(Path::new(RULES)).unwrap_or_default()
    }

    /// Lit et analyse un registre à un autre emplacement.
    pub fn load_from(path: &Path) -> Result<Registry, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text)
    }

    /// Analyse le XML du registre.
    ///
    /// Structure lue : `layoutList/layout/configItem/{name,description}`,
    /// `layout/variantList/variant/configItem/…`, puis
    /// `optionList/group/configItem/…` et `group/option/configItem/…`. Les
    /// dispositions sans nom sont ignorées.
    pub fn parse(xml: &str) -> Result<Registry, String> {
        // Étape 1 : analyse XML. Le fichier commence par une déclaration
        // `<!DOCTYPE …>`, refusée par défaut par `roxmltree` : on l'autorise.
        // `..Default::default()` remplit les autres champs avec leur valeur
        // par défaut.
        let doc = roxmltree::Document::parse_with_options(
            xml,
            roxmltree::ParsingOptions {
                allow_dtd: true,
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?;
        // Petite fonction locale (fermeture) : texte de l'enfant `tag` d'un
        // `configItem` éventuel, ou chaîne vide. `and_then` enchaîne des
        // étapes qui peuvent chacune ne rien donner.
        let text_of = |n: Option<roxmltree::Node>, tag: &str| {
            n.and_then(|n| child(n, tag))
                .and_then(|t| t.text())
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let mut reg = Registry::default();
        // Étape 2 : dispositions et leurs variantes. `if let` exécute le
        // bloc seulement si `child` a trouvé une `variantList`.
        for layout in doc.descendants().filter(|n| n.has_tag_name("layout")) {
            let ci = child(layout, "configItem");
            let mut l = Layout {
                name: text_of(ci, "name"),
                description: text_of(ci, "description"),
                variants: Vec::new(),
            };
            if let Some(list) = child(layout, "variantList") {
                for v in list.children().filter(|n| n.has_tag_name("variant")) {
                    let ci = child(v, "configItem");
                    l.variants.push(Variant {
                        name: text_of(ci, "name"),
                        description: text_of(ci, "description"),
                    });
                }
            }
            if !l.name.is_empty() {
                reg.layouts.push(l);
            }
        }
        // Étape 3 : options, rattachées à leur groupe. Le nom et le libellé
        // du groupe sont copiés (`clone`) dans chaque option, chaque
        // `XkbOption` possédant ses propres chaînes.
        for group in doc.descendants().filter(|n| n.has_tag_name("group")) {
            let gci = child(group, "configItem");
            let (gname, gdesc) = (text_of(gci, "name"), text_of(gci, "description"));
            for o in group.children().filter(|n| n.has_tag_name("option")) {
                let ci = child(o, "configItem");
                reg.options.push(XkbOption {
                    group: gname.clone(),
                    group_description: gdesc.clone(),
                    name: text_of(ci, "name"),
                    description: text_of(ci, "description"),
                });
            }
        }
        // Étape 4 : tri des dispositions par libellé, sans tenir compte de
        // la casse, pour une liste lisible dans l'interface.
        reg.layouts.sort_by_key(|l| l.description.to_lowercase());
        Ok(reg)
    }

    /// Disposition de code `name`, si elle existe. Le résultat emprunte le
    /// registre (`Option<&Layout>`) au lieu d'en copier le contenu.
    pub fn layout(&self, name: &str) -> Option<&Layout> {
        self.layouts.iter().find(|l| l.name == name)
    }
}

/// Groupes d'options proposés dans l'interface (les plus utiles).
///
/// `grp` : touche de changement de disposition ; `compose` : touche
/// Compose ; `ctrl` et `caps` : comportement de Ctrl et du verrouillage
/// majuscules.
pub const COMMON_GROUPS: [&str; 4] = ["grp", "compose", "ctrl", "caps"];

/// Tests de l'analyse du registre : sur un extrait écrit à la main, puis
/// sur le fichier du système s'il est installé.
#[cfg(test)]
mod tests {
    use super::*;

    /// Extrait minimal du registre. `r#"…"#` est une chaîne brute : les
    /// guillemets et barres obliques inverses y sont pris tels quels.
    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE xkbConfigRegistry SYSTEM "xkb.dtd">
<xkbConfigRegistry version="1.1">
  <layoutList>
    <layout>
      <configItem><name>fr</name><description>French</description></configItem>
      <variantList>
        <variant><configItem><name>oss</name><description>French (alt.)</description></configItem></variant>
        <variant><configItem><name>bepo</name><description>French (BEPO)</description></configItem></variant>
      </variantList>
    </layout>
    <layout>
      <configItem><name>us</name><description>English (US)</description></configItem>
    </layout>
  </layoutList>
  <optionList>
    <group allowMultipleSelection="true">
      <configItem><name>compose</name><description>Position of Compose key</description></configItem>
      <option><configItem><name>compose:ralt</name><description>Right Alt</description></configItem></option>
    </group>
  </optionList>
</xkbConfigRegistry>"#;

    /// Vérifie le tri par libellé (« English » avant « French »), l'ordre
    /// des variantes et le rattachement d'une option à son groupe.
    #[test]
    fn parses_layouts_variants_options() {
        let reg = Registry::parse(SAMPLE).unwrap();
        assert_eq!(reg.layouts.len(), 2);
        // Triées par description.
        assert_eq!(reg.layouts[0].name, "us");
        let fr = reg.layout("fr").unwrap();
        assert_eq!(fr.variants.len(), 2);
        assert_eq!(fr.variants[1].name, "bepo");
        assert_eq!(reg.options[0].name, "compose:ralt");
        assert_eq!(reg.options[0].group, "compose");
    }

    /// Sur une machine où `xkeyboard-config` est installé, vérifie que le
    /// vrai registre se lit et contient au moins `fr` et `us`. Sans le
    /// fichier, le test ne vérifie rien (il ne doit pas échouer en CI).
    #[test]
    fn system_registry_if_present() {
        if Path::new(RULES).exists() {
            let reg = Registry::load();
            assert!(reg.layout("fr").is_some());
            assert!(reg.layout("us").is_some());
        }
    }
}
