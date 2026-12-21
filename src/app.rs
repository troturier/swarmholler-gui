//! Graphical user interface. User-facing text is in French.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, ThemePreference};
use egui_extras::{Column, TableBuilder};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bridge::{self, DownloadedFile, Job, JobState, Pending};
use crate::catalog::{self, Canceller, Count, Facets, Hit, Outcome, Query, Sort, Source};
use crate::covers::{self, Covers};
use crate::steps;
use crate::lang;
use crate::transfers::{self, Status, Transfer};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    root: PathBuf,
    /// `None`: the CLI default, `downloads/` in the Swarmholler folder.
    download_dir: Option<PathBuf>,
    page_size: usize,
    torrent_timeout: u32,
    max_transfers: usize,
    covers: covers::Mode,
    theme: Theme,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            root: bridge::detect_root(),
            download_dir: None,
            page_size: 50,
            torrent_timeout: 600,
            max_transfers: 2,
            covers: covers::Mode::GutenbergAndOpenLibrary,
            theme: Theme::System,
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct ScryForm {
    text: String,
    title: String,
    author: String,
    family: String,
    content_type: String,
    limit: u32,
}

impl Default for ScryForm {
    fn default() -> Self {
        Self {
            text: String::new(),
            title: String::new(),
            author: String::new(),
            family: "all".into(),
            content_type: String::new(),
            limit: 50,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Persisted {
    settings: Settings,
    query: Query,
    history: Vec<Query>,
    scry: ScryForm,
    doi: String,
    transfers: Vec<Transfer>,
    next_transfer: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Search,
    Doi,
    Scry,
    Downloads,
    Transfers,
    Indexes,
    Settings,
}

const TABS: [(Tab, &str); 7] = [
    (Tab::Search, "🔎 Recherche"),
    (Tab::Doi, "📄 Article par DOI"),
    (Tab::Scry, "🌐 Recherche en ligne"),
    (Tab::Downloads, "📥 Téléchargements"),
    (Tab::Transfers, "🧲 Transferts BitTorrent"),
    (Tab::Indexes, "🗄 Index locaux"),
    (Tab::Settings, "⚙ Paramètres"),
];

const FAMILIES: [(&str, &str); 4] = [
    ("all", "Toutes les collections"),
    ("files", "Fichiers"),
    ("journals", "Articles de revues"),
    ("metadata", "Notices bibliographiques"),
];

const CONTENT_TYPES: [(&str, &str); 8] = [
    ("", "Tous les types"),
    ("book_nonfiction", "Livres – non-fiction"),
    ("book_fiction", "Livres – fiction"),
    ("magazine", "Magazines"),
    ("standards_document", "Normes"),
    ("book_comic", "Bandes dessinées"),
    ("musical_score", "Partitions"),
    ("journal_article", "Articles de revues"),
];

/// Format groups offered as shortcuts.
const FORMAT_PRESETS: [(&str, &[&str]); 4] = [
    ("Livres numériques", &["epub", "mobi", "azw3", "azw", "fb2", "fb2.zip", "lit", "lrf", "pdb", "prc"]),
    ("PDF / DjVu", &["pdf", "djvu", "djv"]),
    ("Texte / bureautique", &["txt", "rtf", "doc", "docx", "odt", "htm", "html"]),
    ("Bandes dessinées", &["cbr", "cbz"]),
];

/// Index build step currently or last run from the "Index locaux" tab.
struct IndexRun {
    key: &'static str,
    job: Job,
    handled: bool,
}

struct BitTorrentRequest {
    hit: Hit,
}

pub struct App {
    p: Persisted,
    tab: Tab,

    // Local search
    page: usize,
    generation: u64,
    canceller: Canceller,
    pending_search: Option<Pending<(u64, Result<Outcome, String>)>>,
    outcome: Option<Outcome>,
    search_error: Option<String>,
    last_query: Option<Query>,
    selected: Option<usize>,
    facets: BTreeMap<String, Facets>,
    facets_pending: Option<Pending<Vec<(String, Result<Facets, String>)>>>,
    facets_error: Option<String>,
    lang_filter: String,
    format_filter: String,

    // Background tasks
    jobs: Vec<(Job, Option<PathBuf>)>,
    transfer_jobs: HashMap<u64, Job>,
    index_run: Option<IndexRun>,
    confirm_step: Option<&'static str>,
    covers: Covers,
    folder_pick: Option<Pending<Result<Option<PathBuf>, String>>>,
    download_dir_input: String,
    download_dir_error: Option<String>,
    jobs_finished: usize,
    confirm_torrent: Option<BitTorrentRequest>,

    // Scry
    scry_pending: Option<Pending<Result<Value, String>>>,
    scry_rows: Option<Result<Vec<Value>, String>>,
    scry_selected: Option<usize>,

    // Indexes and downloads
    inventory_pending: Option<Pending<Result<Value, String>>>,
    inventory: Option<Result<Value, String>>,
    downloads: Vec<DownloadedFile>,
    root_input: String,
    root_error: Option<String>,

    aria2: bool,
    toast: Option<(String, Instant)>,
    #[cfg(debug_assertions)]
    capture: Option<crate::capture::Capture>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let p: Persisted = cc
            .storage
            .and_then(|s| eframe::get_value(s, eframe::APP_KEY))
            .unwrap_or_default();
        let mut p = p;
        // Transfers do not survive a restart: they need the user's go-ahead again.
        for t in p.transfers.iter_mut().filter(|t| t.status.is_active()) {
            t.status = Status::Interrupted;
            t.message = "Application fermée pendant le transfert".into();
        }
        let mut app = Self {
            root_input: p.settings.root.display().to_string(),
            p,
            tab: Tab::Search,
            page: 0,
            generation: 0,
            canceller: Canceller::default(),
            pending_search: None,
            outcome: None,
            search_error: None,
            last_query: None,
            selected: None,
            facets: BTreeMap::new(),
            facets_pending: None,
            facets_error: None,
            lang_filter: String::new(),
            format_filter: String::new(),
            jobs: Vec::new(),
            transfer_jobs: HashMap::new(),
            index_run: None,
            confirm_step: None,
            covers: Covers::new(
                catalog::cache_dir().unwrap_or_else(std::env::temp_dir).join("covers"),
            ),
            folder_pick: None,
            download_dir_input: String::new(),
            download_dir_error: None,
            jobs_finished: 0,
            confirm_torrent: None,
            scry_pending: None,
            scry_rows: None,
            scry_selected: None,
            inventory_pending: None,
            inventory: None,
            downloads: Vec::new(),
            root_error: None,
            aria2: bridge::which("aria2c").is_some(),
            toast: None,
            #[cfg(debug_assertions)]
            capture: crate::capture::Capture::from_env(),
        };
        app.download_dir_input = app.downloads_dir().display().to_string();
        egui_extras::install_image_loaders(&cc.egui_ctx);
        app.apply_theme(&cc.egui_ctx);
        app.load_facets(&cc.egui_ctx);
        app
    }

    fn root(&self) -> PathBuf {
        self.p.settings.root.clone()
    }

    fn downloads_dir(&self) -> PathBuf {
        self.p.settings.download_dir.clone().unwrap_or_else(|| bridge::default_downloads_dir(&self.root()))
    }

    fn refresh_downloads(&mut self) {
        self.downloads = bridge::list_downloads(&self.downloads_dir());
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        ctx.set_theme(match self.p.settings.theme {
            Theme::System => ThemePreference::System,
            Theme::Light => ThemePreference::Light,
            Theme::Dark => ThemePreference::Dark,
        });
    }

    fn notify(&mut self, message: impl Into<String>) {
        self.toast = Some((message.into(), Instant::now()));
    }

    fn load_facets(&mut self, ctx: &egui::Context) {
        let root = self.root();
        self.facets.clear();
        self.facets_error = None;
        self.facets_pending = Some(Pending::spawn(ctx, move || {
            let cache = catalog::cache_dir();
            catalog::installed(&root)
                .into_iter()
                .map(|spec| (spec.key.to_string(), catalog::facets(&root, spec, cache.as_deref())))
                .collect()
        }));
    }

    // -----------------------------------------------------------------------
    // Search

    fn start_search(&mut self, ctx: &egui::Context, page: usize) {
        self.canceller.cancel();
        self.canceller = Canceller::default();
        self.generation += 1;
        let generation = self.generation;
        let query = self.p.query.clone();
        let root = self.root();
        let facets = self.facets.clone();
        let page_size = self.p.settings.page_size;
        let canceller = self.canceller.clone();
        self.page = page;
        self.selected = None;
        self.covers.forget_queue();
        self.search_error = None;
        if page == 0 && !query.is_empty() {
            self.p.history.retain(|q| q != &query);
            self.p.history.insert(0, query.clone());
            self.p.history.truncate(15);
        }
        self.last_query = Some(query.clone());
        self.pending_search = Some(Pending::spawn(ctx, move || {
            (generation, catalog::search(&root, &query, &facets, page_size, page, &canceller))
        }));
    }

    fn poll(&mut self) {
        if let Some((generation, result)) = self.pending_search.as_ref().and_then(Pending::poll) {
            if generation == self.generation {
                self.pending_search = None;
                match result {
                    Ok(outcome) => {
                        self.selected = (!outcome.hits.is_empty()).then_some(0);
                        self.outcome = Some(outcome);
                    }
                    Err(e) => {
                        self.outcome = None;
                        self.search_error = Some(e);
                    }
                }
            }
        }
        if let Some(list) = self.facets_pending.as_ref().and_then(Pending::poll) {
            self.facets_pending = None;
            for (key, result) in list {
                match result {
                    Ok(f) => {
                        self.facets.insert(key, f);
                    }
                    Err(e) => self.facets_error = Some(e),
                }
            }
        }
        if let Some(result) = self.scry_pending.as_ref().and_then(Pending::poll) {
            self.scry_pending = None;
            self.scry_selected = None;
            self.scry_rows = Some(result.and_then(|v| match v {
                Value::Array(rows) => Ok(rows),
                _ => Err("Réponse inattendue de Scry".into()),
            }));
        }
        if let Some(result) = self.inventory_pending.as_ref().and_then(Pending::poll) {
            self.inventory_pending = None;
            self.inventory = Some(result);
        }
    }

    // -----------------------------------------------------------------------
    // Tasks

    fn spawn_job(&mut self, ctx: &egui::Context, title: String, cmd: std::process::Command, staged: Option<(PathBuf, PathBuf)>) {
        let output = staged.as_ref().map(|(_, dest)| dest.clone());
        self.jobs.push((Job::spawn(title, cmd, ctx.clone(), staged), output));
        self.notify("Tâche lancée : voir le panneau « Tâches » en bas de la fenêtre.");
    }

    fn cli_job(&mut self, ctx: &egui::Context, title: String, args: Vec<String>) {
        let cmd = bridge::cli(&self.root(), &args);
        self.spawn_job(ctx, title, cmd, None);
    }

    fn curl_job(&mut self, ctx: &egui::Context, title: String, url: String, name: String) {
        let dir = self.downloads_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.notify(format!("Impossible de créer {} : {e}", dir.display()));
            return;
        }
        let dest = dir.join(&name);
        if dest.exists() {
            self.notify(format!("Déjà téléchargé : {}", dest.display()));
            return;
        }
        let part = dir.join(format!("{name}.part"));
        if part.exists() {
            self.notify("Ce téléchargement est déjà en cours.");
            return;
        }
        self.spawn_job(ctx, title, bridge::curl(&url, &part), Some((part, dest)));
    }

    // -----------------------------------------------------------------------
    // Rendering

    fn tabs_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading(RichText::new("Swarmholler").strong());
            ui.add_space(12.0);
            let active = self.p.transfers.iter().filter(|t| t.status.is_active()).count();
            for (tab, label) in TABS {
                let building = self.index_run.as_ref().is_some_and(|r| r.job.state() == JobState::Running);
                let label = match tab {
                    Tab::Transfers if active > 0 => format!("{label} ({active})"),
                    Tab::Indexes if building => format!("{label} (en cours)"),
                    _ => label.to_string(),
                };
                if ui.selectable_label(self.tab == tab, label).clicked() {
                    self.tab = tab;
                    self.aria2 = bridge::which("aria2c").is_some();
                    match tab {
                        Tab::Downloads => self.refresh_downloads(),
                        Tab::Indexes if self.inventory.is_none() && self.inventory_pending.is_none() => {
                            let root = self.root();
                            self.inventory_pending = Some(Pending::spawn(ui.ctx(), move || bridge::inventory(&root)));
                        }
                        _ => {}
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // Only when the tabs leave room for it.
                if ui.available_width() < 200.0 {
                    return;
                }
                let installed = catalog::installed(&self.p.settings.root);
                let records: u64 = installed.iter().filter_map(|s| self.facets.get(s.key)).map(|f| f.records).sum();
                if installed.is_empty() {
                    ui.colored_label(ui.visuals().warn_fg_color, "Aucun index local");
                } else if records > 0 {
                    ui.weak(format!("{} notices dans {} index", fmt_int(records), installed.len()));
                } else {
                    ui.weak(format!("{} index", installed.len()));
                }
            });
        });
    }

    fn filters_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut submit = false;
        let mut refresh = false;

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(4.0);
            let q = &mut self.p.query;
            let field = |ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str| -> bool {
                ui.label(label);
                let r = ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(f32::INFINITY));
                r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
            };
            submit |= field(ui, "Tous les champs", &mut q.text, "mots, ou empreinte MD5");
            submit |= field(ui, "Titre", &mut q.title, "ex. : main gauche nuit");
            submit |= field(ui, "Auteur", &mut q.author, "ex. : Le Guin");
            submit |= field(ui, "Exclure les mots", &mut q.exclude, "ex. : résumé guide");
            refresh |= ui.checkbox(&mut q.title_exact, "Titre : expression exacte").on_hover_text(
                "Le titre doit contenir les mots saisis, dans cet ordre et côte à côte.",
            ).changed();
            refresh |= ui.checkbox(&mut q.prefix, "Inclure les mots qui commencent ainsi").on_hover_text(
                "« ecolo » trouve aussi « écologie ». Vous pouvez aussi terminer un mot par *.",
            ).changed();

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Rechercher").strong()).min_size(egui::vec2(110.0, 26.0))).clicked() {
                    submit = true;
                }
                if ui.button("Réinitialiser").clicked() {
                    *q = Query::default();
                    self.lang_filter.clear();
                    self.format_filter.clear();
                }
            });

            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Trier par");
                egui::ComboBox::from_id_salt("tri")
                    .selected_text(q.sort.label())
                    .show_ui(ui, |ui| {
                        for s in Sort::ALL {
                            refresh |= ui.selectable_value(&mut q.sort, s, s.label()).changed();
                        }
                    });
            });

            ui.separator();
            ui.strong("Sources");
            let installed: BTreeSet<&str> = catalog::installed(&self.p.settings.root).iter().map(|s| s.key).collect();
            for source in Source::ALL {
                let available = installed.contains(source.catalog());
                let mut on = available && q.sources.contains(&source);
                let r = ui.add_enabled(available, egui::Checkbox::new(&mut on, source.label()));
                let r = if available { r } else { r.on_disabled_hover_text("Index non construit : voir l'onglet « Index locaux ».") };
                if r.changed() {
                    if on { q.sources.insert(source); } else { q.sources.remove(&source); }
                    refresh = true;
                }
            }

            ui.separator();
            ui.strong("Année de publication");
            ui.horizontal(|ui| {
                refresh |= year_input(ui, "de", &mut q.year_min);
                refresh |= year_input(ui, "à", &mut q.year_max);
            });
            ui.horizontal_wrapped(|ui| {
                for (label, lo, hi) in [("Avant 1900", None, Some(1899)), ("1900–1999", Some(1900), Some(1999)), ("2000–2009", Some(2000), Some(2009)), ("Depuis 2010", Some(2010), None)] {
                    if ui.small_button(label).clicked() {
                        q.year_min = lo;
                        q.year_max = hi;
                        refresh = true;
                    }
                }
            });
            refresh |= ui.checkbox(&mut q.include_unknown_year, "Inclure les notices sans année").changed();

            ui.separator();
            refresh |= ui
                .checkbox(&mut q.downloadable_only, "Téléchargeables uniquement")
                .on_hover_text(
                    "Garde les notices que l'application sait récupérer : Gutenberg et arXiv en HTTPS, \
                     ou fichier référencé dans un torrent connu.",
                )
                .changed();
            if q.downloadable_only && !catalog::MAPPINGS.iter().any(|(f, _, _)| self.p.settings.root.join(f).is_file()) {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Aucune correspondance de torrents construite : seuls Gutenberg et arXiv comptent. Voir « Index locaux ».",
                );
            }

            // Languages and formats, from the facets computed at startup.
            let facets: Vec<&Facets> = catalog::installed(&self.p.settings.root)
                .iter()
                .filter(|s| Source::ALL.iter().any(|src| src.catalog() == s.key && q.sources.contains(src)))
                .filter_map(|s| self.facets.get(s.key))
                .collect();

            ui.separator();
            ui.horizontal(|ui| {
                ui.strong("Langues");
                if !q.langs.is_empty() && ui.small_button("Effacer").clicked() {
                    q.langs.clear();
                    refresh = true;
                }
            });
            if self.facets_pending.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak("Analyse du catalogue… (une quinzaine de secondes la première fois)");
                });
            } else {
                let mut groups: BTreeMap<String, u64> = BTreeMap::new();
                for f in &facets {
                    for (raw, n) in &f.langs {
                        *groups.entry(lang::canonical(raw)).or_default() += n;
                    }
                }
                let mut groups: Vec<(String, u64)> = groups.into_iter().collect();
                groups.sort_by_key(|(k, n)| (!q.langs.contains(k), std::cmp::Reverse(*n)));
                refresh |= facet_list(ui, "langues", &mut self.lang_filter, &mut q.langs, &groups, |k| lang::label(k));
            }

            ui.separator();
            ui.horizontal(|ui| {
                ui.strong("Formats");
                if !q.formats.is_empty() && ui.small_button("Effacer").clicked() {
                    q.formats.clear();
                    refresh = true;
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (label, formats) in FORMAT_PRESETS {
                    let active = formats.iter().all(|f| q.formats.contains(*f));
                    if ui.selectable_label(active, label).clicked() {
                        for f in formats {
                            if active { q.formats.remove(*f); } else { q.formats.insert(f.to_string()); }
                        }
                        refresh = true;
                    }
                }
            });
            if self.facets_pending.is_none() {
                let mut counts: BTreeMap<String, u64> = BTreeMap::new();
                for f in &facets {
                    for (raw, n) in &f.formats {
                        if !raw.is_empty() {
                            *counts.entry(raw.clone()).or_default() += n;
                        }
                    }
                }
                let mut formats: Vec<(String, u64)> = counts.into_iter().collect();
                formats.sort_by_key(|(k, n)| (!q.formats.contains(k), std::cmp::Reverse(*n)));
                refresh |= facet_list(ui, "formats", &mut self.format_filter, &mut q.formats, &formats, |k| k.to_uppercase());
            }
            if let Some(e) = &self.facets_error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }

            if !self.p.history.is_empty() {
                ui.separator();
                egui::CollapsingHeader::new("Recherches récentes").default_open(false).show(ui, |ui| {
                    let mut restore = None;
                    for (i, past) in self.p.history.iter().enumerate() {
                        if ui.add(egui::Button::new(past.summary()).frame(false).truncate()).on_hover_text(past.summary()).clicked() {
                            restore = Some(i);
                        }
                    }
                    if let Some(i) = restore {
                        self.p.query = self.p.history[i].clone();
                        submit = true;
                    }
                    if ui.small_button("Vider l'historique").clicked() {
                        self.p.history.clear();
                    }
                });
            }
        });

        // A filter change reruns the search when results are shown.
        if submit || (refresh && self.last_query.is_some()) {
            self.start_search(&ctx, 0);
        }
    }

    fn results_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut go_page = None;
        ui.horizontal(|ui| {
            if self.pending_search.is_some() {
                ui.spinner();
                ui.label("Recherche en cours…");
                if ui.small_button("Annuler").clicked() {
                    self.canceller.cancel();
                }
            } else if let Some(out) = &self.outcome {
                let total = match out.total {
                    Some(Count::Exact(0)) => "Aucun résultat".to_string(),
                    Some(Count::Exact(1)) => "1 résultat".to_string(),
                    Some(Count::Exact(n)) => format!("{} résultats", fmt_int(n)),
                    Some(Count::AtLeast(n)) => format!("Plus de {} résultats", fmt_int(n)),
                    None => format!("{} résultats affichés", out.hits.len()),
                };
                ui.strong(total);
                ui.weak(format!("en {:.2} s", out.elapsed.as_secs_f64()));
                if !out.skipped.is_empty() {
                    ui.weak("·").on_hover_text("");
                    ui.weak(format!("{} ignoré(s)", out.skipped.len())).on_hover_text(format!(
                        "Ces catalogues ne peuvent pas appliquer les filtres choisis : {}",
                        out.skipped.join(", ")
                    ));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_enabled(out.has_more, egui::Button::new("Suivant ▶")).clicked() {
                        go_page = Some(self.page + 1);
                    }
                    ui.label(format!("Page {}", self.page + 1));
                    if ui.add_enabled(self.page > 0, egui::Button::new("◀ Précédent")).clicked() {
                        go_page = Some(self.page - 1);
                    }
                });
            }
        });
        if let Some(page) = go_page {
            self.start_search(&ctx, page);
        }
        ui.separator();

        if let Some(e) = &self.search_error {
            ui.colored_label(ui.visuals().error_fg_color, e);
            return;
        }
        let Some(out) = &self.outcome else {
            welcome(ui, catalog::installed(&self.p.settings.root).is_empty());
            return;
        };
        if out.hits.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label("Aucune notice ne correspond.");
                ui.weak("Essayez moins de mots, cochez « Inclure les mots qui commencent ainsi » ou retirez des filtres.");
            });
            return;
        }

        let mut clicked = None;
        let mode = self.p.settings.covers;
        let show_covers = mode != covers::Mode::Off;
        let text_height = if show_covers { 56.0 } else { ui.text_style_height(&egui::TextStyle::Body) + 6.0 };
        // Widths derived from the space left each frame, so the table always fits
        // between the filter and detail panels.
        let spacing = ui.spacing().item_spacing.x * 6.0;
        let cover_w = if show_covers { 38.0 } else { 0.0 };
        let width = (ui.available_width() - spacing - cover_w).max(400.0);
        let (year, lang_w, format, avail_w) = (42.0, 72.0, 52.0, 18.0);
        let author = (width * 0.24).clamp(80.0, 260.0);
        let source = (width * 0.15).clamp(60.0, 170.0);
        TableBuilder::new(ui)
            .id_salt(("resultats", self.generation))
            .striped(true)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .columns(Column::exact(cover_w), usize::from(show_covers))
            .column(Column::exact(avail_w))
            .column(Column::remainder().clip(true))
            .column(Column::exact(author).clip(true))
            .column(Column::exact(year))
            .column(Column::exact(lang_w).clip(true))
            .column(Column::exact(format).clip(true))
            .column(Column::exact(source).clip(true))
            .header(22.0, |mut header| {
                if show_covers {
                    header.col(|_| {});
                }
                header.col(|ui| {
                    ui.strong("↓").on_hover_text("Téléchargeable");
                });
                for title in ["Titre", "Auteur", "Année", "Langue", "Format", "Source"] {
                    header.col(|ui| {
                        ui.strong(title);
                    });
                }
            })
            .body(|body| {
                body.rows(text_height, out.hits.len(), |mut row| {
                    let i = row.index();
                    let hit = &out.hits[i];
                    row.set_selected(self.selected == Some(i));
                    let cover = if show_covers { self.covers.get(hit, mode) } else { None };
                    if show_covers {
                        row.col(|ui| cover_thumb(ui, cover.as_ref(), egui::vec2(34.0, 50.0)));
                    }
                    row.col(|ui| {
                        if hit.downloadable {
                            ui.add(egui::Label::new(RichText::new("↓").strong().color(Color32::from_rgb(60, 170, 90))).selectable(false))
                                .on_hover_text(availability_label(hit));
                        }
                    });
                    row.col(|ui| {
                        ui.add(egui::Label::new(or_dash(&hit.title)).truncate().selectable(false));
                    });
                    row.col(|ui| {
                        ui.add(egui::Label::new(or_dash(&hit.author)).truncate().selectable(false));
                    });
                    row.col(|ui| {
                        ui.add(egui::Label::new(or_dash(&hit.year)).selectable(false));
                    });
                    row.col(|ui| {
                        let l = if hit.lang.is_empty() { "—".into() } else { lang::label(&hit.lang) };
                        ui.add(egui::Label::new(l).truncate().selectable(false));
                    });
                    row.col(|ui| {
                        ui.add(egui::Label::new(or_dash(&hit.format.to_uppercase())).selectable(false));
                    });
                    row.col(|ui| {
                        ui.add(egui::Label::new(RichText::new(hit.source().label()).weak()).truncate().selectable(false));
                    });
                    let response = row.response();
                    if response.clicked() {
                        clicked = Some(i);
                    }
                    // Same preview as the record panel, next to the pointer and following it.
                    // The table's first sizing pass gives rows an empty (infinite) rect,
                    // which would place the popup at NaN.
                    if let Some(covers::State::Ready(uri, origin)) = cover.as_ref().filter(|_| response.rect.is_finite()) {
                        #[cfg(debug_assertions)]
                        if self.capture.as_ref().and_then(|c| c.hover_row) == Some(i) {
                            response.show_tooltip_ui(|ui| cover_large(ui, uri, *origin));
                        }
                        hover_preview(&response, uri, *origin);
                    }
                });
            });
        if clicked.is_some() {
            self.selected = clicked;
        }
    }

    fn details_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let Some(hit) = self
            .selected
            .and_then(|i| self.outcome.as_ref().and_then(|o| o.hits.get(i)))
            .cloned()
        else {
            ui.weak("Sélectionnez une notice pour voir le détail.");
            return;
        };
        let cover = self.covers.get(&hit, self.p.settings.covers);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(4.0);
            if let Some(covers::State::Ready(uri, origin)) = &cover {
                ui.vertical_centered(|ui| cover_large(ui, uri, *origin));
                ui.add_space(6.0);
            }
            ui.label(RichText::new(or_dash(&hit.title)).heading().strong());
            if !hit.author.is_empty() {
                ui.label(RichText::new(&hit.author).italics());
            }
            ui.add_space(6.0);
            egui::Grid::new("fiche").num_columns(2).spacing([10.0, 4.0]).striped(true).show(ui, |ui| {
                let mut line = |label: &str, value: String| {
                    ui.weak(label);
                    ui.add(egui::Label::new(value).wrap());
                    ui.end_row();
                };
                line("Année", or_dash(&hit.year));
                line("Langue", if hit.lang.is_empty() { "—".into() } else { lang::label(&hit.lang) });
                line("Format", or_dash(&hit.format.to_uppercase()));
                line("Source", hit.source().label().into());
                line("Disponibilité", availability_label(&hit));
                line("Identifiant", hit.source_id.clone());
                for (label, value) in hit.extra_fields() {
                    line(label, value);
                }
                if let Some(md5) = &hit.md5 {
                    ui.weak("MD5");
                    ui.horizontal(|ui| {
                        ui.monospace(md5);
                        if ui.small_button("📋").on_hover_text("Copier").clicked() {
                            ui.ctx().copy_text(md5.clone());
                        }
                    });
                    ui.end_row();
                }
            });

            ui.add_space(10.0);
            ui.strong("Actions");
            ui.add_space(2.0);
            let wide = |ui: &mut egui::Ui, text: &str| ui.add_sized([ui.available_width(), 24.0], egui::Button::new(text));

            if let Some(n) = hit.gutenberg_id() {
                if wide(ui, "📖 Télécharger l'EPUB (Gutenberg)").clicked() {
                    self.curl_job(&ctx, format!("EPUB Gutenberg n° {n}"), format!("https://www.gutenberg.org/ebooks/{n}.epub3.images"), format!("gutenberg-{n}.epub"));
                }
                if wide(ui, "📝 Télécharger le texte brut (Gutenberg)").clicked() {
                    self.curl_job(&ctx, format!("Texte Gutenberg n° {n}"), format!("https://www.gutenberg.org/ebooks/{n}.txt.utf-8"), format!("gutenberg-{n}.txt"));
                }
                if wide(ui, "🌐 Ouvrir la page Gutenberg").clicked() {
                    bridge::open_external(&format!("https://www.gutenberg.org/ebooks/{n}"));
                }
            }
            if let Some(id) = hit.arxiv_id() {
                if wide(ui, "📄 Télécharger le PDF (arXiv)").clicked() {
                    self.curl_job(&ctx, format!("PDF arXiv {id}"), format!("https://arxiv.org/pdf/{id}"), format!("arxiv-{}.pdf", id.replace('/', "-")));
                }
                if wide(ui, "🌐 Ouvrir la page arXiv").clicked() {
                    bridge::open_external(&format!("https://arxiv.org/abs/{id}"));
                }
            }
            if let Some(md5) = hit.md5.clone().filter(|_| hit.downloadable && hit.gutenberg_id().is_none()) {
                let r = ui.add_enabled(self.aria2, egui::Button::new("⬇ Télécharger via BitTorrent…").min_size(egui::vec2(ui.available_width(), 24.0)));
                let r = r.on_disabled_hover_text("Nécessite aria2 : sudo apt install aria2");
                if r.clicked() {
                    self.confirm_torrent = Some(BitTorrentRequest { hit: hit.clone() });
                }
                if wide(ui, "🔗 Localiser le torrent (métadonnées seules)").on_hover_text(
                    "Récupère uniquement le fichier .torrent qui contient ce livre (cache local puis Wayback Machine). Aucun pair contacté.",
                ).clicked() {
                    self.cli_job(&ctx, format!("Manifeste {}", &md5[..8]), vec!["--manifest".into(), md5, "--source-id".into(), hit.source_id.clone()]);
                }
            }
            if !hit.author.is_empty() && wide(ui, "👤 Autres titres de cet auteur").clicked() {
                self.p.query = Query { author: hit.author.clone(), sources: self.p.query.sources.clone(), ..Default::default() };
                self.start_search(&ctx, 0);
            }
            if wide(ui, "📚 Chercher sur Open Library").on_hover_text("Prêt numérique légal et autres éditions").clicked() {
                let q = format!("{} {}", hit.title, hit.author);
                bridge::open_external(&format!("https://openlibrary.org/search?q={}", covers::url_encode(&q)));
            }
            if wide(ui, "📋 Copier la notice").clicked() {
                let mut text = format!("{}\n{}\n", hit.title, hit.author);
                for (k, v) in [("Année", &hit.year), ("Langue", &hit.lang), ("Format", &hit.format), ("Identifiant", &hit.source_id)] {
                    if !v.is_empty() {
                        text.push_str(&format!("{k} : {v}\n"));
                    }
                }
                if let Some(md5) = &hit.md5 {
                    text.push_str(&format!("MD5 : {md5}\n"));
                }
                ui.ctx().copy_text(text);
                self.notify("Notice copiée dans le presse-papiers.");
            }
        });
    }

    fn torrent_modal(&mut self, ctx: &egui::Context) {
        let Some(req) = &self.confirm_torrent else { return };
        let hit = req.hit.clone();
        let mut close = false;
        let mut start = false;
        egui::Modal::new(egui::Id::unique("confirmer-bittorrent")).show(ctx, |ui| {
            ui.set_max_width(480.0);
            ui.heading("Télécharger via BitTorrent ?");
            ui.add_space(6.0);
            ui.label(RichText::new(&hit.title).strong());
            ui.add_space(6.0);
            ui.label("Le téléchargement rejoint un essaim BitTorrent public :");
            ui.label("• votre adresse IP et l'empreinte du torrent sont visibles des autres pairs ;");
            ui.label("• aria2 peut envoyer des morceaux pendant le transfert (il s'arrête à la fin) ;");
            ui.label("• le fichier n'est conservé que si son MD5 correspond au catalogue.");
            ui.add_space(6.0);
            ui.colored_label(ui.visuals().warn_fg_color, "Ne téléchargez que des fichiers que vous avez le droit d'obtenir.");
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Annuler").clicked() {
                    close = true;
                }
                if ui.button(RichText::new("Télécharger").strong()).clicked() {
                    start = true;
                }
            });
        });
        if start {
            self.enqueue_transfer(&hit);
        }
        if close || start {
            self.confirm_torrent = None;
        }
    }

    fn jobs_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Tâches");
            let running = self.jobs.iter().filter(|(j, _)| j.state() == JobState::Running).count();
            if running > 0 {
                ui.spinner();
                ui.weak(format!("{running} en cours"));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button("Effacer les tâches terminées").clicked() {
                    self.jobs.retain(|(j, _)| j.state() == JobState::Running);
                }
            });
        });
        egui::ScrollArea::vertical().max_height(180.0).auto_shrink([false, true]).show(ui, |ui| {
            for (i, (job, output)) in self.jobs.iter().enumerate().rev() {
                let state = job.state();
                ui.horizontal(|ui| {
                    match &state {
                        JobState::Running => {
                            ui.spinner();
                        }
                        JobState::Done(_) => {
                            ui.colored_label(Color32::from_rgb(60, 170, 90), "✔");
                        }
                        JobState::Failed(_) => {
                            ui.colored_label(ui.visuals().error_fg_color, "✖");
                        }
                        JobState::Cancelled => {
                            ui.weak("■");
                        }
                    }
                    ui.label(&job.title);
                    if state == JobState::Running {
                        ui.weak(format!("{} s", job.started.elapsed().as_secs()));
                    }
                    let detail = match &state {
                        JobState::Running => job.log.lock().unwrap().last().cloned().unwrap_or_default(),
                        JobState::Done(msg) => output.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| msg.clone()),
                        JobState::Failed(e) => e.clone(),
                        JobState::Cancelled => "Annulée".into(),
                    };
                    ui.add(egui::Label::new(RichText::new(truncate(&detail, 140)).weak()).truncate());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if state == JobState::Running && ui.small_button("Annuler").clicked() {
                            job.cancel();
                        }
                        if let JobState::Done(_) = state {
                            let path = output.clone().or_else(|| {
                                job.log.lock().unwrap().iter().rev().find_map(|l| saved_path(l))
                            });
                            if let Some(path) = path {
                                if ui.small_button("Ouvrir").clicked() {
                                    bridge::open_external(&path.display().to_string());
                                }
                            }
                        }
                    });
                });
                let log = job.log.lock().unwrap();
                if !log.is_empty() {
                    egui::CollapsingHeader::new("Journal").id_salt(("journal", i)).show(ui, |ui| {
                        for line in log.iter().rev().take(200).rev() {
                            ui.monospace(line);
                        }
                    });
                }
            }
        });
    }

    fn doi_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.heading("Article scientifique en accès libre");
        ui.add_space(4.0);
        ui.label("Swarmholler demande à OpenAlex où trouver une version en accès libre de l'article, la télécharge en HTTPS et vérifie qu'il s'agit bien d'un PDF.");
        ui.weak("Le DOI est transmis à OpenAlex et à l'hébergeur du PDF. Taille maximale : 64 Mio.");
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label("DOI");
            let r = ui.add(egui::TextEdit::singleline(&mut self.p.doi).hint_text("10.21105/joss.00024 ou https://doi.org/…").desired_width(380.0));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let doi = self.p.doi.trim().trim_start_matches("https://doi.org/").trim_start_matches("doi:").to_string();
            let valid = doi.starts_with("10.") && doi.contains('/');
            if (ui.add_enabled(valid, egui::Button::new("Télécharger le PDF")).clicked() || (enter && valid)) && valid {
                let dir = self.downloads_dir().display().to_string();
                self.cli_job(&ctx, format!("DOI {doi}"), vec!["--doi".into(), doi, "--output-dir".into(), dir]);
            }
        });
        ui.add_space(16.0);
        ui.weak("Les fichiers sont enregistrés dans l'onglet « Téléchargements ».");
    }

    fn scry_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let key = bridge::scry_key_present();
        egui::Panel::left("scry-formulaire").resizable(true).default_size(300.0).show(ui, |ui| {
            ui.add_space(4.0);
            ui.label("Interroge l'instantané d'Anna's Archive de février 2026 hébergé par Scry, sans index local.");
            ui.colored_label(ui.visuals().warn_fg_color, "Votre requête est envoyée au service Scry.");
            if !key {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    "Clé absente : définissez SCRY_API_KEY ou créez ~/.scry-key.",
                );
            }
            ui.separator();
            let f = &mut self.p.scry;
            let mut submit = false;
            for (label, value) in [("Tous les champs", &mut f.text), ("Titre", &mut f.title), ("Auteur", &mut f.author)] {
                ui.label(label);
                let r = ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY));
                submit |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            }
            ui.label("Collection");
            egui::ComboBox::from_id_salt("famille")
                .width(ui.available_width())
                .selected_text(FAMILIES.iter().find(|(k, _)| *k == f.family).map(|(_, l)| *l).unwrap_or("?"))
                .show_ui(ui, |ui| {
                    for (k, l) in FAMILIES {
                        ui.selectable_value(&mut f.family, k.to_string(), l);
                    }
                });
            ui.label("Type de document");
            egui::ComboBox::from_id_salt("type")
                .width(ui.available_width())
                .selected_text(CONTENT_TYPES.iter().find(|(k, _)| *k == f.content_type).map(|(_, l)| *l).unwrap_or("?"))
                .show_ui(ui, |ui| {
                    for (k, l) in CONTENT_TYPES {
                        ui.selectable_value(&mut f.content_type, k.to_string(), l);
                    }
                });
            ui.horizontal(|ui| {
                ui.label("Résultats max.");
                ui.add(egui::DragValue::new(&mut f.limit).range(1..=100));
            });
            ui.add_space(6.0);
            let has_terms = [&f.text, &f.title, &f.author].iter().any(|s| !s.trim().is_empty());
            let running = self.scry_pending.is_some();
            if ui.add_enabled(key && has_terms && !running, egui::Button::new("Rechercher en ligne")).clicked() || (submit && key && has_terms && !running) {
                let mut args = vec!["--scry".to_string(), "--json".into(), "-n".into(), f.limit.to_string()];
                if f.family != "all" {
                    args.extend(["--family".into(), f.family.clone()]);
                }
                if !f.content_type.is_empty() {
                    args.extend(["--content-type".into(), f.content_type.clone()]);
                }
                if !f.title.trim().is_empty() {
                    args.extend(["--title".into(), f.title.trim().into()]);
                }
                if !f.author.trim().is_empty() {
                    args.extend(["--author".into(), f.author.trim().into()]);
                }
                args.extend(f.text.split_whitespace().map(String::from));
                let cmd = bridge::cli(&self.p.settings.root, &args);
                self.scry_pending = Some(Pending::spawn(&ctx, move || bridge::run_json(cmd)));
            }
        });

        let mut search_md5 = None;
        if let Some(Ok(rows)) = &self.scry_rows {
            if let Some(row) = self.scry_selected.and_then(|i| rows.get(i)) {
                egui::Panel::right("scry-detail").resizable(true).default_size(340.0).show(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.label(RichText::new(json_str(row, "title")).heading().strong());
                        ui.label(RichText::new(json_str(row, "author")).italics());
                        ui.add_space(6.0);
                        egui::Grid::new("scry-fiche").num_columns(2).striped(true).show(ui, |ui| {
                            if let Value::Object(map) = row {
                                for (k, v) in map {
                                    let text = match v {
                                        Value::String(s) => s.clone(),
                                        Value::Null => continue,
                                        other => other.to_string(),
                                    };
                                    if text.is_empty() {
                                        continue;
                                    }
                                    ui.weak(k);
                                    ui.add(egui::Label::new(text).wrap());
                                    ui.end_row();
                                }
                            }
                        });
                        ui.add_space(8.0);
                        let md5 = json_str(row, "md5");
                        if !md5.is_empty() && ui.button("🔎 Chercher ce MD5 dans les index locaux").clicked() {
                            search_md5 = Some(md5);
                        }
                        let url = json_str(row, "url");
                        if url.starts_with("https://") && ui.button("🌐 Ouvrir le lien").clicked() {
                            bridge::open_external(&url);
                        }
                    });
                });
            }
        }

        egui::CentralPanel::default().show(ui, |ui| {
            if self.scry_pending.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Interrogation de Scry…");
                });
                return;
            }
            match &self.scry_rows {
                None => {
                    ui.weak("Les résultats de la recherche en ligne s'afficheront ici.");
                }
                Some(Err(e)) => {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                Some(Ok(rows)) if rows.is_empty() => {
                    ui.label("Aucun résultat.");
                }
                Some(Ok(rows)) => {
                    ui.strong(format!("{} résultat(s)", rows.len()));
                    ui.separator();
                    let mut clicked = None;
                    let h = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
                    TableBuilder::new(ui)
                        .id_salt("scry-table")
                        .striped(true)
                        .resizable(true)
                        .sense(Sense::click())
                        .column(Column::remainder().at_least(200.0).clip(true))
                        .column(Column::initial(180.0).clip(true))
                        .column(Column::initial(52.0))
                        .column(Column::initial(80.0).clip(true))
                        .column(Column::initial(60.0).clip(true))
                        .column(Column::initial(140.0).clip(true))
                        .header(22.0, |mut header| {
                            for t in ["Titre", "Auteur", "Année", "Langue", "Format", "Type"] {
                                header.col(|ui| {
                                    ui.strong(t);
                                });
                            }
                        })
                        .body(|body| {
                            body.rows(h, rows.len(), |mut row| {
                                let i = row.index();
                                let r = &rows[i];
                                row.set_selected(self.scry_selected == Some(i));
                                for key in ["title", "author", "year", "lang", "format", "content_type"] {
                                    row.col(|ui| {
                                        let mut v = json_str(r, key);
                                        if key == "lang" && !v.is_empty() {
                                            v = lang::label(&v);
                                        }
                                        if key == "content_type" {
                                            v = CONTENT_TYPES.iter().find(|(k, _)| *k == v).map(|(_, l)| l.to_string()).unwrap_or(v);
                                        }
                                        ui.add(egui::Label::new(or_dash(&v)).truncate().selectable(false));
                                    });
                                }
                                if row.response().clicked() {
                                    clicked = Some(i);
                                }
                            });
                        });
                    if clicked.is_some() {
                        self.scry_selected = clicked;
                    }
                }
            }
        });

        if let Some(md5) = search_md5 {
            self.p.query = Query { text: md5, ..Default::default() };
            self.tab = Tab::Search;
            self.start_search(&ctx, 0);
        }
    }

    fn downloads_ui(&mut self, ui: &mut egui::Ui) {
        let dir = self.downloads_dir();
        ui.horizontal(|ui| {
            ui.heading("Fichiers téléchargés");
            if ui.button("Actualiser").clicked() {
                self.refresh_downloads();
            }
            if ui.button("Ouvrir le dossier").clicked() {
                let _ = std::fs::create_dir_all(&dir);
                bridge::open_external(&dir.display().to_string());
            }
        });
        self.download_dir_controls(ui);
        ui.separator();
        if self.downloads.is_empty() {
            ui.label("Aucun fichier pour l'instant.");
            return;
        }
        let h = ui.text_style_height(&egui::TextStyle::Body) + 8.0;
        let mut open = None;
        TableBuilder::new(ui)
            .id_salt("telechargements")
            .striped(true)
            .column(Column::remainder().clip(true))
            .column(Column::initial(90.0))
            .column(Column::initial(130.0))
            .column(Column::initial(80.0))
            .header(22.0, |mut header| {
                for t in ["Fichier", "Taille", "Téléchargé", ""] {
                    header.col(|ui| {
                        ui.strong(t);
                    });
                }
            })
            .body(|body| {
                body.rows(h, self.downloads.len(), |mut row| {
                    let f = &self.downloads[row.index()];
                    row.col(|ui| {
                        ui.add(egui::Label::new(f.path.file_name().unwrap_or_default().to_string_lossy()).truncate());
                    });
                    row.col(|ui| {
                        ui.label(fmt_size(f.size));
                    });
                    row.col(|ui| {
                        ui.label(fmt_age(f.modified));
                    });
                    row.col(|ui| {
                        if ui.small_button("Ouvrir").clicked() {
                            open = Some(f.path.clone());
                        }
                    });
                });
            });
        if let Some(path) = open {
            bridge::open_external(&path.display().to_string());
        }
    }

    fn indexes_ui(&mut self, ui: &mut egui::Ui) {
        let root = self.root();
        let ctx = ui.ctx().clone();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Index de recherche");
                if let Some(free) = steps::free_space(&root) {
                    ui.weak(format!("· {} libres sur le disque de Swarmholler", fmt_size(free)));
                }
            });
            ui.weak("L'application interroge directement ces bases SQLite, en lecture seule.");
            ui.add_space(6.0);
            egui::Grid::new("index").num_columns(3).striped(true).spacing([16.0, 6.0]).show(ui, |ui| {
                for t in ["Catalogue", "État", "Notices"] {
                    ui.strong(t);
                }
                ui.end_row();
                for spec in catalog::SPECS {
                    let path = root.join(spec.file);
                    ui.label(spec.label);
                    if let Ok(meta) = std::fs::metadata(&path) {
                        ui.colored_label(Color32::from_rgb(60, 170, 90), format!("installé ({})", fmt_size(meta.len())));
                        ui.label(self.facets.get(spec.key).map(|f| fmt_int(f.records)).unwrap_or_else(|| "…".into()));
                    } else {
                        ui.weak("absent");
                        ui.weak("—");
                    }
                    ui.end_row();
                }
            });
            if ui.button("Recalculer les filtres (langues, formats)").clicked() {
                // Facet files only: the cover cache shares the folder.
                if let Some(dir) = catalog::cache_dir() {
                    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                        if e.file_name().to_string_lossy().starts_with("facets-") {
                            let _ = std::fs::remove_file(e.path());
                        }
                    }
                }
                self.load_facets(&ctx);
            }

            ui.separator();
            ui.heading("Construire les index");
            ui.weak(
                "Chaque étape lance un script de Swarmholler depuis son dossier. Une seule étape à la fois. \
                 Les étapes grisées attendent un prérequis.",
            );
            ui.add_space(4.0);
            let busy = self.index_run.as_ref().is_some_and(|r| r.job.state() == JobState::Running);
            let mut launch = None;
            let mut cancel = false;
            let mut clean: Option<Vec<PathBuf>> = None;
            for step in steps::STEPS {
                let state = step.state(&root);
                let run = self.index_run.as_ref().filter(|r| r.key == step.key);
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (badge, color) = match (&state, run.map(|r| r.job.state())) {
                            (_, Some(JobState::Running)) => ("En cours", ui.visuals().hyperlink_color),
                            (steps::State::Done, _) => ("Fait", Color32::from_rgb(60, 170, 90)),
                            (steps::State::Ready, _) => ("Prête", ui.visuals().text_color()),
                            (steps::State::Leftover(_), _) => ("Interrompue", ui.visuals().warn_fg_color),
                            (steps::State::Blocked(_), _) => ("Prérequis manquant", ui.visuals().weak_text_color()),
                        };
                        ui.colored_label(color, RichText::new(badge).strong());
                        ui.label(RichText::new(step.title).strong());
                        let net = match step.net {
                            steps::Net::BitTorrent => RichText::new(step.net.label()).color(ui.visuals().warn_fg_color),
                            _ => RichText::new(step.net.label()).weak(),
                        };
                        ui.label(net);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if run.is_some_and(|r| r.job.state() == JobState::Running) {
                                if ui.button("Annuler").clicked() {
                                    cancel = true;
                                }
                            } else {
                                let label = match state {
                                    steps::State::Done if step.resumable => Some("Reprendre / mettre à jour"),
                                    steps::State::Done => None,
                                    _ => Some("Lancer…"),
                                };
                                if let Some(label) = label {
                                    let ready = matches!(state, steps::State::Ready | steps::State::Done);
                                    let r = ui.add_enabled(ready && !busy, egui::Button::new(label));
                                    let r = if busy { r.on_disabled_hover_text("Une autre étape est en cours.") } else { r };
                                    if r.clicked() {
                                        launch = Some(step.key);
                                    }
                                }
                            }
                            if ui.small_button("📋").on_hover_text("Copier la commande équivalente").clicked() {
                                ui.ctx().copy_text(format!("cd {} && {}", root.display(), step.shell()));
                            }
                        });
                    });
                    ui.label(step.what);
                    ui.weak(step.cost);
                    match &state {
                        steps::State::Blocked(missing) => {
                            ui.colored_label(ui.visuals().warn_fg_color, format!("Il manque : {}", missing.join(", ")));
                        }
                        steps::State::Leftover(files) => {
                            ui.horizontal(|ui| {
                                ui.colored_label(
                                    ui.visuals().warn_fg_color,
                                    "Une construction interrompue a laissé un fichier temporaire qui bloque la suivante.",
                                );
                                let names: Vec<String> = files.iter().filter_map(|f| f.file_name()).map(|n| n.to_string_lossy().to_string()).collect();
                                if ui.add_enabled(!busy, egui::Button::new(format!("Supprimer {}", names.join(", ")))).clicked() {
                                    clean = Some(files.clone());
                                }
                            });
                        }
                        _ => {}
                    }
                    if let Some(run) = run {
                        let state = run.job.state();
                        let log = run.job.log.lock().unwrap().clone();
                        match &state {
                            JobState::Running => {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.weak(format!("{} s", run.job.started.elapsed().as_secs()));
                                    if let Some(last) = log.last() {
                                        ui.add(egui::Label::new(RichText::new(transfers::strip_ansi(last)).monospace()).truncate());
                                    }
                                });
                            }
                            JobState::Done(_) => {
                                ui.colored_label(Color32::from_rgb(60, 170, 90), "Terminé.");
                            }
                            JobState::Failed(e) => {
                                ui.colored_label(ui.visuals().error_fg_color, format!("Échec : {e}"));
                            }
                            JobState::Cancelled => {
                                ui.weak("Annulé.");
                            }
                        }
                        if !log.is_empty() {
                            egui::CollapsingHeader::new(format!("Journal ({} lignes)", log.len()))
                                .id_salt(("journal-index", step.key))
                                .default_open(state == JobState::Running)
                                .show(ui, |ui| {
                                    egui::ScrollArea::vertical().max_height(220.0).stick_to_bottom(true).show(ui, |ui| {
                                        for line in log.iter().rev().take(400).rev() {
                                            ui.monospace(transfers::strip_ansi(line));
                                        }
                                    });
                                });
                        }
                    }
                });
                ui.add_space(4.0);
            }
            if cancel {
                if let Some(run) = &self.index_run {
                    run.job.cancel();
                }
            }
            if let Some(files) = clean {
                for f in files {
                    if let Err(e) = std::fs::remove_file(&f) {
                        self.notify(format!("Suppression impossible de {} : {e}", f.display()));
                    }
                }
            }
            if let Some(key) = launch {
                self.confirm_step = Some(key);
            }

            ui.separator();
            ui.heading("Outils");
            egui::Grid::new("outils").num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
                let python = bridge::python(&root);
                let checks = [
                    ("Python", Some(python.display().to_string())),
                    ("curl", bridge::which("curl").map(|p| p.display().to_string())),
                    ("aria2c (BitTorrent)", bridge::which("aria2c").map(|p| p.display().to_string())),
                    ("xz (SciMag)", bridge::which("xz").map(|p| p.display().to_string())),
                    ("Clé Scry", bridge::scry_key_present().then(|| "présente".to_string())),
                ];
                for (name, found) in checks {
                    ui.label(name);
                    match found {
                        Some(v) => ui.colored_label(Color32::from_rgb(60, 170, 90), v),
                        None => ui.colored_label(ui.visuals().warn_fg_color, "absent"),
                    };
                    ui.end_row();
                }
            });

            ui.separator();
            ui.horizontal(|ui| {
                ui.heading("Inventaire Swarmholler");
                if self.inventory_pending.is_some() {
                    ui.spinner();
                } else if ui.button("Actualiser").clicked() {
                    let root = root.clone();
                    self.inventory_pending = Some(Pending::spawn(ui.ctx(), move || bridge::inventory(&root)));
                }
            });
            ui.weak("Sortie de inventory.py : catalogues, manifestes de torrents, partitions d'Anna's Archive, SciMag.");
            match &self.inventory {
                Some(Ok(v)) => {
                    ui.add(egui::Label::new(RichText::new(serde_json::to_string_pretty(v).unwrap_or_default()).monospace()).wrap());
                }
                Some(Err(e)) => {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                None => {}
            }
        });
    }

    fn step_modal(&mut self, ctx: &egui::Context) {
        let Some(key) = self.confirm_step else { return };
        let Some(step) = steps::STEPS.iter().find(|s| s.key == key) else { return };
        let mut close = false;
        let mut start = false;
        egui::Modal::new(egui::Id::unique("confirmer-etape")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            ui.heading(step.title);
            ui.add_space(6.0);
            ui.label(step.what);
            ui.add_space(4.0);
            egui::Grid::new("etape").num_columns(2).spacing([12.0, 4.0]).show(ui, |ui| {
                ui.weak("Réseau");
                ui.label(step.net.label());
                ui.end_row();
                ui.weak("Volume et durée");
                ui.label(step.cost);
                ui.end_row();
                ui.weak("Commande");
                ui.monospace(step.shell());
                ui.end_row();
            });
            if step.net == steps::Net::BitTorrent {
                ui.add_space(6.0);
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Votre adresse IP et l'empreinte du torrent seront visibles des autres pairs, et aria2 peut envoyer des morceaux pendant le transfert.",
                );
            }
            ui.add_space(6.0);
            ui.weak("Le journal s'affiche sous l'étape. Fermer l'application interrompt la construction.");
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("Annuler").clicked() {
                    close = true;
                }
                if ui.button(RichText::new("Lancer").strong()).clicked() {
                    start = true;
                }
            });
        });
        if start {
            let root = self.root();
            let job = Job::spawn_seq(step.title.to_string(), step.commands(&root), ctx.clone(), None);
            self.index_run = Some(IndexRun { key: step.key, job, handled: false });
        }
        if close || start {
            self.confirm_step = None;
        }
    }

    /// After a build step: reload what depends on the indexes.
    fn poll_index_run(&mut self, ctx: &egui::Context) {
        let Some(run) = &mut self.index_run else { return };
        match run.job.state() {
            JobState::Running => ctx.request_repaint_after(std::time::Duration::from_millis(500)),
            state if !run.handled => {
                run.handled = true;
                if matches!(state, JobState::Done(_)) {
                    let title = run.job.title.clone();
                    self.load_facets(ctx);
                    self.aria2 = bridge::which("aria2c").is_some();
                    let root = self.root();
                    self.inventory_pending = Some(Pending::spawn(ctx, move || bridge::inventory(&root)));
                    self.notify(format!("Étape terminée : {title}"));
                }
            }
            _ => {}
        }
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.heading("Paramètres");
        ui.add_space(6.0);
        egui::Grid::new("parametres").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
            ui.label("Dossier de Swarmholler");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.root_input).desired_width(380.0));
                if ui.button("Appliquer").clicked() {
                    let path = PathBuf::from(self.root_input.trim());
                    if bridge::looks_like_root(&path) {
                        self.p.settings.root = path;
                        self.root_error = None;
                        self.outcome = None;
                        self.load_facets(&ctx);
                        self.notify("Dossier mis à jour.");
                    } else {
                        self.root_error = Some("Ce dossier ne contient pas le programme swarmholler.".into());
                    }
                }
            });
            ui.end_row();
            if let Some(e) = &self.root_error {
                ui.label("");
                ui.colored_label(ui.visuals().error_fg_color, e);
                ui.end_row();
            }
            ui.label("Résultats par page");
            ui.add(egui::Slider::new(&mut self.p.settings.page_size, 20..=200).step_by(10.0));
            ui.end_row();
            ui.label("Dossier de téléchargement");
            ui.vertical(|ui| self.download_dir_controls(ui));
            ui.end_row();
            ui.label("Transferts BitTorrent simultanés");
            ui.add(egui::Slider::new(&mut self.p.settings.max_transfers, 1..=4));
            ui.end_row();
            ui.label("Délai BitTorrent (secondes)");
            ui.add(egui::DragValue::new(&mut self.p.settings.torrent_timeout).range(30..=7200));
            ui.end_row();
            ui.label("Couvertures");
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("couvertures")
                        .selected_text(self.p.settings.covers.label())
                        .show_ui(ui, |ui| {
                            for m in covers::Mode::ALL {
                                ui.selectable_value(&mut self.p.settings.covers, m, m.label());
                            }
                        });
                    let size: u64 = std::fs::read_dir(self.covers.dir())
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter_map(|e| e.metadata().ok())
                        .map(|m| m.len())
                        .sum();
                    if ui.button(format!("Vider le cache ({})", fmt_size(size))).clicked() {
                        self.covers.clear_cache();
                    }
                });
                ui.weak(
                    "Chaque couverture affichée envoie une requête à gutenberg.org ou à openlibrary.org (titre et auteur). \
                     Les images sont gardées en cache.",
                );
            });
            ui.end_row();
            ui.label("Thème");
            ui.horizontal(|ui| {
                let before = self.p.settings.theme;
                ui.radio_value(&mut self.p.settings.theme, Theme::System, "Système");
                ui.radio_value(&mut self.p.settings.theme, Theme::Light, "Clair");
                ui.radio_value(&mut self.p.settings.theme, Theme::Dark, "Sombre");
                if before != self.p.settings.theme {
                    self.apply_theme(&ctx);
                }
            });
            ui.end_row();
        });
        ui.add_space(12.0);
        ui.weak("Swarmholler est un projet indépendant, sans lien avec Anna's Archive. Cette interface ne fait qu'interroger ses index et appeler sa ligne de commande.");
    }
}

