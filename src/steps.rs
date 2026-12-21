//! Index build steps that the "Index locaux" tab can run. Each step wraps
//! Swarmholler's own scripts; the app only checks prerequisites and runs them.

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Net {
    Local,
    Https,
    BitTorrent,
}

impl Net {
    pub fn label(self) -> &'static str {
        match self {
            Net::Local => "Local, sans réseau",
            Net::Https => "HTTPS",
            Net::BitTorrent => "BitTorrent public",
        }
    }
}

pub struct Step {
    pub key: &'static str,
    pub title: &'static str,
    pub what: &'static str,
    pub cost: &'static str,
    pub net: Net,
    /// `{py}` stands for the project's Python, `{zlib3_files}` for the
    /// matching table dumps.
    cmds: &'static [&'static [&'static str]],
    needs: &'static [(&'static str, &'static str)],
    tools: &'static [&'static str],
    done_when: &'static str,
    /// Temporary files left by an interrupted run, which block the next one.
    pub leftovers: &'static [&'static str],
    /// The step can be run again to resume or update.
    pub resumable: bool,
}

const TORRENTS: (&str, &str) = ("aa-index/torrents.json", "inventaire des torrents (étape « Inventaire »)");
const TABLES: &str = "aa-index/native/aa_derived_mirror_metadata_20260208/mariadb";

