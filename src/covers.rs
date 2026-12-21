//! Book covers from Project Gutenberg and Open Library, cached on disk.
//!
//! The Z-Library cover URLs in the catalog point at hosts that are often
//! blocked or gone, so the app does not use them. Open Library covers are
//! looked up by title and author: they show the work, not always the exact
//! edition.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};

use serde::{Deserialize, Serialize};

use crate::catalog::Hit;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    Off,
    GutenbergOnly,
    GutenbergAndOpenLibrary,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::GutenbergAndOpenLibrary, Mode::GutenbergOnly, Mode::Off];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Off => "Désactivées",
            Mode::GutenbergOnly => "Gutenberg uniquement",
            Mode::GutenbergAndOpenLibrary => "Gutenberg et Open Library",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Gutenberg,
    OpenLibrary,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Loading,
    Ready(String, Origin),
    Missing,
}

#[derive(Clone)]
enum Request {
    Gutenberg(u64),
    OpenLibrary { title: String, author: String },
}

const USER_AGENT: &str = "swarmholler-gui/0.1 (+https://github.com/troturier/swarmholler-gui)";
const WORKERS: usize = 2;

pub struct Covers {
    dir: PathBuf,
    states: HashMap<String, State>,
    queue: VecDeque<(String, Request)>,
    busy: usize,
    tx: Sender<(String, State)>,
    rx: Receiver<(String, State)>,
}