impl App {
    // -----------------------------------------------------------------------
    // Download folder

    fn set_download_dir(&mut self, ctx: &egui::Context, path: PathBuf) {
        match transfers::check_writable(&path) {
            Ok(()) => {
                let default = bridge::default_downloads_dir(&self.root());
                self.p.settings.download_dir = (path != default).then_some(path.clone());
                self.download_dir_input = path.display().to_string();
                self.download_dir_error = None;
                self.refresh_downloads();
                self.notify(format!("Les téléchargements iront dans {}", path.display()));
                ctx.request_repaint();
            }
            Err(e) => self.download_dir_error = Some(e),
        }
    }

    fn download_dir_controls(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if let Some(result) = self.folder_pick.as_ref().and_then(Pending::poll) {
            self.folder_pick = None;
            match result {
                Ok(Some(path)) => self.set_download_dir(&ctx, path),
                Ok(None) => {}
                Err(e) => self.download_dir_error = Some(e),
            }
        }
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.download_dir_input).desired_width(360.0));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("Appliquer").clicked() || enter {
                let path = PathBuf::from(self.download_dir_input.trim());
                if path.is_absolute() {
                    self.set_download_dir(&ctx, path);
                } else {
                    self.download_dir_error = Some("Indiquez un chemin absolu, par exemple /home/moi/Livres.".into());
                }
            }
            let picking = self.folder_pick.is_some();
            if ui.add_enabled(!picking, egui::Button::new("Parcourir…")).clicked() {
                let start = self.downloads_dir();
                self.folder_pick = Some(Pending::spawn(&ctx, move || transfers::pick_folder(&start)));
            }
            if picking {
                ui.spinner();
            }
            if self.p.settings.download_dir.is_some() && ui.button("Par défaut").on_hover_text("Dossier downloads de Swarmholler").clicked() {
                let default = bridge::default_downloads_dir(&self.root());
                self.set_download_dir(&ctx, default);
            }
        });
        if let Some(e) = &self.download_dir_error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        } else {
            ui.weak("Utilisé par BitTorrent, les articles par DOI et les téléchargements Gutenberg et arXiv.");
        }
    }

    // -----------------------------------------------------------------------
    // BitTorrent transfers

    fn enqueue_transfer(&mut self, hit: &Hit) {
        let Some(md5) = hit.md5.clone() else { return };
        if self.p.transfers.iter().any(|t| t.md5 == md5 && t.status.is_active()) {
            self.notify("Ce fichier est déjà dans la file des transferts.");
            return;
        }
        self.p.next_transfer += 1;
        self.p.transfers.push(Transfer {
            id: self.p.next_transfer,
            title: hit.title.clone(),
            author: hit.author.clone(),
            md5,
            source_id: hit.source_id.clone(),
            format: hit.format.clone(),
            torrent: hit.torrent.clone(),
            output_dir: self.downloads_dir(),
            status: Status::Queued,
            added: transfers::now(),
            finished: None,
            saved: None,
            message: String::new(),
        });
        self.notify("Ajouté aux transferts BitTorrent : voir l'onglet « Transferts ».");
    }

    fn retry_transfer(&mut self, id: u64) {
        let dir = self.downloads_dir();
        if let Some(t) = self.p.transfers.iter_mut().find(|t| t.id == id) {
            t.status = Status::Queued;
            t.message.clear();
            t.finished = None;
            t.output_dir = dir;
        }
    }

    /// Follows running jobs and starts queued transfers when a slot frees up.
    fn poll_transfers(&mut self, ctx: &egui::Context) {
        let mut changed = false;
        for t in self.p.transfers.iter_mut().filter(|t| t.status == Status::Running) {
            let Some(job) = self.transfer_jobs.get(&t.id) else {
                t.status = Status::Interrupted;
                continue;
            };
            let (status, message) = match job.state() {
                JobState::Running => continue,
                JobState::Done(msg) => (Status::Done, msg),
                JobState::Failed(e) => (Status::Failed, e),
                JobState::Cancelled => (Status::Cancelled, String::new()),
            };
            t.saved = (status == Status::Done)
                .then(|| saved_path(&message))
                .flatten();
            t.status = status;
            t.message = message;
            t.finished = Some(transfers::now());
            self.transfer_jobs.remove(&t.id);
            changed = true;
        }
        let running = self.p.transfers.iter().filter(|t| t.status == Status::Running).count();
        let slots = self.p.settings.max_transfers.saturating_sub(running);
        let root = self.root();
        let timeout = self.p.settings.torrent_timeout;
        for t in self.p.transfers.iter_mut().filter(|t| t.status == Status::Queued).take(slots) {
            if let Err(e) = transfers::check_writable(&t.output_dir) {
                t.status = Status::Failed;
                t.message = e;
                continue;
            }
            let cmd = bridge::cli(&root, &t.args(timeout));
            self.transfer_jobs.insert(t.id, Job::spawn(t.title.clone(), cmd, ctx.clone(), None));
            t.status = Status::Running;
            changed = true;
        }
        if changed {
            self.refresh_downloads();
        }
        if !self.transfer_jobs.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }

    fn transfers_ui(&mut self, ui: &mut egui::Ui) {
        let active = self.p.transfers.iter().filter(|t| t.status.is_active()).count();
        ui.horizontal(|ui| {
            ui.heading("Transferts BitTorrent");
            ui.weak(format!(
                "{active} actif(s) · {} au maximum en même temps · délai {} s",
                self.p.settings.max_transfers, self.p.settings.torrent_timeout
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Retirer les terminés").clicked() {
                    self.p.transfers.retain(|t| t.status.is_active() || t.status == Status::Failed);
                }
                if active > 0 && ui.button("Tout annuler").clicked() {
                    for t in self.p.transfers.iter_mut().filter(|t| t.status.is_active()) {
                        if let Some(job) = self.transfer_jobs.get(&t.id) {
                            job.cancel();
                        } else {
                            t.status = Status::Cancelled;
                        }
                    }
                }
            });
        });
        ui.weak(
            "Chaque transfert expose votre adresse IP aux autres pairs. aria2 ne télécharge que les morceaux \
             du fichier demandé, puis le MD5 est vérifié. La progression est actualisée toutes les 15 s.",
        );
        ui.separator();
        if self.p.transfers.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label("Aucun transfert.");
                ui.weak("Cochez « Téléchargeables uniquement » dans la recherche, puis « Télécharger via BitTorrent… » sur une fiche.");
            });
            return;
        }

        let mut cancel = None;
        let mut retry = None;
        let mut remove = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for t in self.p.transfers.iter().rev() {
                let job = self.transfer_jobs.get(&t.id);
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let color = match t.status {
                            Status::Done => Color32::from_rgb(60, 170, 90),
                            Status::Failed | Status::Interrupted => ui.visuals().error_fg_color,
                            Status::Running => ui.visuals().hyperlink_color,
                            _ => ui.visuals().weak_text_color(),
                        };
                        if t.status == Status::Running {
                            ui.spinner();
                        }
                        ui.colored_label(color, RichText::new(t.status.label()).strong());
                        ui.label(RichText::new(truncate(&t.title, 80)).strong());
                        if !t.author.is_empty() {
                            ui.weak(truncate(&t.author, 40));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if !t.status.is_active() && ui.small_button("Retirer").clicked() {
                                remove = Some(t.id);
                            }
                            if t.status.is_active() && ui.small_button("Annuler").clicked() {
                                cancel = Some(t.id);
                            }
                            if matches!(t.status, Status::Failed | Status::Cancelled | Status::Interrupted)
                                && ui.small_button("Relancer").clicked()
                            {
                                retry = Some(t.id);
                            }
                            if let Some(path) = t.saved.as_ref().filter(|p| p.is_file()) {
                                if ui.small_button("Afficher le dossier").clicked() {
                                    bridge::open_external(&path.parent().unwrap_or(path).display().to_string());
                                }
                                if ui.small_button("Ouvrir").clicked() {
                                    bridge::open_external(&path.display().to_string());
                                }
                            }
                        });
                    });
                    let mut details = vec![t.format.to_uppercase(), format!("MD5 {}", t.md5)];
                    if let Some(name) = &t.torrent {
                        details.push(name.clone());
                    }
                    ui.weak(details.join(" · "));

                    match t.status {
                        Status::Running => {
                            let log = job.map(|j| j.log.lock().unwrap().clone()).unwrap_or_default();
                            match transfers::latest_progress(&log) {
                                Some(p) => {
                                    let fraction = p.percent.map(|v| v as f32 / 100.0).unwrap_or(0.0);
                                    let mut text = match p.percent {
                                        Some(v) => format!("{v} % · {} sur {}", p.done, p.total),
                                        None => "Recherche de pairs…".to_string(),
                                    };
                                    if let Some(speed) = &p.speed {
                                        text.push_str(&format!(" · {speed}/s"));
                                    }
                                    if let Some(sd) = p.seeders {
                                        text.push_str(&format!(" · {sd} source(s)"));
                                    }
                                    if let Some(cn) = p.connections {
                                        text.push_str(&format!(" · {cn} connexion(s)"));
                                    }
                                    if let Some(eta) = &p.eta {
                                        text.push_str(&format!(" · reste {}", transfers::french_eta(eta)));
                                    }
                                    ui.add(egui::ProgressBar::new(fraction).text(text));
                                }
                                None => {
                                    ui.add(egui::ProgressBar::new(0.0).animate(true).text("Préparation : manifeste du torrent, sélection du fichier…"));
                                }
                            }
                            if let Some(job) = job {
                                ui.weak(format!("Démarré il y a {} s", job.started.elapsed().as_secs()));
                            }
                        }
                        Status::Queued => {
                            ui.weak("En attente d'une place libre.");
                        }
                        Status::Done => {
                            ui.label(t.saved.as_ref().map(|p| format!("Vérifié et enregistré : {}", p.display())).unwrap_or_else(|| t.message.clone()));
                        }
                        _ => {
                            if !t.message.is_empty() {
                                ui.colored_label(ui.visuals().warn_fg_color, transfer_hint(&t.message));
                            }
                        }
                    }
                    if let Some(job) = job {
                        let log = job.log.lock().unwrap();
                        if !log.is_empty() {
                            egui::CollapsingHeader::new("Journal").id_salt(("journal-transfert", t.id)).show(ui, |ui| {
                                for line in log.iter().rev().take(200).rev() {
                                    ui.monospace(transfers::strip_ansi(line));
                                }
                            });
                        }
                    }
                });
                ui.add_space(4.0);
            }
        });

        if let Some(id) = cancel {
            match self.transfer_jobs.get(&id) {
                Some(job) => job.cancel(),
                None => {
                    if let Some(t) = self.p.transfers.iter_mut().find(|t| t.id == id) {
                        t.status = Status::Cancelled;
                    }
                }
            }
        }
        if let Some(id) = retry {
            self.retry_transfer(id);
        }
        if let Some(id) = remove {
            self.p.transfers.retain(|t| t.id != id);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll();

        egui::Panel::top("onglets").show(ui, |ui| {
            ui.add_space(4.0);
            self.tabs_ui(ui);
            ui.add_space(2.0);
        });

        // A task just finished: the file list may have changed.
        let finished = self.jobs.iter().filter(|(j, _)| matches!(j.state(), JobState::Done(_))).count();
        if finished != self.jobs_finished {
            self.jobs_finished = finished;
            self.refresh_downloads();
        }
        self.poll_transfers(&ctx);
        self.poll_index_run(&ctx);
        self.covers.pump(&ctx);

        if !self.jobs.is_empty() {
            egui::Panel::bottom("taches").resizable(true).default_size(120.0).show(ui, |ui| {
                ui.add_space(4.0);
                self.jobs_ui(ui);
            });
            if self.jobs.iter().any(|(j, _)| j.state() == JobState::Running) {
                ctx.request_repaint_after(std::time::Duration::from_secs(1));
            }
        }

        if let Some((message, at)) = &self.toast {
            if at.elapsed().as_secs() < 4 {
                egui::Panel::bottom("message").show(ui, |ui| {
                    ui.label(message);
                });
                ctx.request_repaint_after(std::time::Duration::from_millis(500));
            } else {
                self.toast = None;
            }
        }

        match self.tab {
            Tab::Search => {
                egui::Panel::left("filtres").resizable(true).default_size(300.0).size_range(240.0..=480.0).show(ui, |ui| {
                    self.filters_ui(ui);
                });
                if self.outcome.as_ref().is_some_and(|o| !o.hits.is_empty()) {
                    egui::Panel::right("fiche").resizable(true).default_size(300.0).size_range(260.0..=560.0).show(ui, |ui| {
                        self.details_ui(ui);
                    });
                }
                egui::CentralPanel::default().show(ui, |ui| self.results_ui(ui));
            }
            Tab::Doi => {
                egui::CentralPanel::default().show(ui, |ui| self.doi_ui(ui));
            }
            Tab::Scry => self.scry_ui(ui),
            Tab::Downloads => {
                egui::CentralPanel::default().show(ui, |ui| self.downloads_ui(ui));
            }
            Tab::Transfers => {
                egui::CentralPanel::default().show(ui, |ui| self.transfers_ui(ui));
            }
            Tab::Indexes => {
                egui::CentralPanel::default().show(ui, |ui| self.indexes_ui(ui));
            }
            Tab::Settings => {
                egui::CentralPanel::default().show(ui, |ui| self.settings_ui(ui));
            }
        }

        self.torrent_modal(&ctx);
        self.step_modal(&ctx);
        #[cfg(debug_assertions)]
        self.drive_capture(&ctx);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.p);
    }

    /// Jobs run in their own process group, so they would outlive the window.
    fn on_exit(&mut self) {
        if let Some(run) = &self.index_run {
            run.job.cancel();
        }
        for job in self.transfer_jobs.values() {
            job.cancel();
        }
        for (job, _) in &self.jobs {
            job.cancel();
        }
    }
}

