// SPDX-License-Identifier: GPL-3.0-or-later
//! Imprimantes, via les commandes de CUPS : liste et état (`lpstat`),
//! imprimante par défaut de l'utilisateur (`lpoptions -d`). Ajouter ou
//! configurer une imprimante relève de l'outil du système.
//!
//! CUPS est le service d'impression standard sous Linux. Plutôt que de lier
//! une bibliothèque, ce module lance ses commandes et lit leur sortie
//! texte, forcée en anglais (`LC_ALL=C`) pour que l'analyse ne dépende pas
//! de la langue de l'utilisateur. Il sert la page « Imprimantes » de
//! `gui.rs` et la commande `printers` de `cli.rs`.
//!
//! Notions Rust rencontrées : `#[derive]`, `Option` et `?`, `then` (de
//! `bool` à `Option`), itérateurs chaînés, tranches (`&[&str]`) et la durée
//! de vie `'static`.

use std::process::Command;

/// Une imprimante connue de CUPS, telle qu'affichée à l'utilisateur.
///
/// `#[derive(…)]` demande au compilateur d'écrire automatiquement des
/// implémentations de traits : `Debug` (affichage de mise au point),
/// `Clone` (copie explicite), `PartialEq`/`Eq` (comparaison avec `==`,
/// utile dans les tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Printer {
    /// Nom de file d'attente CUPS (celui qu'on passe à `lpoptions -d`).
    pub name: String,
    /// État tel que donné par CUPS (« inactive », « en cours »…).
    /// En pratique, [`parse`] le traduit en « prête », « désactivée »,
    /// « en cours d'impression » ou « état inconnu ».
    pub status: String,
    /// Vrai pour l'imprimante par défaut.
    pub default: bool,
}

/// Lance une commande en anglais et renvoie sa sortie standard si elle a
/// réussi ; `None` si elle est introuvable ou a échoué.
///
/// `&[&str]` est une tranche : une vue empruntée sur une suite de chaînes,
/// quelle que soit la façon dont elle est stockée (tableau, `Vec`…).
fn run(cmd: &str, args: &[&str]) -> Option<String> {
    // `.ok()?` : l'erreur de lancement devient `None` et fait sortir.
    let out = Command::new(cmd)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    // `bool::then` produit `Some(…)` si le booléen est vrai, `None` sinon ;
    // la fermeture n'est évaluée que dans le premier cas.
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// CUPS est-il installé et joignable ?
///
/// `lpstat -r` répond « scheduler is running » quand le démon tourne.
pub fn available() -> bool {
    run("lpstat", &["-r"]).is_some_and(|s| s.contains("is running"))
}

/// Imprimantes connues de CUPS.
///
/// Combine deux appels : `lpstat -p` (une ligne par imprimante, avec son
/// état) et `lpstat -d` (destination par défaut). Une commande en échec
/// compte comme une sortie vide.
pub fn list() -> Vec<Printer> {
    let status = run("lpstat", &["-p"]).unwrap_or_default();
    let default = run("lpstat", &["-d"]).unwrap_or_default();
    parse(&status, &default)
}

/// Lignes `printer NOM is idle.  enabled since …` et
/// `system default destination: NOM`.
///
/// Séparée de [`list`] pour être testée sans CUPS. Les lignes qui ne
/// commencent pas par `printer ` (lignes de motif d'indisponibilité, par
/// exemple) sont ignorées. L'état anglais est traduit en un libellé
/// français court.
pub fn parse(status: &str, default: &str) -> Vec<Printer> {
    // Nom de l'imprimante par défaut : le texte après `destination:`.
    // `find_map` renvoie le premier résultat `Some` ; s'il n'y a pas de
    // défaut (« no system default destination »), le résultat est `None`.
    let default_name = default.lines().find_map(|l| {
        l.split_once("destination:")
            .map(|(_, n)| n.trim().to_owned())
    });
    // Une `Printer` par ligne `printer NOM …` : le nom est le premier mot,
    // l'état se déduit de la suite de la ligne.
    status
        .lines()
        .filter_map(|l| l.strip_prefix("printer "))
        .filter_map(|rest| {
            let (name, tail) = rest.split_once(' ')?;
            let state = if tail.contains("disabled") {
                "désactivée"
            } else if tail.starts_with("is idle") {
                "prête"
            } else if tail.starts_with("now printing") {
                "en cours d'impression"
            } else {
                "état inconnu"
            };
            Some(Printer {
                name: name.to_owned(),
                status: state.to_owned(),
                // `as_deref` voit l'`Option<String>` comme `Option<&str>`
                // pour la comparer au `&str` sans copie.
                default: default_name.as_deref() == Some(name),
            })
        })
        .collect()
}

/// Imprimante par défaut de l'utilisateur (sans droits administrateur).
///
/// `lpoptions -d` écrit le choix dans `~/.cups/lpoptions`, propre à
/// l'utilisateur. En cas d'échec, le message d'erreur de la commande est
/// renvoyé tel quel.
pub fn set_default(name: &str) -> Result<(), String> {
    let out = Command::new("lpoptions")
        .args(["-d", name])
        .output()
        .map_err(|e| format!("lpoptions : {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
    }
}

/// Ouvre l'outil du système pour ajouter ou régler les imprimantes :
/// system-config-printer s'il est installé, sinon l'interface web de CUPS.
///
/// Renvoie le nom de la commande lancée. Le type `&'static str` désigne une
/// chaîne qui vit toute la durée du programme (ici, un littéral du code),
/// ce qui permet de la renvoyer sans copie. La commande est lancée sans
/// attendre sa fin (`spawn`) ; seul l'échec du lancement est détecté.
pub fn open_manager() -> Result<&'static str, String> {
    // Candidats essayés dans l'ordre. `&[][..]` et `&[…][..]` convertissent
    // des tableaux de tailles différentes en tranches de même type, pour
    // qu'ils tiennent dans un même tableau de couples.
    for (cmd, args) in [
        ("system-config-printer", &[][..]),
        ("xdg-open", &["http://localhost:631/printers/"][..]),
    ] {
        if Command::new(cmd).args(args).spawn().is_ok() {
            return Ok(cmd);
        }
    }
    Err("ni system-config-printer ni xdg-open ne sont disponibles".into())
}

/// Tests de l'analyse de `lpstat`, sur des sorties écrites à la main.
#[cfg(test)]
mod tests {
    use super::*;

    /// Couvre les trois états reconnus, l'ignorance d'une ligne de motif
    /// (`\treason unknown`), le repérage de l'imprimante par défaut, et le
    /// cas sans aucune imprimante.
    #[test]
    fn parses_lpstat() {
        let status = "printer Bureau is idle.  enabled since Mon 01 Jan\n\
                      printer Etiquettes disabled since Tue -\n\treason unknown\n\
                      printer Couleur now printing Couleur-12.  enabled since …\n";
        let p = parse(status, "system default destination: Couleur\n");
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].status, "prête");
        assert_eq!(p[1].status, "désactivée");
        assert!(p[2].default && !p[0].default);
        assert!(parse("", "no system default destination\n").is_empty());
    }
}
