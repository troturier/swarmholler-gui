//! BitTorrent transfer queue: persistent records, progress parsing and
//! folder picking.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Status {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
    /// Was queued or running when the app closed.
    Interrupted,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Queued => "En attente",
            Status::Running => "En cours",
            Status::Done => "Terminé",
            Status::Failed => "Échec",
            Status::Cancelled => "Annulé",
            Status::Interrupted => "Interrompu",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(self, Status::Queued | Status::Running)
    }
}

/// One BitTorrent download, kept across restarts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Transfer {
    pub id: u64,
    pub title: String,
    pub author: String,
    pub md5: String,
    pub source_id: String,
    pub format: String,
    pub torrent: Option<String>,
    pub output_dir: PathBuf,
    pub status: Status,
    pub added: u64,
    pub finished: Option<u64>,
    pub saved: Option<PathBuf>,
    pub message: String,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Transfer {
    /// CLI arguments for `swarmholler`.
    pub fn args(&self, timeout: u32) -> Vec<String> {
        vec![
            "--get".into(),
            self.md5.clone(),
            "--source-id".into(),
            self.source_id.clone(),
            "--timeout".into(),
            timeout.to_string(),
            "--output-dir".into(),
            self.output_dir.display().to_string(),
        ]
    }
}

/// Last aria2c progress readout, e.g.
/// `[#46e772 208KiB/343KiB(60%) CN:1 SD:5 DL:108KiB ETA:1s]`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    pub done: String,
    pub total: String,
    pub percent: Option<u8>,
    pub connections: Option<u32>,
    pub seeders: Option<u32>,
    pub speed: Option<String>,
    pub eta: Option<String>,
}

pub fn parse_progress(line: &str) -> Option<Progress> {
    let start = line.find("[#")?;
    let body = &line[start + 2..];
    let body = &body[..body.find(']')?];
    let mut parts = body.split_whitespace();
    parts.next()?; // gid
    let mut p = Progress::default();
    for part in parts {
        if let Some(v) = part.strip_prefix("CN:") {
            p.connections = v.parse().ok();
        } else if let Some(v) = part.strip_prefix("SD:") {
            p.seeders = v.parse().ok();
        } else if let Some(v) = part.strip_prefix("DL:") {
            p.speed = Some(french_units(v));
        } else if let Some(v) = part.strip_prefix("ETA:") {
            p.eta = Some(v.to_string());
        } else if let Some((done, rest)) = part.split_once('/') {
            p.done = french_units(done);
            let (total, pct) = match rest.split_once('(') {
                Some((t, pct)) => (t, pct.trim_end_matches(')').trim_end_matches('%').parse().ok()),
                None => (rest, None),
            };
            p.total = french_units(total);
            p.percent = pct;
        }
    }
    Some(p)
}

/// Latest progress among log lines, newest last.
pub fn latest_progress(log: &[String]) -> Option<Progress> {
    log.iter().rev().find_map(|l| parse_progress(l))
}

/// "1.2MiB" → "1,2 Mio".
fn french_units(v: &str) -> String {
    let split = v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len());
    let (num, unit) = v.split_at(split);
    let unit = match unit {
        "B" => "o",
        "KiB" => "Kio",
        "MiB" => "Mio",
        "GiB" => "Gio",
        "TiB" => "Tio",
        other => other,
    };
    format!("{} {unit}", num.replace('.', ","))
}

/// aria2c durations ("6m12s", "1h2m") in French.
pub fn french_eta(eta: &str) -> String {
    eta.replace('h', " h ").replace('m', " min ").replace('s', " s").trim().to_string()
}

/// Removes ANSI colour codes from a log line.
pub fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Asks the desktop for a folder (KDE, then GNOME dialogs). `None` when
/// cancelled or when no dialog tool is installed.
pub fn pick_folder(start: &Path) -> Result<Option<PathBuf>, String> {
    use std::process::Command;
    let attempts: [(&str, Vec<String>); 2] = [
        ("kdialog", vec!["--title".into(), "Dossier de téléchargement".into(), "--getexistingdirectory".into(), start.display().to_string()]),
        (
            "zenity",
            vec![
                "--file-selection".into(),
                "--directory".into(),
                "--title=Dossier de téléchargement".into(),
                format!("--filename={}/", start.display()),
            ],
        ),
    ];
    for (program, args) in attempts {
        if crate::bridge::which(program).is_none() {
            continue;
        }
        let out = Command::new(program).args(&args).output().map_err(|e| e.to_string())?;
        let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Ok((out.status.success() && !chosen.is_empty()).then(|| PathBuf::from(chosen)));
    }
    Err("Aucun sélecteur de dossier (kdialog ou zenity) n'est installé : saisissez le chemin.".into())
}

/// Creates the folder if needed and checks it accepts new files.
pub fn check_writable(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Impossible de créer {} : {e}", dir.display()))?;
    let probe = dir.join(format!(".swarmholler-gui-{}", std::process::id()));
    std::fs::write(&probe, b"").map_err(|e| format!("Dossier non accessible en écriture : {e}"))?;
    let _ = std::fs::remove_file(probe);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_lines() {
        let p = parse_progress("[#46e772 208KiB/343KiB(60%) CN:1 DL:108KiB ETA:1s]").unwrap();
        assert_eq!(p.percent, Some(60));
        assert_eq!(p.done, "208 Kio");
        assert_eq!(p.total, "343 Kio");
        assert_eq!(p.speed.as_deref(), Some("108 Kio"));
        assert_eq!(p.connections, Some(1));
        assert_eq!(p.seeders, None);

        let p = parse_progress("[#2089b0 1.2MiB/40MiB(3%) CN:44 SD:5 DL:1.1MiB ETA:6m12s]").unwrap();
        assert_eq!((p.percent, p.seeders, p.done.as_str()), (Some(3), Some(5), "1,2 Mio"));
        assert_eq!(french_eta(p.eta.as_deref().unwrap()), "6 min 12 s");

        let p = parse_progress("[#2089b0 0B/0B CN:0 SD:0 DL:0B]").unwrap();
        assert_eq!(p.percent, None);
        assert!(parse_progress("FILE: /tmp/x").is_none());

        let log = vec!["[#a 1B/2B(50%) CN:1 DL:1B]".to_string(), "FILE: x".into()];
        assert_eq!(latest_progress(&log).unwrap().percent, Some(50));
    }

    #[test]
    fn ansi_codes_removed() {
        assert_eq!(strip_ansi("12/21 [\u{1b}[1;32mNOTICE\u{1b}[0m] ok"), "12/21 [NOTICE] ok");
    }

    #[test]
    fn writable_folder() {
        let dir = std::env::temp_dir().join(format!("swarmholler-gui-w-{}", std::process::id()));
        check_writable(&dir).unwrap();
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
        std::fs::remove_dir(&dir).unwrap();
    }
}