#[cfg(debug_assertions)]
impl App {
    /// Sample transfers in every state, for screenshots only.
    fn demo_transfers(&mut self, ctx: &egui::Context) {
        let dir = self.downloads_dir();
        let base = Transfer {
            id: 0,
            title: String::new(),
            author: "Philip K. Dick".into(),
            md5: "75932b05f511f0d326d7886342a48d35".into(),
            source_id: "50621".into(),
            format: "epub".into(),
            torrent: Some("pilimi-zlib-0-119999.torrent".into()),
            output_dir: dir.clone(),
            status: Status::Done,
            added: transfers::now(),
            finished: None,
            saved: None,
            message: String::new(),
        };
        let samples = [
            ("Ubik", Status::Running, ""),
            ("Le Maître du Haut Château", Status::Queued, ""),
            ("Substance Mort", Status::Failed, "Transfer timed out"),
            ("Blade Runner", Status::Done, ""),
        ];
        for (i, (title, status, msg)) in samples.into_iter().enumerate() {
            let id = 1000 + i as u64;
            let mut t = Transfer { id, title: title.into(), status, message: msg.into(), ..base.clone() };
            if status == Status::Running {
                let mut cmd = std::process::Command::new("sh");
                cmd.args(["-c", "echo '[#2089b0 9.6MiB/23MiB(41%) CN:12 SD:5 DL:1.1MiB ETA:12s]'; sleep 30"]);
                self.transfer_jobs.insert(id, Job::spawn(t.title.clone(), cmd, ctx.clone(), None));
            }
            if status == Status::Done {
                t.saved = Some(dir.join("75932b05f511f0d326d7886342a48d35.epub"));
            }
            if status == Status::Queued {
                // Keep it queued for the picture: no free slot.
                self.p.settings.max_transfers = 1;
            }
            self.p.transfers.push(t);
        }
    }

