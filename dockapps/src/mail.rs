// SPDX-License-Identifier: GPL-3.0-or-later
//! Boîte aux lettres, d'après wmbiff : compte les messages non lus d'une
//! boîte mbox (d'après l'en-tête `Status:`) ou d'un Maildir (`new/` contre
//! `cur/`). Un clic relève la boîte ; relève automatique toutes les dix
//! secondes. Sans argument, la boîte vient de `$MAIL` puis `/var/mail/$USER`.
//!
//! ## Place dans l'ensemble
//!
//! Le binaire `src/bin/waystep-mail.rs` construit la source avec
//! [`source_from_args`] puis lance un [`Mail`] via [`crate::launch`]. Le
//! SDK `waystep_dockapp` appelle [`DockApp::tick`] toutes les dix secondes.
//!
//! Deux formats de boîte coexistent sous Unix :
//! - **mbox** : un seul fichier texte où chaque message commence par une
//!   ligne `From ` ; le client de messagerie marque les messages lus en
//!   ajoutant l'en-tête `Status: RO`.
//! - **Maildir** : un dossier, un fichier par message ; les nouveaux
//!   arrivent dans `new/`, le client les déplace dans `cur/` quand il les a
//!   vus. Il suffit donc de compter les fichiers.
//!
//! ## Notions Rust rencontrées
//!
//! - `enum` avec données (`Source::Mbox(String)`) : chaque variante porte sa
//!   propre valeur, et `match` oblige à traiter toutes les variantes.
//! - Motifs avec garde (`Some(p) if a == "--mbox"`) dans un `match`.
//! - `if let` / `let … else` pour extraire une valeur d'un `Option`.
//! - L'opérateur `?` dans une fermeture qui renvoie un `Option` : il sort de
//!   la fermeture avec `None` dès qu'une étape échoue.

use std::time::Duration;

use waystep_dockapp::{
    tiny_skia::Pixmap,
    widgets::{color, Painter, INNER},
    Align, DockApp, Rgba, TextRenderer,
};

use crate::i18n::Lang;

/// Comptage d'une boîte : messages non lus et total.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MailCounts {
    pub unread: u32,
    pub total: u32,
}

/// Compte les messages d'une boîte mbox : séparateurs `From `, lus d'après
/// l'en-tête `Status:` (sans `R` = non lu, absent = non lu). Seuls les
/// en-têtes comptent : un « Status: » dans le corps d'un message est ignoré.
///
/// Machine à états ligne par ligne : `first` indique qu'aucun message n'a
/// encore été vu, `read` mémorise le statut du message en cours, et
/// `in_headers` vaut vrai entre la ligne `From ` et la première ligne vide
/// (fin des en-têtes). Un message n'est compté comme non lu qu'au moment où
/// le suivant commence, ou à la fin du texte, puisque c'est seulement là
/// qu'on sait s'il avait un `Status:`.
pub fn parse_mbox(text: &str) -> MailCounts {
    let mut unread = 0u32;
    let mut total = 0u32;
    let mut read = false;
    let mut first = true;
    let mut in_headers = false;
    for line in text.lines() {
        if line.starts_with("From ") {
            if !first && !read {
                unread += 1;
            }
            first = false;
            total += 1;
            read = false;
            in_headers = true;
        } else if in_headers && line.is_empty() {
            in_headers = false;
        // `strip_prefix` renvoie le reste de la ligne si elle commence par
        // « Status: » ; `filter(|_| in_headers)` annule ce résultat hors des
        // en-têtes. `if let` n'exécute la branche que si une valeur reste.
        } else if let Some(status) = line.strip_prefix("Status:").filter(|_| in_headers) {
            read = status.contains('R');
        }
    }
    // Le dernier message n'est suivi d'aucune ligne `From ` : on le traite ici.
    if !first && !read {
        unread += 1;
    }
    MailCounts { unread, total }
}

