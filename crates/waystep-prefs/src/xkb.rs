// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyboard layouts, variants and options known to XKB
//! (`/usr/share/X11/xkb/rules/evdev.xml`).
//!
//! XKB is the library that describes keyboards under X11 as well as
//! Wayland: a layout (`fr`), optionally a variant (`oss`, `bepo`) and
//! options (`compose:ralt`). The compositor passes this choice on to
//! Wayland clients; the preferences tool only has to offer the possible
//! values. They are read from the XML registry installed with
//! `xkeyboard-config`. This module serves the "Keyboard" page of `gui.rs`
//! and the `list layouts` command of `cli.rs`.
//!
//! Rust notions met here: `#[derive]`, lifetimes on a borrowed type
//! (`Node<'a, 'i>`), `impl` blocks (methods attached to a type), closures,
//! `if let`, struct update syntax (`..Default::default()`), raw strings
//! `r#"…"#` in the tests.

use std::path::Path;

/// Standard location of the keyboard registry (`xkeyboard-config`).
pub const RULES: &str = "/usr/share/X11/xkb/rules/evdev.xml";

/// Variant of a layout (`oss`, `bepo`…) with its label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    pub name: String,
    pub description: String,
}

/// Keyboard layout (`fr`, `us`…), its label and its variants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub name: String,
    pub description: String,
    pub variants: Vec<Variant>,
}

/// XKB option (`compose:ralt`…) and the group it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XkbOption {
    pub group: String,
    pub group_description: String,
    pub name: String,
    pub description: String,
}

/// Useful content of the registry: all layouts (sorted by label) and all
/// options. `Default` gives an empty registry when the file is missing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Registry {
    pub layouts: Vec<Layout>,
    pub options: Vec<XkbOption>,
}

/// First child of `n` with the tag `tag`.
///
/// A `roxmltree` `Node` is a borrowed view over the parsed document. The
/// lifetimes `'a` and `'i` (document and source text) state that the
/// returned node depends on the same data as `n`: the compiler thus checks
/// that it is not used after the document is freed.
fn child<'a, 'i>(n: roxmltree::Node<'a, 'i>, tag: &str) -> Option<roxmltree::Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name(tag))
}

/// Methods of `Registry`. An `impl Type` block groups the functions
/// attached to the type; those without `self` (`load`, `parse`) are
/// called like constructors: `Registry::load()`.
impl Registry {
    /// System registry, or an empty registry if the file is missing or
    /// unreadable: the interface then shows empty lists.
    pub fn load() -> Registry {
        Self::load_from(Path::new(RULES)).unwrap_or_default()
    }

    /// Reads and parses a registry at another location.
    pub fn load_from(path: &Path) -> Result<Registry, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&text)
    }

    /// Parses the registry XML.
    ///
    /// Structure read: `layoutList/layout/configItem/{name,description}`,
    /// `layout/variantList/variant/configItem/…`, then
    /// `optionList/group/configItem/…` and `group/option/configItem/…`.
    /// Layouts without a name are ignored.
    pub fn parse(xml: &str) -> Result<Registry, String> {
        // Step 1: XML parsing. The file starts with a `<!DOCTYPE …>`
        // declaration, which `roxmltree` rejects by default: we allow it.
        // `..Default::default()` fills the other fields with their default
        // value.
        let doc = roxmltree::Document::parse_with_options(
            xml,
            roxmltree::ParsingOptions {
                allow_dtd: true,
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?;
        // Small local function (closure): text of the `tag` child of an
        // optional `configItem`, or an empty string. `and_then` chains steps
        // that may each yield nothing.
        let text_of = |n: Option<roxmltree::Node>, tag: &str| {
            n.and_then(|n| child(n, tag))
                .and_then(|t| t.text())
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let mut reg = Registry::default();
        // Step 2: layouts and their variants. `if let` runs the block only
        // if `child` found a `variantList`.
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
        // Step 3: options, attached to their group. The group name and
        // label are copied (`clone`) into each option, since every
        // `XkbOption` owns its own strings.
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
        // Step 4: sort layouts by label, case-insensitively, for a readable
        // list in the interface.
        reg.layouts.sort_by_key(|l| l.description.to_lowercase());
        Ok(reg)
    }

    /// Layout with code `name`, if any. The result borrows the registry
    /// (`Option<&Layout>`) instead of copying its content.
    pub fn layout(&self, name: &str) -> Option<&Layout> {
        self.layouts.iter().find(|l| l.name == name)
    }
}

/// Option groups offered in the interface (the most useful ones).
///
/// `grp`: layout switching key; `compose`: Compose key; `ctrl` and `caps`:
/// behaviour of Ctrl and Caps Lock.
pub const COMMON_GROUPS: [&str; 4] = ["grp", "compose", "ctrl", "caps"];

/// Tests of the registry parsing: on a hand-written excerpt, then on the
/// system file if it is installed.
#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal registry excerpt. `r#"…"#` is a raw string: quotes and
    /// backslashes are taken literally.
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

    /// Checks sorting by label ("English" before "French"), the order of
    /// variants and the attachment of an option to its group.
    #[test]
    fn parses_layouts_variants_options() {
        let reg = Registry::parse(SAMPLE).unwrap();
        assert_eq!(reg.layouts.len(), 2);
        // Sorted by description.
        assert_eq!(reg.layouts[0].name, "us");
        let fr = reg.layout("fr").unwrap();
        assert_eq!(fr.variants.len(), 2);
        assert_eq!(fr.variants[1].name, "bepo");
        assert_eq!(reg.options[0].name, "compose:ralt");
        assert_eq!(reg.options[0].group, "compose");
    }

    /// On a machine with `xkeyboard-config` installed, checks that the real
    /// registry can be read and contains at least `fr` and `us`. Without
    /// the file, the test checks nothing (it must not fail in CI).
    #[test]
    fn system_registry_if_present() {
        if Path::new(RULES).exists() {
            let reg = Registry::load();
            assert!(reg.layout("fr").is_some());
            assert!(reg.layout("us").is_some());
        }
    }
}