    /// Applies the capture script, then screenshots the window.
    fn drive_capture(&mut self, ctx: &egui::Context) {
        let Some(mut cap) = self.capture.take() else { return };
        ctx.request_repaint();
        if !cap.applied && self.facets_pending.is_none() {
            cap.applied = true;
            let mut search = false;
            for (k, v) in cap.script.clone() {
                match k.as_str() {
                    "text" => { self.p.query.text = v; search = true; }
                    "title" => { self.p.query.title = v; search = true; }
                    "author" => { self.p.query.author = v; search = true; }
                    "lang" => { self.p.query.langs.insert(v); search = true; }
                    "format" => { self.p.query.formats.insert(v); search = true; }
                    "year_min" => self.p.query.year_min = v.parse().ok(),
                    "sort_year" => self.p.query.sort = Sort::YearDesc,
                    "doi" => {
                        let dir = self.downloads_dir().display().to_string();
                        self.cli_job(ctx, format!("DOI {v}"), vec!["--doi".into(), v, "--output-dir".into(), dir]);
                    }
                    "demo_transfers" => self.demo_transfers(ctx),
                    "download_dir" => self.set_download_dir(ctx, PathBuf::from(v)),
                    "confirm_step" => self.confirm_step = steps::STEPS.iter().find(|s| s.key == v).map(|s| s.key),
                    "demo_step" => {
                        // Fake run for screenshots: no Swarmholler script is started.
                        let mut cmd = std::process::Command::new("sh");
                        cmd.args(["-c", "echo 'verified data/arxiv-metadata.parquet'; echo '3224542 distinct IDs'; sleep 30"]);
                        let key = steps::STEPS.iter().find(|s| s.key == v).map(|s| s.key).unwrap_or("arxiv");
                        self.index_run = Some(IndexRun { key, job: Job::spawn_seq("démo".into(), vec![cmd], ctx.clone(), None), handled: false });
                    }
                    "reset" => self.p.query = Query::default(),
                    "downloadable" => self.p.query.downloadable_only = true,
                    "hover_row" => cap.hover_row = v.parse().ok(),
                    "gutenberg_only" => self.p.query.sources = [Source::Gutenberg].into_iter().collect(),
                    "torrent" => self.confirm_torrent = self.outcome.as_ref().and_then(|o| o.hits.first().cloned()).map(|hit| BitTorrentRequest { hit }),
                    "tab" => {
                        self.tab = match v.as_str() {
                            "doi" => Tab::Doi,
                            "scry" => Tab::Scry,
                            "downloads" => { self.refresh_downloads(); Tab::Downloads }
                            "transfers" => Tab::Transfers,
                            "indexes" => Tab::Indexes,
                            "settings" => Tab::Settings,
                            _ => Tab::Search,
                        }
                    }
                    _ => {}
                }
            }
            if search {
                self.start_search(ctx, 0);
            }
        } else if cap.applied
            && self.pending_search.is_none()
            && self.covers.is_idle()
            && !self.jobs.iter().any(|(j, _)| j.state() == JobState::Running)
        {
            cap.settle += 1;
            if cap.settle == 3 && cap.script.iter().any(|(k, _)| k == "torrent") {
                self.confirm_torrent = self.outcome.as_ref().and_then(|o| o.hits.first().cloned()).map(|hit| BitTorrentRequest { hit });
            }
            if cap.settle > 8 {
                cap.shoot(ctx);
            }
        }
        self.capture = Some(cap);
    }
}