impl Covers {
    pub fn new(dir: PathBuf) -> Self {
        let (tx, rx) = channel();
        Self { dir, states: HashMap::new(), queue: VecDeque::new(), busy: 0, tx, rx }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Cover state for a record, queueing a lookup the first time.
    pub fn get(&mut self, hit: &Hit, mode: Mode) -> Option<State> {
        let (key, request) = request_for(hit, mode)?;
        if let Some(state) = self.states.get(&key) {
            return Some(state.clone());
        }
        let state = match cached(&self.dir, &key) {
            Some(state) => state,
            None => {
                self.queue.push_back((key.clone(), request));
                State::Loading
            }
        };
        self.states.insert(key, state.clone());
        Some(state)
    }

    /// Drops lookups that are no longer on screen (new search or page).
    pub fn forget_queue(&mut self) {
        for (key, _) in self.queue.drain(..) {
            self.states.remove(&key);
        }
    }

    #[cfg(debug_assertions)]
    pub fn is_idle(&self) -> bool {
        self.busy == 0 && self.queue.is_empty()
    }

    pub fn clear_cache(&mut self) {
        self.forget_queue();
        self.states.clear();
        if self.dir.is_dir() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// Collects finished lookups and starts new ones.
    pub fn pump(&mut self, ctx: &eframe::egui::Context) {
        while let Ok((key, state)) = self.rx.try_recv() {
            self.busy -= 1;
            self.states.insert(key, state);
        }
        while self.busy < WORKERS {
            let Some((key, request)) = self.queue.pop_front() else { break };
            self.busy += 1;
            let (tx, dir, ctx) = (self.tx.clone(), self.dir.clone(), ctx.clone());
            std::thread::spawn(move || {
                let state = fetch(&dir, &key, &request);
                let _ = tx.send((key, state));
                ctx.request_repaint();
            });
        }
        if self.busy > 0 || !self.queue.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }
}

fn request_for(hit: &Hit, mode: Mode) -> Option<(String, Request)> {
    if mode == Mode::Off {
        return None;
    }
    if let Some(n) = hit.gutenberg_id() {
        return Some((format!("pg{n}"), Request::Gutenberg(n)));
    }
    if mode != Mode::GutenbergAndOpenLibrary || hit.arxiv_id().is_some() {
        return None;
    }
    let title = clean_title(&hit.title);
    let author = clean_author(&hit.author);
    if title.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
        return None;
    }
    let key = format!("ol-{:016x}", fnv1a(&format!("{}|{}", title.to_lowercase(), author.to_lowercase())));
    Some((key, Request::OpenLibrary { title, author }))
}

/// Main title only: drops subtitles, series and edition notes.
pub fn clean_title(title: &str) -> String {
    let cut = title.find([':', '(', '[', '/', ';']).unwrap_or(title.len());
    let main = title[..cut].split(" - ").next().unwrap_or_default();
    main.trim().chars().take(80).collect()
}

/// First author, without the bracketed duplicates Z-Library adds.
pub fn clean_author(author: &str) -> String {
    let cut = author.find(['[', ';', '&', ',']).unwrap_or(author.len());
    let first = author[..cut].split(" and ").next().unwrap_or_default();
    let first = if first.trim().eq_ignore_ascii_case("unknown") { "" } else { first };
    first.trim().chars().take(60).collect()
}

fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

fn cached(dir: &Path, key: &str) -> Option<State> {
    let image = dir.join(format!("{key}.jpg"));
    if image.is_file() {
        let origin = if key.starts_with("pg") { Origin::Gutenberg } else { Origin::OpenLibrary };
        return Some(State::Ready(file_uri(&image), origin));
    }
    dir.join(format!("{key}.none")).is_file().then_some(State::Missing)
}

fn file_uri(path: &Path) -> String {
    format!("file://{}", path.display())
}

fn curl(url: &str) -> Command {
    let mut cmd = Command::new("curl");
    cmd.args(["--proto", "=https", "--fail", "--location", "--silent", "--max-time", "20", "--max-filesize", "5000000", "--user-agent", USER_AGENT])
        .arg(url)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    cmd
}

/// Downloads an image into the cache. `Ok(false)`: the host has no cover.
fn download(url: &str, dest: &Path) -> Result<bool, ()> {
    let out = curl(url).output().map_err(|_| ())?;
    match out.status.code() {
        Some(0) => {}
        // curl exit 22: HTTP error such as 404, meaning "no cover".
        Some(22) => return Ok(false),
        _ => return Err(()),
    }
    let image = &out.stdout;
    let looks_like_image = image.starts_with(&[0xFF, 0xD8, 0xFF]) || image.starts_with(b"\x89PNG");
    // Open Library sends a 1x1 placeholder for some IDs.
    if !looks_like_image || image.len() < 1000 {
        return Ok(false);
    }
    let part = dest.with_extension("part");
    std::fs::write(&part, image).map_err(|_| ())?;
    std::fs::rename(&part, dest).map_err(|_| ())?;
    Ok(true)
}

fn fetch(dir: &Path, key: &str, request: &Request) -> State {
    if std::fs::create_dir_all(dir).is_err() {
        return State::Missing;
    }
    let dest = dir.join(format!("{key}.jpg"));
    let (url, origin) = match request {
        Request::Gutenberg(n) => (format!("https://www.gutenberg.org/cache/epub/{n}/pg{n}.cover.medium.jpg"), Origin::Gutenberg),
        Request::OpenLibrary { title, author } => {
            let mut search = format!(
                "https://openlibrary.org/search.json?limit=1&fields=cover_i&title={}",
                url_encode(title)
            );
            if !author.is_empty() {
                search.push_str(&format!("&author={}", url_encode(author)));
            }
            let Ok(out) = curl(&search).output() else { return State::Missing };
            if !out.status.success() {
                // Network trouble: try again next session, do not remember.
                return State::Missing;
            }
            let id = serde_json::from_slice::<serde_json::Value>(&out.stdout)
                .ok()
                .and_then(|v| v["docs"].get(0)?.get("cover_i")?.as_u64());
            match id {
                Some(id) => (format!("https://covers.openlibrary.org/b/id/{id}-M.jpg?default=false"), Origin::OpenLibrary),
                None => return remember_missing(dir, key),
            }
        }
    };
    match download(&url, &dest) {
        Ok(true) => State::Ready(file_uri(&dest), origin),
        Ok(false) => remember_missing(dir, key),
        Err(()) => State::Missing,
    }
}

fn remember_missing(dir: &Path, key: &str) -> State {
    let _ = std::fs::write(dir.join(format!("{key}.none")), b"");
    State::Missing
}

pub fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_and_authors_are_cleaned() {
        assert_eq!(clean_title("Ubik (Vintage)"), "Ubik");
        assert_eq!(clean_title("Terremer - Intégrale"), "Terremer");
        assert_eq!(clean_title("Les misérables Tome I: Fantine"), "Les misérables Tome I");
        assert_eq!(clean_author("Le Guin Ursula [Le Guin Ursula]"), "Le Guin Ursula");
        assert_eq!(clean_author("Hugo, Victor, 1802-1885"), "Hugo");
        assert_eq!(clean_author("Unknown"), "");
        assert_eq!(url_encode("Le Guin é"), "Le+Guin+%C3%A9");
    }

    #[test]
    fn keys_depend_on_source_and_mode() {
        let hit = |catalog: &str, source: &str, title: &str| Hit {
            catalog: catalog.into(),
            title: title.into(),
            author: "Philip K. Dick".into(),
            year: String::new(),
            lang: String::new(),
            format: String::new(),
            md5: None,
            source_id: source.into(),
            extra: None,
            downloadable: false,
            torrent: None,
        };
        let pg = hit("books", "-17489", "Les misérables");
        assert_eq!(request_for(&pg, Mode::GutenbergOnly).unwrap().0, "pg17489");
        let z = hit("books", "50621", "Ubik");
        assert!(request_for(&z, Mode::GutenbergOnly).is_none());
        assert!(request_for(&z, Mode::Off).is_none());
        let a = request_for(&z, Mode::GutenbergAndOpenLibrary).unwrap().0;
        let b = request_for(&hit("books", "1", "UBIK (Vintage)"), Mode::GutenbergAndOpenLibrary).unwrap().0;
        assert_eq!(a, b, "same work, same cache entry");
        assert!(request_for(&hit("arxiv", "2101.00001", "Paper"), Mode::GutenbergAndOpenLibrary).is_none());
    }
}