pub const STEPS: &[Step] = &[
    Step {
        key: "starter",
        title: "Catalogue de départ (Z-Library 2022 + Gutenberg)",
        what: "Télécharge 18 fichiers Parquet (Hugging Face) et le catalogue Gutenberg, vérifie leurs SHA-256, puis construit swarmholler.db.",
        cost: "≈ 4,2 Gio téléchargés · 11 Gio libres pendant la construction · ≈ 7 min",
        net: Net::Https,
        cmds: &[&["{py}", "fetch.py"], &["{py}", "build.py"]],
        needs: &[],
        tools: &["curl"],
        done_when: "swarmholler.db",
        leftovers: &["building.db"],
        resumable: false,
    },
    Step {
        key: "bootstrap",
        title: "Inventaire des torrents",
        what: "Récupère l'inventaire de décembre et le manifeste des tables d'Anna's Archive sur la Wayback Machine, contrôle leurs SHA-256. Ne rejoint aucun essaim.",
        cost: "≈ 21 Mio · quelques secondes",
        net: Net::Https,
        cmds: &[&["{py}", "aa_sync.py", "bootstrap"]],
        needs: &[],
        tools: &["curl", "aria2c"],
        done_when: "aa-index/torrents.json",
        leftovers: &[],
        resumable: false,
    },
    Step {
        key: "releases",
        title: "Correspondance Z-Library 2022 → torrents",
        what: "Relie chaque notice du catalogue de départ au torrent qui contient son fichier (releases.db). Nécessaire pour télécharger par BitTorrent.",
        cost: "≈ 35 s · 66 Mo",
        net: Net::Local,
        cmds: &[&["{py}", "map_torrents.py", "aa-index/torrents.json"]],
        needs: &[("swarmholler.db", "catalogue de départ"), TORRENTS],
        tools: &[],
        done_when: "releases.db",
        leftovers: &["mapping.db"],
        resumable: false,
    },
    Step {
        key: "tables",
        title: "Tables d'Anna's Archive",
        what: "Télécharge cinq tables compressées (LibGen, DOI Sci-Hub, Z-Library 3…) depuis l'essaim BitTorrent public.",
        cost: "≈ 1,73 Gio",
        net: Net::BitTorrent,
        cmds: &[&["{py}", "aa_sync.py", "tables"]],
        needs: &[TORRENTS],
        tools: &["aria2c"],
        done_when: "aa-index/native/aa_derived_mirror_metadata_20260208/mariadb/allthethings.scihub_dois.00000.dat.gz",
        leftovers: &[],
        resumable: true,
    },
    Step {
        key: "libgen",
        title: "Index LibGen",
        what: "Construit libgen.db : 7,67 millions de notices de fiction et non-fiction.",
        cost: "Local · taille non documentée",
        net: Net::Local,
        cmds: &[&["{py}", "libgen.py", "build"]],
        needs: &[(TABLES, "tables d'Anna's Archive")],
        tools: &[],
        done_when: "libgen.db",
        leftovers: &[],
        resumable: false,
    },
    Step {
        key: "dois",
        title: "Liste des DOI Sci-Hub",
        what: "Construit l'index de 88 millions de DOI, utilisé par la recherche d'articles.",
        cost: "Local · taille non documentée",
        net: Net::Local,
        cmds: &[&["{py}", "aa_dois.py", "build"]],
        needs: &[(TABLES, "tables d'Anna's Archive")],
        tools: &[],
        done_when: "aa-index/scihub-dois.db",
        leftovers: &[],
        resumable: false,
    },
    Step {
        key: "zlib3",
        title: "Index Z-Library 3 (2022-2023)",
        what: "Télécharge le jeu de données Z-Library 3 (Hugging Face) et construit zlib3.db : 2,63 millions de notices.",
        cost: "Téléchargement et taille non documentés",
        net: Net::Https,
        cmds: &[&["{py}", "zlib3.py", "build"]],
        needs: &[],
        tools: &["curl"],
        done_when: "zlib3.db",
        leftovers: &[],
        resumable: false,
    },
    Step {
        key: "zlib3map",
        title: "Correspondance Z-Library 3 → torrents",
        what: "Relie les notices Z-Library 3 aux torrents (zlib3_files.db), en exigeant des identifiants et des hash concordants.",
        cost: "Local",
        net: Net::Local,
        cmds: &[&["{py}", "zlib3.py", "map", "{zlib3_files}", "aa-index/torrents.json"]],
        needs: &[("zlib3.db", "index Z-Library 3"), (TABLES, "tables d'Anna's Archive"), TORRENTS],
        tools: &[],
        done_when: "zlib3_files.db",
        leftovers: &[],
        resumable: false,
    },
    Step {
        key: "arxiv",
        title: "Index arXiv",
        what: "Télécharge les métadonnées arXiv d'octobre 2026 (Hugging Face) et construit arxiv.db : 3,2 millions d'identifiants.",
        cost: "Téléchargement et taille non documentés",
        net: Net::Https,
        cmds: &[&["{py}", "arxiv_index.py", "build"]],
        needs: &[],
        tools: &[],
        done_when: "arxiv.db",
        leftovers: &[],
        resumable: false,
    },
    Step {
        key: "scimag",
        title: "Index SciMag (2017)",
        what: "Télécharge le vidage SciMag d'avril 2017 (figshare) : 64 millions de correspondances DOI → fichier.",
        cost: "5,18 Go téléchargés · index de 2,05 Go",
        net: Net::Https,
        cmds: &[&["{py}", "scimag.py", "build"]],
        needs: &[],
        tools: &["curl", "xz"],
        done_when: "aa-index/scimag-20170407",
        leftovers: &[],
        resumable: false,
    },
    Step {
        key: "manifests",
        title: "Miroir des manifestes de torrents",
        what: "Récupère les 25 505 manifestes .torrent sur la Wayback Machine et indexe leurs fichiers (archive_map.db). Élargit le filtre « Téléchargeables uniquement ».",
        cost: "≈ 21,6 Go · un jour ou plus · s'interrompt sous 24 Gio libres · reprise possible",
        net: Net::Https,
        cmds: &[&["{py}", "mirror_manifests.py"]],
        needs: &[TORRENTS],
        tools: &["aria2c"],
        done_when: "archive_map.db",
        leftovers: &[],
        resumable: true,
    },
];

pub enum State {
    Done,
    Ready,
    Blocked(Vec<String>),
    Leftover(Vec<PathBuf>),
}

impl Step {
    pub fn state(&self, root: &Path) -> State {
        let leftovers: Vec<PathBuf> = self.leftovers.iter().map(|f| root.join(f)).filter(|p| p.exists()).collect();
        if !leftovers.is_empty() {
            return State::Leftover(leftovers);
        }
        if root.join(self.done_when).exists() {
            return State::Done;
        }
        let mut missing: Vec<String> = self
            .needs
            .iter()
            .filter(|(path, _)| !root.join(path).exists())
            .map(|(_, label)| label.to_string())
            .collect();
        missing.extend(
            self.tools
                .iter()
                .filter(|t| crate::bridge::which(t).is_none())
                .map(|t| format!("outil {t} (sudo apt install {})", if *t == "aria2c" { "aria2" } else if *t == "xz" { "xz-utils" } else { t })),
        );
        if self.cmds.iter().flat_map(|c| c.iter()).any(|a| *a == "{zlib3_files}") && zlib3_files(root).is_empty() {
            missing.push("table zlib3_files (étape « Tables d'Anna's Archive »)".into());
        }
        if missing.is_empty() { State::Ready } else { State::Blocked(missing) }
    }