// ---------------------------------------------------------------------------
// Small widgets and formatting

fn welcome(ui: &mut egui::Ui, nothing_installed: bool) {
    ui.add_space(30.0);
    ui.vertical_centered(|ui| {
        ui.heading("Bibliothèque locale");
        ui.add_space(6.0);
        if nothing_installed {
            ui.label("Aucun index n'est construit. Voir l'onglet « Index locaux ».");
        } else {
            ui.label("Saisissez des mots, un titre ou un auteur, puis affinez avec les filtres.");
            ui.weak("Entrée lance la recherche. Les filtres relancent la recherche affichée.");
            ui.add_space(8.0);
            ui.weak("Astuce : collez une empreinte MD5 dans « Tous les champs » pour retrouver un fichier précis.");
        }
    });
}

fn year_input(ui: &mut egui::Ui, label: &str, value: &mut Option<i32>) -> bool {
    ui.label(label);
    let id = ui.scope_id().with(("annee", label));
    let mut text = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_else(|| value.map(|v| v.to_string()).unwrap_or_default());
    let r = ui.add(egui::TextEdit::singleline(&mut text).desired_width(52.0).hint_text("aaaa"));
    let parsed = text.trim().parse::<i32>().ok().filter(|y| (0..=2100).contains(y));
    let mut changed = false;
    if !r.has_focus() {
        // Field left: keep the valid value and resync the text.
        ui.data_mut(|d| d.remove::<String>(id));
        if r.lost_focus() {
            let new = if text.trim().is_empty() { None } else { parsed.or(*value) };
            changed = new != *value;
            *value = new;
        }
    } else {
        ui.data_mut(|d| d.insert_temp(id, text));
    }
    changed
}