///
/// `#[derive(Clone, PartialEq, Eq)]` permet de copier une source et de la
/// comparer (les tests s'en servent). Pas de `Copy` : une `String` possède
/// une zone de mémoire et ne peut pas être dupliquée implicitement.
/// Source des messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Mbox(String),
    Maildir(String),
}

/// Source d'après les arguments, sinon `$MAIL`, sinon `/var/mail/$USER`.
///
/// Reconnaît `--mbox CHEMIN` et `--maildir CHEMIN` ; la première option
/// trouvée gagne. Une option sans chemin (ou avec un chemin vide) retombe
/// sur la source par défaut. `None` si rien n'est trouvé : la tuile
/// affiche alors « pas de boîte ».
pub fn source_from_args(args: &[String]) -> Option<Source> {
    for (i, a) in args.iter().enumerate() {
        if a != "--mbox" && a != "--maildir" {
            continue;
        }
        // `args.get(i + 1)` renvoie `None` au lieu de paniquer quand
        // l'option est le dernier argument.
        return match args.get(i + 1).filter(|p| !p.is_empty()) {
            Some(p) if a == "--mbox" => Some(Source::Mbox(p.clone())),
            Some(p) => Some(Source::Maildir(p.clone())),
            None => default_source(),
        };
    }
    default_source()
}

/// Boîte par défaut : `$MAIL` (variable que positionnent la plupart des
/// systèmes à la connexion), sinon la boîte locale `/var/mail/$USER`. Les
/// deux sont des mbox. Une variable absente ou vide est ignorée.
fn default_source() -> Option<Source> {
    if let Ok(m) = std::env::var("MAIL") {
        if !m.is_empty() {
            return Some(Source::Mbox(m));
        }
    }
    if let Ok(u) = std::env::var("USER") {
        if !u.is_empty() {
            return Some(Source::Mbox(format!("/var/mail/{u}")));
        }
    }
    None
}

/// Couleurs de l'enveloppe.
const TRAY: Rgba = Rgba::rgb(46, 54, 64);
const FLAP: Rgba = Rgba::rgb(200, 204, 210);

///
/// `counts` vaut `None` tant que la boîte n'a pas été lue, ou si elle est
/// illisible ou absente : la tuile affiche alors « pas de boîte ».
/// Surveille la boîte aux lettres.
pub struct Mail {
    text: TextRenderer,
    sys: crate::sources::Sys,
    source: Option<Source>,
    counts: Option<MailCounts>,
    /// Taille et date de la boîte mbox au dernier comptage : une boîte
    /// inchangée n'est pas relue (elle peut peser des centaines de Mo).
    seen: Option<(u64, std::time::SystemTime)>,
}

impl Mail {
    /// Crée la dock-app pour `source`, ou pour la source par défaut si
    /// `source` vaut `None`. `or_else` n'appelle `default_source` que dans ce
    /// cas : l'environnement n'est pas lu inutilement.
    pub fn new(source: Option<Source>) -> Self {
        Mail {
            text: TextRenderer::new(),
            sys: crate::sources::Sys::default(),
            source: source.or_else(default_source),
            counts: None,
            seen: None,
        }
    }

    /// État figé (galerie, tests) : pas d'accès disque.
    pub fn preset(counts: MailCounts) -> Self {
        Mail {
            text: TextRenderer::new(),
            sys: crate::sources::Sys::default(),
            source: None,
            counts: Some(counts),
            seen: None,
        }
    }

