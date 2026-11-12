// SPDX-License-Identifier: GPL-3.0-or-later
//! Imprimantes, via les commandes de CUPS : liste et état (`lpstat`),
//! imprimante par défaut de l'utilisateur (`lpoptions -d`). Ajouter ou
//! configurer une imprimante relève de l'outil du système.

use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Printer {
    pub name: String,
    /// État tel que donné par CUPS (« inactive », « en cours »…).
    pub status: String,
    pub default: bool,
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// CUPS est-il installé et joignable ?
pub fn available() -> bool {
    run("lpstat", &["-r"]).is_some_and(|s| s.contains("is running"))
}

/// Imprimantes connues de CUPS.
pub fn list() -> Vec<Printer> {
    let status = run("lpstat", &["-p"]).unwrap_or_default();
    let default = run("lpstat", &["-d"]).unwrap_or_default();
    parse(&status, &default)
}

/// Lignes `printer NOM is idle.  enabled since …` et
/// `system default destination: NOM`.
pub fn parse(status: &str, default: &str) -> Vec<Printer> {
    let default_name = default.lines().find_map(|l| {
        l.split_once("destination:")
            .map(|(_, n)| n.trim().to_owned())
    });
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
                default: default_name.as_deref() == Some(name),
            })
        })
        .collect()
}

/// Imprimante par défaut de l'utilisateur (sans droits administrateur).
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
pub fn open_manager() -> Result<&'static str, String> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