/// Filterable checkbox list with counts.
fn facet_list(
    ui: &mut egui::Ui,
    id: &str,
    filter: &mut String,
    selected: &mut BTreeSet<String>,
    items: &[(String, u64)],
    label: impl Fn(&str) -> String,
) -> bool {
    let mut changed = false;
    if items.len() > 8 {
        ui.add(egui::TextEdit::singleline(filter).hint_text("Filtrer la liste…").desired_width(f32::INFINITY));
    }
    let needle = filter.trim().to_lowercase();
    egui::ScrollArea::vertical().id_salt(id).max_height(170.0).auto_shrink([false, true]).show(ui, |ui| {
        for (key, n) in items {
            let text = label(key);
            if !needle.is_empty() && !text.to_lowercase().contains(&needle) && !key.contains(&needle) {
                continue;
            }
            let mut on = selected.contains(key);
            if ui.checkbox(&mut on, format!("{text}  ({})", fmt_int(*n))).changed() {
                if on { selected.insert(key.clone()); } else { selected.remove(key); }
                changed = true;
            }
        }
    });
    changed
}

/// Full-size cover with its source, shared by the record panel and the
/// hover preview so both look the same.
fn cover_large(ui: &mut egui::Ui, uri: &str, origin: covers::Origin) {
    // Fixed width: a tooltip has no width of its own, and centring in an
    // unbounded width yields NaN positions.
    ui.allocate_ui_with_layout(egui::vec2(200.0, 290.0), Layout::top_down(Align::Center), |ui| {
        ui.add(egui::Image::new(uri).max_size(egui::vec2(160.0, 240.0)).corner_radius(4.0));
        ui.add(
            egui::Label::new(RichText::new(match origin {
                covers::Origin::Gutenberg => "Couverture : Project Gutenberg",
                covers::Origin::OpenLibrary => "Couverture indicative : Open Library (autre édition possible)",
            }).weak())
            .wrap(),
        );
    });
}

