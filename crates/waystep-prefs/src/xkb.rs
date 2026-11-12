// SPDX-License-Identifier: GPL-3.0-or-later
//! Dispositions, variantes et options clavier connues de XKB
//! (`/usr/share/X11/xkb/rules/evdev.xml`).

use std::path::Path;

pub const RULES: &str = "/usr/share/X11/xkb/rules/evdev.xml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    pub name: String,
    pub description: String,
}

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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Registry {
    pub layouts: Vec<Layout>,
    pub options: Vec<XkbOption>,
}

/// Premier enfant de `n` portant la balise `tag`.
fn child<'a, 'i>(n: roxmltree::Node<'a, 'i>, tag: &str) -> Option<roxmltree::Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name(tag))
}

impl Registry {
    pub fn load() -> Registry {
        Self::load_from(Path::new(RULES)).unwrap_or_default()
    }

    pub fn load_from(path: &Path) -> Result<Registry, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text)
    }

    pub fn parse(xml: &str) -> Result<Registry, String> {
        let doc = roxmltree::Document::parse_with_options(
            xml,
            roxmltree::ParsingOptions {
                allow_dtd: true,
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?;
        let text_of = |n: Option<roxmltree::Node>, tag: &str| {
            n.and_then(|n| child(n, tag))
                .and_then(|t| t.text())
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let mut reg = Registry::default();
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
        reg.layouts.sort_by_key(|l| l.description.to_lowercase());
        Ok(reg)
    }

    pub fn layout(&self, name: &str) -> Option<&Layout> {
        self.layouts.iter().find(|l| l.name == name)
    }
}

/// Groupes d'options proposés dans l'interface (les plus utiles).
pub const COMMON_GROUPS: [&str; 4] = ["grp", "compose", "ctrl", "caps"];

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn system_registry_if_present() {
        if Path::new(RULES).exists() {
            let reg = Registry::load();
            assert!(reg.layout("fr").is_some());
            assert!(reg.layout("us").is_some());
        }
    }
}