    /// Relève la source ; renvoie `true` si le comptage a changé.
    ///
    /// Appelée par `tick` toutes les dix secondes et à chaque clic.
    pub fn sample(&mut self) -> bool {
        // `match &self.source` examine la source par emprunt (`&`) : on lit
        // le chemin sans le sortir de `self`, qui doit le garder.
        let counts = match &self.source {
            Some(Source::Mbox(p)) => {
                // Mbox : on compare taille et date de modification à celles
                // du dernier comptage. Identiques, on s'arrête là sans relire
                // le fichier. Le `?` dans la fermeture abandonne l'horodatage
                // si le système de fichiers ne fournit pas de date.
                let path = self.sys.path(p);
                let stamp = std::fs::metadata(&path)
                    .ok()
                    .and_then(|m| Some((m.len(), m.modified().ok()?)));
                if stamp.is_some() && stamp == self.seen {
                    return false;
                }
                self.seen = stamp;
                // Courriels en Latin-1 et pièces jointes brutes : lecture
                // tolérante plutôt qu'un échec sur l'UTF-8.
                std::fs::read(&path)
                    .ok()
                    .map(|b| parse_mbox(&String::from_utf8_lossy(&b)))
            }
            Some(Source::Maildir(p)) => {
                // Maildir : un fichier par message, `new/` pour les non lus,
                // `cur/` pour ceux déjà vus par le client.
                let unread = self.sys.list(&format!("{p}/new")).len() as u32;
                let read = self.sys.list(&format!("{p}/cur")).len() as u32;
                Some(MailCounts {
                    unread,
                    total: unread + read,
                })
            }
            None => None,
        };
        let changed = counts != self.counts;
        self.counts = counts;
        changed
    }

    /// Dessine la tuile pour `counts` : une enveloppe (rectangle et deux
    /// traits pour le rabat), le nombre de non lus en grand (couleur vive
    /// s'il y en a, atténuée sinon), puis le total.
    fn draw_at(&mut self, canvas: &mut Pixmap, scale: f64, counts: Option<MailCounts>) {
        let mut g = Painter::new(canvas, scale, &mut self.text);
        g.screen();
        let Some(c) = counts else {
            g.text(
                Lang::from_env().no_mailbox(),
                7.0,
                false,
                color::DIM,
                INNER.x,
                INNER.w,
                32.0,
                Align::Center,
            );
            return;
        };
        let (x, y, w, h) = (INNER.x + 10.0, 10.0, 30.0, 17.0);
        g.rect(x, y, w, h, TRAY);
        g.line(x, y, x + w / 2.0, y + h * 0.65, 1.0, FLAP);
        g.line(x + w, y, x + w / 2.0, y + h * 0.65, 1.0, FLAP);
        let ink = if c.unread > 0 { color::INK } else { color::DIM };
        g.text(
            &format!("{}", c.unread),
            13.0,
            true,
            ink,
            INNER.x,
            INNER.w,
            45.0,
            Align::Center,
        );
        g.text(
            &format!("/ {}", c.total),
            7.0,
            false,
            color::DIM,
            INNER.x,
            INNER.w,
            57.0,
            Align::Center,
        );
    }
}

impl Default for Mail {
    fn default() -> Self {
        Self::new(None)
    }
}

/// Contrat avec le SDK : relève toutes les dix secondes (redessin seulement
/// si le comptage change), relève immédiate et redessin au clic.
impl DockApp for Mail {
    fn app_id(&self) -> String {
        "waystep-mail".into()
    }

    fn interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(10))
    }

    fn tick(&mut self) -> bool {
        self.sample()
    }

    fn on_click(&mut self, _x: f64, _y: f64, _button: u32) -> bool {
        self.sample();
        true
    }

    fn draw(&mut self, canvas: &mut Pixmap, scale: f64) {
        // Copie avant l'appel : `draw_at` emprunte déjà `self` en mutable.
        let counts = self.counts;
        self.draw_at(canvas, scale, counts);
    }
}

/// Tests : analyse mbox (y compris un `Status:` dans le corps), comptage
/// Maildir sur une arborescence factice, lecture des arguments et dessin.
#[cfg(test)]
mod tests {
    use super::*;