/// Full-size cover next to the pointer while it is over `response`.
/// A plain popup rather than a tooltip: tooltips wait for the pointer to rest
/// for half a second, this one shows at once and moves with the pointer.
fn hover_preview(response: &egui::Response, uri: &str, origin: covers::Origin) -> Option<egui::Id> {
    if !response.contains_pointer() {
        return None;
    }
    let popup = egui::Popup::from_response(response)
        .kind(egui::PopupKind::Tooltip)
        .at_pointer()
        .gap(12.0)
        .interactable(false)
        .open(true);
    let id = popup.get_id();
    popup.show(|ui| cover_large(ui, uri, origin));
    Some(id)
}

/// Small cover, or a neutral placeholder of the same size.
fn cover_thumb(ui: &mut egui::Ui, state: Option<&covers::State>, size: egui::Vec2) {
    match state {
        Some(covers::State::Ready(uri, _)) => {
            ui.add(egui::Image::new(uri.as_str()).fit_to_exact_size(size).corner_radius(2.0));
        }
        Some(covers::State::Loading) => {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().rect_filled(rect, 2.0, ui.visuals().faint_bg_color);
            ui.put(rect, egui::Spinner::new().size(12.0));
        }
        _ => {
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().rect_filled(rect, 2.0, ui.visuals().faint_bg_color);
            ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, "📖", egui::FontId::proportional(14.0), ui.visuals().weak_text_color());
        }
    }
}