    /// Commands to run, from the Swarmholler folder.
    pub fn commands(&self, root: &Path) -> Vec<Command> {
        let python = crate::bridge::python(root);
        self.cmds
            .iter()
            .map(|argv| {
                let mut cmd = Command::new(&python);
                for arg in &argv[1..] {
                    if *arg == "{zlib3_files}" {
                        cmd.args(zlib3_files(root));
                    } else {
                        cmd.arg(arg);
                    }
                }
                cmd.current_dir(root);
                cmd
            })
            .collect()
    }

    /// Shell equivalent, shown in the UI and copyable.
    pub fn shell(&self) -> String {
        self.cmds
            .iter()
            .map(|argv| {
                argv.iter()
                    .map(|a| match *a {
                        "{py}" => ".venv/bin/python",
                        "{zlib3_files}" => "aa-index/native/*/mariadb/*zlib3_files*.dat.gz",
                        other => other,
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join(" && ")
    }
}

/// Same files as the guide's `aa-index/native/*/mariadb/*zlib3_files*.dat.gz`.
fn zlib3_files(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for export in std::fs::read_dir(root.join("aa-index/native")).into_iter().flatten().flatten() {
        let dir = export.path().join("mariadb");
        for file in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = file.file_name().to_string_lossy().to_string();
            if name.contains("zlib3_files") && name.ends_with(".dat.gz") {
                found.push(file.path());
            }
        }
    }
    found.sort();
    found
}

/// Free space on the filesystem holding `path`, via `df`.
pub fn free_space(path: &Path) -> Option<u64> {
    let out = Command::new("df").args(["-B1", "--output=avail"]).arg(path).output().ok()?;
    String::from_utf8_lossy(&out.stdout).lines().nth(1)?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_follow_files() {
        let root = std::env::temp_dir().join(format!("swarmholler-gui-steps-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let step = |k: &str| STEPS.iter().find(|s| s.key == k).unwrap();

        assert!(matches!(step("releases").state(&root), State::Blocked(m) if m.len() == 2));
        std::fs::write(root.join("swarmholler.db"), b"").unwrap();
        assert!(matches!(step("starter").state(&root), State::Done));
        std::fs::write(root.join("building.db"), b"").unwrap();
        assert!(matches!(step("starter").state(&root), State::Leftover(_)));

        assert_eq!(step("starter").shell(), ".venv/bin/python fetch.py && .venv/bin/python build.py");
        assert!(step("zlib3map").shell().contains("*zlib3_files*.dat.gz"));
        assert_eq!(step("starter").commands(&root).len(), 2);
        assert!(free_space(&root).unwrap() > 0);

        std::fs::remove_file(root.join("swarmholler.db")).unwrap();
        std::fs::remove_file(root.join("building.db")).unwrap();
        std::fs::remove_dir(&root).unwrap();
    }
}

/// Runs a real, idempotent step through the app's job runner:
/// `cargo test -- --ignored steps::real`. With its files present,
/// `aa_sync.py bootstrap` only re-checks their SHA-256.
#[cfg(test)]
mod real {
    use super::*;
    use crate::bridge::{Job, JobState};

    #[test]
    #[ignore]
    fn bootstrap_reruns_locally() {
        let root = PathBuf::from("..").canonicalize().unwrap();
        let step = STEPS.iter().find(|s| s.key == "bootstrap").unwrap();
        assert!(matches!(step.state(&root), State::Done), "run the bootstrap step first");
        let job = Job::spawn_seq("bootstrap".into(), step.commands(&root), eframe::egui::Context::default(), None);
        let start = std::time::Instant::now();
        while job.state() == JobState::Running && start.elapsed().as_secs() < 120 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let log = job.log.lock().unwrap().join("\n");
        assert!(matches!(job.state(), JobState::Done(_)), "{:?}\n{log}", job.state());
    }
}