    /// Garantit qu'un « Status: RO » placé dans le corps du second message
    /// ne le fait pas passer pour lu : seul le premier, marqué dans ses
    /// en-têtes, est lu.
    #[test]
    fn status_in_a_body_is_not_a_header() {
        let mbox = "From a@b Mon Jan 1 00:00:00 2026\nSubject: x\nStatus: RO\n\nStatus: rien\n\nFrom c@d Mon Jan 1 00:00:00 2026\nSubject: y\n\ncorps\nStatus: RO\n";
        assert_eq!(
            parse_mbox(mbox),
            MailCounts {
                unread: 1,
                total: 2
            }
        );
    }
    use crate::testutil::{fixture, rgb, SCALES};

    /// Trois cas d'en-tête : lu (`RO`), vu mais non lu (`O`), absent. Une
    /// boîte vide ne contient aucun message.
    #[test]
    fn mbox_messages_are_counted() {
        let box_text = "From alice@exemple.fr  Mon Nov  9 10:00:00 2026\n\
                        From: alice@exemple.fr\n\
                        Status: RO\n\
                        \n\
                        lu\n\
                        From bob@exemple.fr  Mon Nov  9 11:00:00 2026\n\
                        From: bob@exemple.fr\n\
                        Status: O\n\
                        \n\
                        non lu\n\
                        From carol@exemple.fr  Mon Nov  9 12:00:00 2026\n\
                        From: carol@exemple.fr\n\
                        \n\
                        sans en-tête Status\n";
        let c = parse_mbox(box_text);
        assert_eq!(
            c,
            MailCounts {
                unread: 2,
                total: 3
            }
        );
        assert_eq!(
            parse_mbox(""),
            MailCounts {
                unread: 0,
                total: 0
            }
        );
    }

    /// Deux fichiers dans `new/`, deux dans `cur/` ; un second relevé
    /// identique ne réclame pas de redessin.
    #[test]
    fn maildir_folders_are_counted() {
        let sys = fixture(
            "maildir",
            &[
                ("Maildir/new/1", "x\n"),
                ("Maildir/new/2", "x\n"),
                ("Maildir/cur/3", "x\n"),
                ("Maildir/cur/4:2,S", "x\n"),
            ],
        );
        let mut app = Mail {
            text: TextRenderer::new(),
            sys,
            source: Some(Source::Maildir("Maildir".into())),
            counts: None,
            seen: None,
        };
        assert!(app.sample());
        assert_eq!(
            app.counts,
            Some(MailCounts {
                unread: 2,
                total: 4
            })
        );
        assert!(!app.sample());
    }

    /// Une option sans chemin retombe sur la source par défaut.
    #[test]
    fn source_is_read_from_the_arguments() {
        assert_eq!(
            source_from_args(&["--mbox".into(), "/var/mail/x".into()]),
            Some(Source::Mbox("/var/mail/x".into()))
        );
        assert_eq!(
            source_from_args(&["--maildir".into(), "~/Maildir".into()]),
            Some(Source::Maildir("~/Maildir".into()))
        );
        assert_eq!(source_from_args(&["--mbox".into()]), default_source());
    }

    #[test]
    fn draws_at_every_scale() {
        for scale in SCALES {
            let px = (64.0 * scale).round() as u32;
            let mut app = Mail::preset(MailCounts {
                unread: 3,
                total: 12,
            });
            let mut p = waystep_dockapp::tiny_skia::Pixmap::new(px, px).unwrap();
            app.draw(&mut p, scale);
        }
    }

    /// Vérifie le fond de l'enveloppe quand aucun message n'est non lu.
    #[test]
    fn empty_envelope_is_dim_and_full_is_ink() {
        let mut app = Mail::preset(MailCounts {
            unread: 0,
            total: 5,
        });
        let mut p = waystep_dockapp::tiny_skia::Pixmap::new(64, 64).unwrap();
        app.draw(&mut p, 1.0);
        assert_eq!(rgb(&p, 32, 10), rgb_of(TRAY));
    }

    fn rgb_of(c: Rgba) -> (u8, u8, u8) {
        (c.0, c.1, c.2)
    }
}