/// Plain-French explanation for the CLI's usual BitTorrent errors.
fn transfer_hint(message: &str) -> String {
    let hint = if message.contains("No unique release mapped") {
        "Aucun torrent connu pour ce fichier : construisez releases.db (onglet « Index locaux »)."
    } else if message.contains("Already exists") {
        "Ce fichier est déjà présent dans le dossier de téléchargement."
    } else if message.contains("timed out") || message.contains("Timeout") || message.contains("délai") {
        "Délai dépassé : aucun pair n'a fourni le fichier à temps. Réessayez plus tard ou augmentez le délai."
    } else if message.contains("Insufficient space") {
        "Espace disque insuffisant (taille du fichier + 512 Mio de marge)."
    } else if message.contains("MD5") || message.contains("hash") {
        "Le fichier reçu ne correspond pas au MD5 du catalogue : il a été écarté."
    } else {
        return message.to_string();
    };
    format!("{hint}\n{message}")
}

fn availability_label(hit: &Hit) -> String {
    match (hit.gutenberg_id(), hit.arxiv_id(), hit.downloadable, &hit.torrent) {
        (Some(_), _, _, _) => "Téléchargement direct (Gutenberg)".into(),
        (_, Some(_), _, _) => "Téléchargement direct (arXiv)".into(),
        (_, _, true, Some(name)) => format!("BitTorrent : {name}"),
        (_, _, true, None) => "BitTorrent (lot vérifié au téléchargement)".into(),
        _ if hit.md5.is_some() => "Aucun torrent référencé pour ce fichier".into(),
        _ => "Aucun fichier associé (notice seule)".into(),
    }
}

fn or_dash(s: &str) -> String {
    if s.trim().is_empty() { "—".into() } else { s.to_string() }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", s.chars().take(max).collect::<String>()) }
}

fn json_str(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Saved path, parsed from CLI output (`Verified /…` or a bare path).
fn saved_path(line: &str) -> Option<PathBuf> {
    let path = PathBuf::from(line.trim().trim_start_matches("Verified ").trim());
    (path.is_absolute() && path.is_file()).then_some(path)
}


/// Integer with narrow no-break spaces as thousands separators.
pub fn fmt_int(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push('\u{202F}');
        }
        out.push(c);
    }
    out
}

fn fmt_size(bytes: u64) -> String {
    let units = ["o", "Ko", "Mo", "Go", "To"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{bytes} o") } else { format!("{:.1} {}", v, units[i]).replace('.', ",") }
}

fn fmt_age(t: SystemTime) -> String {
    let secs = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    match secs {
        0..=59 => "à l'instant".into(),
        60..=3599 => format!("il y a {} min", secs / 60),
        3600..=86_399 => format!("il y a {} h", secs / 3600),
        _ => format!("il y a {} j", secs / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drives egui headless with real pointer events.
    #[test]
    fn hover_preview_is_immediate_and_follows_the_pointer() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
        let mut frame = |pointer: Option<egui::Pos2>| {
            let mut input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            input.events.push(match pointer {
                Some(p) => egui::Event::PointerMoved(p),
                None => egui::Event::PointerGone,
            });
            let mut shown = None;
            let mut out = ctx.run_ui(input, |ui| {
                let row = ui.allocate_response(egui::vec2(600.0, 56.0), Sense::click());
                shown = hover_preview(&row, "file:///nonexistent.jpg", covers::Origin::OpenLibrary);
            });
            out.textures_delta.clear();
            (shown.is_some(), shown.and_then(|id| ctx.memory(|m| m.area_rect(id))))
        };

        // The row exists before the pointer reaches it, as in the app.
        assert!(!frame(None).0);
        // First frame with the pointer on the row, which never rested: a
        // tooltip would still be waiting for its delay.
        assert!(frame(Some(egui::pos2(100.0, 20.0))).0, "shown on the first hovered frame");
        let first = frame(Some(egui::pos2(100.0, 20.0))).1.expect("placed");
        let moved = frame(Some(egui::pos2(300.0, 30.0))).1.expect("placed");
        assert!((moved.left() - first.left() - 200.0).abs() < 1.0, "{first:?} → {moved:?}");
        // egui places it 12 px below the pointer, so the cursor never covers it.
        assert!(first.top() >= 20.0 + 12.0 - 0.5 && (first.left() - 100.0).abs() < 1.0, "{first:?}");
        assert!(!frame(Some(egui::pos2(100.0, 300.0))).0, "pointer off the row");
        assert!(!frame(None).0, "pointer left the window");
    }

    #[test]
    fn formatting() {
        assert_eq!(fmt_int(11_861_725), "11\u{202F}861\u{202F}725");
        assert_eq!(fmt_int(42), "42");
        assert_eq!(fmt_size(1_834_164_224), "1,7 Go");
    }
}
