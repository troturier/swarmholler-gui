//! Direct search in the SQLite indexes built by Swarmholler.
//!
//! Databases are opened read-only with `immutable=1`, like the Python code
//! does: the app never modifies an index.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rusqlite::{Connection, InterruptHandle, OpenFlags, params_from_iter, types::Value};
use serde::{Deserialize, Serialize};

use crate::lang;

/// A local catalog and how to query its schema.
pub struct Spec {
    pub key: &'static str,
    pub label: &'static str,
    pub file: &'static str,
    table: &'static str,
    fts: &'static str,
    rowid: &'static str,
    lang: Option<&'static str>,
    format: Option<&'static str>,
    md5: Option<&'static str>,
    /// Exact MD5 lookup condition and the expected parameter type.
    md5_lookup: Option<(&'static str, Md5Param)>,
    /// MD5 as a 16-byte blob, to match `archive_map.db`.
    md5_blob: Option<&'static str>,
    /// Records that can always be fetched over HTTPS (Gutenberg, arXiv).
    direct: Option<&'static str>,
    source: &'static str,
    extra: &'static str,
    pub build_hint: &'static str,
}

#[derive(Clone, Copy)]
enum Md5Param {
    Blob,
    Text,
}

pub const BOOKS: &str = "books";

pub const SPECS: &[Spec] = &[
    Spec {
        key: BOOKS,
        label: "Z-Library 2022 + Gutenberg",
        file: "swarmholler.db",
        table: "books",
        fts: "words",
        rowid: "id",
        lang: Some("b.lang"),
        format: Some("b.format"),
        md5: Some("lower(hex(b.md5))"),
        md5_lookup: Some(("b.md5 = ?", Md5Param::Blob)),
        md5_blob: Some("b.md5"),
        direct: Some("b.source_id < 0"),
        source: "b.source_id",
        extra: "null",
        build_hint: ".venv/bin/python fetch.py && .venv/bin/python build.py",
    },
    Spec {
        key: "libgen",
        label: "LibGen (fiction et non-fiction)",
        file: "libgen.db",
        table: "books",
        fts: "terms",
        rowid: "rowid",
        lang: Some("b.lang"),
        format: Some("b.extension"),
        md5: Some("lower(hex(b.md5))"),
        md5_lookup: Some(("b.md5 = ?", Md5Param::Blob)),
        md5_blob: Some("b.md5"),
        direct: None,
        source: "'libgenrs:'||b.family||':'||b.id",
        extra: "b.family",
        build_hint: "python3 aa_sync.py bootstrap && python3 aa_sync.py tables && python3 libgen.py build",
    },
    Spec {
        key: "zlib3",
        label: "Z-Library 3 (2022-2023)",
        file: "zlib3.db",
        table: "books",
        fts: "terms",
        rowid: "rowid",
        lang: Some("b.lang"),
        format: Some("b.format"),
        md5: Some("b.md5_reported"),
        md5_lookup: Some(("b.md5_reported = ?", Md5Param::Text)),
        md5_blob: Some("unhex(b.md5_reported)"),
        direct: None,
        source: "'zlib3:'||b.zlibrary_id",
        extra: "b.isbns",
        build_hint: ".venv/bin/python zlib3.py build",
    },
    Spec {
        key: "arxiv",
        label: "arXiv",
        file: "arxiv.db",
        table: "papers",
        fts: "terms",
        rowid: "rowid",
        lang: None,
        format: None,
        md5: None,
        md5_lookup: None,
        md5_blob: None,
        direct: Some("1"),
        source: "b.id",
        extra: "null",
        build_hint: ".venv/bin/python arxiv_index.py build",
    },
];

#[cfg(test)]
pub fn spec(key: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.key == key)
}

/// Source shown in the filters. The `books` catalog holds two of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Source {
    Zlib2022,
    Gutenberg,
    Libgen,
    Zlib3,
    Arxiv,
}

impl Source {
    pub const ALL: [Source; 5] = [
        Source::Zlib2022,
        Source::Gutenberg,
        Source::Libgen,
        Source::Zlib3,
        Source::Arxiv,
    ];

    pub fn catalog(self) -> &'static str {
        match self {
            Source::Zlib2022 | Source::Gutenberg => BOOKS,
            Source::Libgen => "libgen",
            Source::Zlib3 => "zlib3",
            Source::Arxiv => "arxiv",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Source::Zlib2022 => "Z-Library (instantané 2022)",
            Source::Gutenberg => "Project Gutenberg",
            Source::Libgen => "LibGen",
            Source::Zlib3 => "Z-Library 3 (2022-2023)",
            Source::Arxiv => "arXiv",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sort {
    Relevance,
    CatalogOrder,
    TitleAsc,
    AuthorAsc,
    YearDesc,
    YearAsc,
}

impl Sort {
    pub const ALL: [Sort; 6] = [
        Sort::Relevance,
        Sort::CatalogOrder,
        Sort::TitleAsc,
        Sort::AuthorAsc,
        Sort::YearDesc,
        Sort::YearAsc,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Sort::Relevance => "Pertinence",
            Sort::CatalogOrder => "Ordre du catalogue",
            Sort::TitleAsc => "Titre (A → Z)",
            Sort::AuthorAsc => "Auteur (A → Z)",
            Sort::YearDesc => "Année (récentes d'abord)",
            Sort::YearAsc => "Année (anciennes d'abord)",
        }
    }
}

/// Search criteria entered in the UI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Query {
    pub text: String,
    pub title: String,
    pub author: String,
    pub exclude: String,
    pub title_exact: bool,
    pub prefix: bool,
    pub sources: BTreeSet<Source>,
    /// Canonical language keys (see `lang::canonical`).
    pub langs: BTreeSet<String>,
    pub formats: BTreeSet<String>,
    pub year_min: Option<i32>,
    pub year_max: Option<i32>,
    pub include_unknown_year: bool,
    /// Only records the app can fetch: direct HTTPS or a mapped torrent.
    pub downloadable_only: bool,
    pub sort: Sort,
}

impl Default for Query {
    fn default() -> Self {
        Self {
            text: String::new(),
            title: String::new(),
            author: String::new(),
            exclude: String::new(),
            title_exact: false,
            prefix: false,
            sources: Source::ALL.into_iter().collect(),
            langs: BTreeSet::new(),
            formats: BTreeSet::new(),
            year_min: None,
            year_max: None,
            include_unknown_year: true,
            downloadable_only: false,
            sort: Sort::Relevance,
        }
    }
}

impl Query {
    pub fn is_empty(&self) -> bool {
        [&self.text, &self.title, &self.author]
            .iter()
            .all(|s| s.trim().is_empty())
            && self.langs.is_empty()
            && self.formats.is_empty()
            && self.year_min.is_none()
            && self.year_max.is_none()
    }

    /// Short summary for the history list.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        for (label, value) in [("", &self.text), ("titre : ", &self.title), ("auteur : ", &self.author)] {
            if !value.trim().is_empty() {
                parts.push(format!("{label}{}", value.trim()));
            }
        }
        if !self.langs.is_empty() {
            parts.push(
                self.langs
                    .iter()
                    .map(|l| lang::label(l))
                    .collect::<Vec<_>>()
                    .join("/"),
            );
        }
        if !self.formats.is_empty() {
            parts.push(self.formats.iter().cloned().collect::<Vec<_>>().join("/"));
        }
        match (self.year_min, self.year_max) {
            (Some(a), Some(b)) => parts.push(format!("{a}–{b}")),
            (Some(a), None) => parts.push(format!("≥ {a}")),
            (None, Some(b)) => parts.push(format!("≤ {b}")),
            _ => {}
        }
        if parts.is_empty() { "(filtres seuls)".into() } else { parts.join(" · ") }
    }
}

/// A matching record.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Hit {
    pub catalog: String,
    pub title: String,
    pub author: String,
    pub year: String,
    pub lang: String,
    pub format: String,
    pub md5: Option<String>,
    pub source_id: String,
    pub extra: Option<String>,
    #[serde(default)]
    pub downloadable: bool,
    /// Name of the torrent holding the file, when known.
    #[serde(default)]
    pub torrent: Option<String>,
}

impl Hit {
    pub fn source(&self) -> Source {
        match self.catalog.as_str() {
            BOOKS if self.source_id.starts_with('-') => Source::Gutenberg,
            BOOKS => Source::Zlib2022,
            "libgen" => Source::Libgen,
            "zlib3" => Source::Zlib3,
            _ => Source::Arxiv,
        }
    }

    pub fn gutenberg_id(&self) -> Option<u64> {
        (self.source() == Source::Gutenberg)
            .then(|| self.source_id.trim_start_matches('-').parse().ok())
            .flatten()
    }

    pub fn arxiv_id(&self) -> Option<&str> {
        (self.catalog == "arxiv").then_some(self.source_id.as_str())
    }

    /// Extra fields specific to the source catalog.
    pub fn extra_fields(&self) -> Vec<(&'static str, String)> {
        let Some(extra) = self.extra.as_deref().filter(|e| !e.is_empty()) else {
            return Vec::new();
        };
        match self.catalog.as_str() {
            "libgen" => vec![("Collection LibGen", extra.to_string())],
            "zlib3" => {
                let isbns: Vec<String> = serde_json::from_str(extra).unwrap_or_default();
                if isbns.is_empty() { Vec::new() } else { vec![("ISBN", isbns.join(", "))] }
            }
            _ => Vec::new(),
        }
    }

    pub fn year_value(&self) -> i32 {
        self.year.trim().parse().ok().filter(|y| (1..=2100).contains(y)).unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Count {
    Exact(u64),
    AtLeast(u64),
}

pub struct Outcome {
    pub hits: Vec<Hit>,
    pub has_more: bool,
    pub total: Option<Count>,
    pub elapsed: Duration,
    /// Catalogs skipped because they cannot apply an active filter.
    pub skipped: Vec<&'static str>,
}

const COUNT_CAP: u64 = 10_000;
const SEARCH_BUDGET: Duration = Duration::from_secs(8);
const COUNT_BUDGET: Duration = Duration::from_secs(3);

/// Interrupts a running search from the UI thread.
#[derive(Clone, Default)]
pub struct Canceller(Arc<Mutex<Option<InterruptHandle>>>);

impl Canceller {
    pub fn cancel(&self) {
        if let Some(handle) = self.0.lock().unwrap().as_ref() {
            handle.interrupt();
        }
    }

    fn track(&self, db: &Connection) {
        *self.0.lock().unwrap() = Some(db.get_interrupt_handle());
    }
}

/// Files that link catalog records to the torrent holding them.
pub const MAPPINGS: &[(&str, &str, &str)] = &[
    ("releases.db", "Z-Library 2022 → torrents", "python3 aa_sync.py bootstrap && .venv/bin/python map_torrents.py aa-index/torrents.json"),
    ("zlib3_files.db", "Z-Library 3 → torrents", "python3 zlib3.py map aa-index/native/*/mariadb/*zlib3_files*.dat.gz aa-index/torrents.json"),
    ("aa-index/torrents.json", "Inventaire des torrents (LibGen)", "python3 aa_sync.py bootstrap"),
    ("archive_map.db", "Index des manifestes (toutes sources)", "python3 mirror_manifests.py"),
];

/// How to tell, in SQL, whether a record can be downloaded and from which
/// torrent, given the mapping files present next to the catalog.
struct Availability {
    attach: Vec<(PathBuf, &'static str)>,
    downloadable: String,
    torrent: String,
}

fn availability(root: &Path, spec: &Spec) -> Availability {
    let mut attach = Vec::new();
    let mut conds: Vec<String> = spec.direct.iter().map(|d| d.to_string()).collect();
    let mut names: Vec<String> = Vec::new();
    let present = |file: &str| root.join(file).is_file();
    match spec.key {
        BOOKS if present("releases.db") => {
            attach.push((root.join("releases.db"), "rel"));
            conds.push("exists (select 1 from rel.links l where l.source_id = b.source_id)".into());
            names.push(
                "(select r.name from rel.links l join rel.releases r on r.id = l.release where l.source_id = b.source_id)"
                    .into(),
            );
        }
        "zlib3" if present("zlib3_files.db") => {
            attach.push((root.join("zlib3_files.db"), "zf"));
            let link = "l.zlibrary_id = b.zlibrary_id and l.md5 = b.md5_reported";
            conds.push(format!("exists (select 1 from zf.links l where {link})"));
            names.push(format!(
                "(select r.name from zf.links l join zf.releases r on r.stamp = l.stamp where {link})"
            ));
        }
        // LibGen releases are derived from the record ID and the inventory;
        // the CLI checks the file against the manifest when downloading.
        "libgen" if present("aa-index/torrents.json") => conds.push("b.md5 is not null".into()),
        _ => {}
    }
    if let Some(md5) = spec.md5_blob {
        if present("archive_map.db") {
            attach.push((root.join("archive_map.db"), "am"));
            conds.push(format!("exists (select 1 from am.files f where f.md5 = {md5})"));
            names.push(format!(
                "(select r.name from am.files f join am.releases r on r.id = f.release where f.md5 = {md5} limit 1)"
            ));
        }
    }
    Availability {
        attach,
        downloadable: if conds.is_empty() { "0".into() } else { format!("({})", conds.join(" or ")) },
        torrent: match names.len() {
            0 => "null".into(),
            1 => names.remove(0),
            _ => format!("coalesce({})", names.join(", ")),
        },
    }
}

pub fn installed(root: &Path) -> Vec<&'static Spec> {
    SPECS.iter().filter(|s| root.join(s.file).is_file()).collect()
}

fn open(path: &Path) -> Result<Connection, String> {
    let uri = format!("file:{}?mode=ro&immutable=1", path.display());
    Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("Impossible d'ouvrir {} : {e}", path.display()))
}

fn with_deadline(db: &mut Connection, budget: Duration) {
    let deadline = Instant::now() + budget;
    let _ = db.progress_handler(10_000, Some(move || Instant::now() > deadline));
}

/// Splits text into literal FTS5 tokens, like `catalog_query.py`.
fn tokens(text: &str, prefix: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.chars().take(256).peekable();
    let mut current = String::new();
    while let Some(c) = chars.next() {
        if c.is_alphanumeric() {
            current.push(c);
            if chars.peek().is_some_and(|n| n.is_alphanumeric()) {
                continue;
            }
            let star = prefix || chars.peek() == Some(&'*');
            out.push(format!("\"{current}\"{}", if star { "*" } else { "" }));
            current.clear();
        }
    }
    out.truncate(20);
    out
}

/// Builds the MATCH expression. Returns `None` without any positive term.
pub fn match_expression(q: &Query) -> Result<Option<String>, String> {
    let mut positive = tokens(&q.text, q.prefix);
    positive.extend(tokens(&q.title, q.prefix).into_iter().map(|t| format!("title:{t}")));
    positive.extend(tokens(&q.author, q.prefix).into_iter().map(|t| format!("author:{t}")));
    let negative = tokens(&q.exclude, false);
    if positive.is_empty() {
        if !negative.is_empty() {
            return Err("Les mots exclus nécessitent au moins un mot recherché.".into());
        }
        return Ok(None);
    }
    let mut expr = positive.join(" AND ");
    if !negative.is_empty() {
        expr = format!("({expr}) NOT ({})", negative.join(" OR "));
    }
    Ok(Some(expr))
}

fn is_md5(text: &str) -> bool {
    let t = text.trim().trim_start_matches("md5:");
    t.len() == 32 && t.chars().all(|c| c.is_ascii_hexdigit())
}

fn hex_to_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0))
        .collect()
}

/// SQL (FROM + WHERE) for one catalog, or `None` when an active filter
/// cannot apply to that catalog.
struct Plan {
    from_where: String,
    params: Vec<Value>,
    order: String,
}

fn plan(spec: &Spec, q: &Query, raw_langs: &[String], avail: &Availability) -> Result<Option<Plan>, String> {
    let mut conds: Vec<String> = Vec::new();
    let mut params: Vec<Value> = Vec::new();
    // Out-of-range years (typos such as "20210") count as unknown.
    let year = "(case when cast(b.year as integer) between 1 and 2100 then cast(b.year as integer) else 0 end)";

    let md5_query = is_md5(&q.text);
    let expr = if md5_query {
        let Some((cond, kind)) = spec.md5_lookup else { return Ok(None) };
        let hex = q.text.trim().trim_start_matches("md5:").to_lowercase();
        conds.push(cond.into());
        params.push(match kind {
            Md5Param::Blob => Value::Blob(hex_to_bytes(&hex)),
            Md5Param::Text => Value::Text(hex),
        });
        None
    } else {
        match_expression(q)?
    };

    let from = if let Some(expr) = &expr {
        conds.insert(0, format!("{} match ?", spec.fts));
        params.insert(0, Value::Text(expr.clone()));
        format!(
            "from {fts} join {table} b on b.{rowid} = {fts}.rowid",
            fts = spec.fts,
            table = spec.table,
            rowid = spec.rowid
        )
    } else {
        format!("from {} b", spec.table)
    };

    if !md5_query {
        if spec.key == BOOKS {
            match (q.sources.contains(&Source::Zlib2022), q.sources.contains(&Source::Gutenberg)) {
                (true, false) => conds.push("b.source_id >= 0".into()),
                (false, true) => conds.push("b.source_id < 0".into()),
                (false, false) => return Ok(None),
                (true, true) => {}
            }
        } else if !Source::ALL
            .iter()
            .any(|s| s.catalog() == spec.key && q.sources.contains(s))
        {
            return Ok(None);
        }

        if !q.langs.is_empty() {
            let Some(col) = spec.lang else { return Ok(None) };
            if raw_langs.is_empty() {
                return Ok(None);
            }
            conds.push(format!("lower(trim(coalesce({col},''))) in ({})", vec!["?"; raw_langs.len()].join(",")));
            params.extend(raw_langs.iter().map(|l| Value::Text(l.clone())));
        }
        if !q.formats.is_empty() {
            let Some(col) = spec.format else { return Ok(None) };
            conds.push(format!("lower(trim(coalesce({col},''))) in ({})", vec!["?"; q.formats.len()].join(",")));
            params.extend(q.formats.iter().map(|f| Value::Text(f.to_lowercase())));
        }
        if q.downloadable_only {
            if avail.downloadable == "0" {
                return Ok(None);
            }
            conds.push(avail.downloadable.clone());
        }
        if q.year_min.is_some() || q.year_max.is_some() {
            let lo = q.year_min.unwrap_or(i32::MIN);
            let hi = q.year_max.unwrap_or(i32::MAX);
            let unknown = if q.include_unknown_year { format!(" or {year} = 0") } else { String::new() };
            conds.push(format!("({year} between ? and ?{unknown})"));
            params.push(Value::Integer(lo.into()));
            params.push(Value::Integer(hi.into()));
        }
        if q.title_exact && !q.title.trim().is_empty() {
            let escaped = q.title.trim().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
            conds.push("b.title like ? escape '\\'".into());
            params.push(Value::Text(format!("%{escaped}%")));
        }
    }

    if conds.is_empty() {
        return Err("Saisissez au moins un mot ou choisissez un filtre.".into());
    }

    let order = match q.sort {
        Sort::Relevance if expr.is_some() => format!("{}.rank", spec.fts),
        Sort::Relevance | Sort::CatalogOrder => format!("b.{}", spec.rowid),
        Sort::TitleAsc => "b.title collate nocase".into(),
        Sort::AuthorAsc => "(trim(coalesce(b.author,'')) = ''), b.author collate nocase".into(),
        Sort::YearDesc => format!("({year} = 0), {year} desc"),
        Sort::YearAsc => format!("({year} = 0), {year} asc"),
    };

    Ok(Some(Plan {
        from_where: format!("{from} where {}", conds.join(" and ")),
        params,
        order,
    }))
}

fn map_err(e: rusqlite::Error) -> String {
    match e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::OperationInterrupted => {
            "Recherche trop longue : ajoutez des mots ou des filtres plus précis.".into()
        }
        other => format!("Erreur SQLite : {other}"),
    }
}

fn run_one(
    root: &Path,
    spec: &Spec,
    q: &Query,
    facets: Option<&Facets>,
    limit: usize,
    offset: usize,
    canceller: &Canceller,
) -> Result<Option<(Vec<Hit>, Option<Count>)>, String> {
    let raw_langs: Vec<String> = facets
        .map(|f| f.raw_langs(&q.langs))
        .unwrap_or_else(|| q.langs.iter().cloned().collect());
    let avail = availability(root, spec);
    let Some(plan) = plan(spec, q, &raw_langs, &avail)? else { return Ok(None) };
    let mut db = open(&root.join(spec.file))?;
    for (path, alias) in &avail.attach {
        db.execute(
            &format!("attach database ? as {alias}"),
            [format!("file:{}?mode=ro&immutable=1", path.display())],
        )
        .map_err(map_err)?;
    }
    canceller.track(&db);
    with_deadline(&mut db, SEARCH_BUDGET);

    let sql = format!(
        "select b.title, b.author, b.year, {lang}, {format}, {md5}, cast({source} as text), {extra}, {downloadable}, {torrent} {fw} order by {order} limit ? offset ?",
        lang = spec.lang.unwrap_or("''"),
        format = spec.format.unwrap_or("''"),
        md5 = spec.md5.unwrap_or("null"),
        source = spec.source,
        extra = spec.extra,
        downloadable = avail.downloadable,
        torrent = avail.torrent,
        fw = plan.from_where,
        order = plan.order,
    );
    let mut params = plan.params.clone();
    params.push(Value::Integer(limit as i64));
    params.push(Value::Integer(offset as i64));
    let mut stmt = db.prepare(&sql).map_err(map_err)?;
    let text = |row: &rusqlite::Row, i| -> rusqlite::Result<String> {
        Ok(match row.get_ref(i)? {
            rusqlite::types::ValueRef::Null => String::new(),
            rusqlite::types::ValueRef::Integer(n) => n.to_string(),
            rusqlite::types::ValueRef::Real(f) => f.to_string(),
            v => v.as_str().map(str::to_string).unwrap_or_default(),
        })
    };
    let hits = stmt
        .query_map(params_from_iter(params.iter()), |row| {
            Ok(Hit {
                catalog: spec.key.into(),
                title: text(row, 0)?,
                author: text(row, 1)?,
                year: text(row, 2)?,
                lang: text(row, 3)?,
                format: text(row, 4)?,
                md5: Some(text(row, 5)?).filter(|m| !m.is_empty()),
                source_id: text(row, 6)?,
                extra: Some(text(row, 7)?).filter(|m| !m.is_empty()),
                downloadable: row.get::<_, Option<i64>>(8)?.unwrap_or(0) != 0,
                torrent: Some(text(row, 9)?).filter(|m| !m.is_empty()),
            })
        })
        .map_err(map_err)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(map_err)?;

    // Capped count with its own time budget: a failure does not discard the page.
    drop(stmt);
    with_deadline(&mut db, COUNT_BUDGET);
    let count_sql = format!("select count(*) from (select 1 {} limit {})", plan.from_where, COUNT_CAP + 1);
    let total = db
        .query_row(&count_sql, params_from_iter(plan.params.iter()), |r| r.get::<_, i64>(0))
        .ok()
        .map(|n| n as u64)
        .map(|n| if n > COUNT_CAP { Count::AtLeast(COUNT_CAP) } else { Count::Exact(n) });
    Ok(Some((hits, total)))
}

/// Runs a search over the installed and selected catalogs.
pub fn search(
    root: &Path,
    q: &Query,
    facets: &BTreeMap<String, Facets>,
    page_size: usize,
    page: usize,
    canceller: &Canceller,
) -> Result<Outcome, String> {
    let start = Instant::now();
    let specs: Vec<&Spec> = installed(root)
        .into_iter()
        .filter(|s| Source::ALL.iter().any(|src| src.catalog() == s.key && q.sources.contains(src)))
        .collect();
    if specs.is_empty() {
        return Err("Aucun catalogue sélectionné n'est installé.".into());
    }
    let offset = page * page_size;
    let mut groups = Vec::new();
    let mut skipped = Vec::new();
    let mut total: Option<Count> = Some(Count::Exact(0));
    let single = specs.len() == 1;
    for spec in &specs {
        // With several catalogs, results are merged in memory: each one returns
        // every row up to the end of the requested page.
        let (limit, off) = if single { (page_size + 1, offset) } else { (offset + page_size + 1, 0) };
        match run_one(root, spec, q, facets.get(spec.key), limit, off, canceller)? {
            Some((hits, count)) => {
                total = match (total, count) {
                    (Some(Count::Exact(a)), Some(Count::Exact(b))) => Some(Count::Exact(a + b)),
                    (Some(Count::Exact(a) | Count::AtLeast(a)), Some(Count::Exact(b) | Count::AtLeast(b))) => {
                        Some(Count::AtLeast(a + b))
                    }
                    _ => None,
                };
                groups.push(hits);
            }
            None => skipped.push(spec.label),
        }
    }
    let mut hits = if single {
        groups.pop().unwrap_or_default()
    } else {
        let merged = merge(groups, q.sort);
        merged.into_iter().skip(offset).collect()
    };
    let has_more = hits.len() > page_size;
    hits.truncate(page_size);
    Ok(Outcome { hits, has_more, total, elapsed: start.elapsed(), skipped })
}

/// Merges several lists, dropping MD5 duplicates.
fn merge(groups: Vec<Vec<Hit>>, sort: Sort) -> Vec<Hit> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let longest = groups.iter().map(Vec::len).max().unwrap_or(0);
    for i in 0..longest {
        for g in &groups {
            if let Some(hit) = g.get(i) {
                let key = hit.md5.clone().unwrap_or_else(|| format!("{}:{}", hit.catalog, hit.source_id));
                if seen.insert(key) {
                    out.push(hit.clone());
                }
            }
        }
    }
    let unknown_last = |h: &Hit| h.year_value() == 0;
    match sort {
        Sort::TitleAsc => out.sort_by_key(|h| h.title.to_lowercase()),
        Sort::AuthorAsc => out.sort_by_key(|h| (h.author.trim().is_empty(), h.author.to_lowercase())),
        Sort::YearDesc => out.sort_by_key(|h| (unknown_last(h), -h.year_value())),
        Sort::YearAsc => out.sort_by_key(|h| (unknown_last(h), h.year_value())),
        Sort::Relevance | Sort::CatalogOrder => {}
    }
    out
}

// ---------------------------------------------------------------------------
// Facets: values available for the language and format filters.

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Facets {
    /// Raw value → number of records.
    pub langs: Vec<(String, u64)>,
    pub formats: Vec<(String, u64)>,
    pub records: u64,
}

impl Facets {
    /// Raw values matching a set of canonical keys.
    pub fn raw_langs(&self, keys: &BTreeSet<String>) -> Vec<String> {
        self.langs
            .iter()
            .filter(|(raw, _)| keys.contains(&lang::canonical(raw)))
            .map(|(raw, _)| raw.clone())
            .collect()
    }
}

pub fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .map(|base| base.join("swarmholler-gui"))
}

fn cache_path(root: &Path, spec: &Spec, dir: &Path) -> Option<PathBuf> {
    let meta = std::fs::metadata(root.join(spec.file)).ok()?;
    let stamp = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some(dir.join(format!("facets-{}-{}-{}.json", spec.key, meta.len(), stamp)))
}

/// Computes (or reads from cache) a catalog's facets.
/// The first run on the main catalog takes about ten seconds.
pub fn facets(root: &Path, spec: &Spec, cache_dir: Option<&Path>) -> Result<Facets, String> {
    let cache = cache_dir.and_then(|dir| cache_path(root, spec, dir));
    if let Some(found) = cache
        .as_ref()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
    {
        return Ok(found);
    }
    let db = open(&root.join(spec.file))?;
    let group = |col: Option<&str>| -> Result<Vec<(String, u64)>, String> {
        let Some(col) = col else { return Ok(Vec::new()) };
        let sql = format!(
            "select lower(trim(coalesce({col},''))) v, count(*) c from {} b group by v order by c desc",
            spec.table
        );
        let mut stmt = db.prepare(&sql).map_err(map_err)?;
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as u64)))
            .map_err(map_err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(map_err)
    };
    let langs = group(spec.lang)?;
    let formats = group(spec.format)?;
    let records = if langs.is_empty() {
        db.query_row(&format!("select count(*) from {}", spec.table), [], |r| r.get::<_, i64>(0))
            .map_err(map_err)? as u64
    } else {
        langs.iter().map(|(_, n)| n).sum()
    };
    let result = Facets { langs, formats, records };
    if let Some(path) = cache {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&path, serde_json::to_vec(&result).unwrap_or_default());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_expression() {
        let q = Query { text: "Le Guin".into(), title: "darkness".into(), exclude: "left".into(), ..Default::default() };
        assert_eq!(
            match_expression(&q).unwrap().unwrap(),
            "(\"Le\" AND \"Guin\" AND title:\"darkness\") NOT (\"left\")"
        );
        let q = Query { text: "écolo*".into(), ..Default::default() };
        assert_eq!(match_expression(&q).unwrap().unwrap(), "\"écolo\"*");
        let q = Query { exclude: "x".into(), ..Default::default() };
        assert!(match_expression(&q).is_err());
    }

    /// Tiny database with the `build.py` schema.
    fn fixture() -> (tempdir::Dir, PathBuf) {
        let dir = tempdir::Dir::new();
        let db = Connection::open(dir.0.join("swarmholler.db")).unwrap();
        db.execute_batch(
            "create table books(id integer primary key,title text,author text,year text,lang text,format text,md5 blob,source_id integer);
             insert into books values(1,'The Left Hand of Darkness','Ursula K. Le Guin','2000','english','epub',x'1da874b3519b4fe8663776188691ff20',1248518);
             insert into books values(2,'La Main gauche de la nuit','Ursula K. Le Guin','1971','french','pdf',x'00112233445566778899aabbccddeeff',555);
             insert into books values(3,'Les Misérables','Hugo, Victor','','fr','',null,-17489);
             insert into books values(4,'The Dispossessed','Ursula K. Le Guin','','english','mobi',null,777);
             create virtual table words using fts5(title,author,content='books',content_rowid='id',tokenize='unicode61 remove_diacritics 2',detail=column,columnsize=0);
             insert into words(words) values('rebuild');",
        )
        .unwrap();
        let root = dir.0.clone();
        (dir, root)
    }

    fn run(root: &Path, q: &Query) -> Vec<String> {
        search(root, q, &BTreeMap::new(), 50, 0, &Canceller::default())
            .unwrap()
            .hits
            .into_iter()
            .map(|h| h.title)
            .collect()
    }

    #[test]
    fn filters_on_main_catalog() {
        let (_dir, root) = fixture();
        let base = Query { author: "guin".into(), ..Default::default() };
        assert_eq!(run(&root, &base).len(), 3);

        let mut q = base.clone();
        q.langs.insert("french".into());
        assert_eq!(run(&root, &q), ["La Main gauche de la nuit"]);

        let mut q = base.clone();
        q.formats.insert("EPUB".into());
        assert_eq!(run(&root, &q), ["The Left Hand of Darkness"]);

        let mut q = base.clone();
        q.year_min = Some(1990);
        q.include_unknown_year = false;
        assert_eq!(run(&root, &q), ["The Left Hand of Darkness"]);

        let mut q = base.clone();
        q.sort = Sort::YearAsc;
        assert_eq!(run(&root, &q), ["La Main gauche de la nuit", "The Left Hand of Darkness", "The Dispossessed"]);

        let mut q = base.clone();
        q.exclude = "darkness".into();
        q.formats.insert("pdf".into());
        assert_eq!(run(&root, &q), ["La Main gauche de la nuit"]);

        let mut q = base.clone();
        q.title = "main gauche".into();
        q.title_exact = true;
        assert_eq!(run(&root, &q), ["La Main gauche de la nuit"]);
    }

    #[test]
    fn gutenberg_origin_and_md5() {
        let (_dir, root) = fixture();
        let mut q = Query { text: "miserables".into(), ..Default::default() };
        q.sources.remove(&Source::Gutenberg);
        assert!(run(&root, &q).is_empty());
        q.sources.insert(Source::Gutenberg);
        q.langs.insert("french".into());
        // Without facets, the raw "fr" value is not found…
        assert!(run(&root, &q).is_empty());
        // …with facets, "french" covers "fr".
        let spec = spec(BOOKS).unwrap();
        let mut facets = BTreeMap::new();
        facets.insert(BOOKS.to_string(), super::facets(&root, spec, None).unwrap());
        let out = search(&root, &q, &facets, 50, 0, &Canceller::default()).unwrap();
        assert_eq!(out.hits[0].gutenberg_id(), Some(17489));

        let q = Query { text: "1DA874B3519B4FE8663776188691FF20".into(), ..Default::default() };
        assert_eq!(run(&root, &q), ["The Left Hand of Darkness"]);
    }

    #[test]
    fn downloadable_filter() {
        let (_dir, root) = fixture();
        let guin = Query { author: "guin".into(), downloadable_only: true, ..Default::default() };
        let gutenberg = Query { text: "miserables".into(), downloadable_only: true, ..Default::default() };
        // Without a mapping, only Gutenberg records can be fetched.
        assert!(run(&root, &guin).is_empty());
        assert_eq!(run(&root, &gutenberg), ["Les Misérables"]);

        let db = Connection::open(root.join("releases.db")).unwrap();
        db.execute_batch(
            "create table releases(id integer primary key,name text unique,btih text);
             create table links(source_id integer primary key,release integer);
             insert into releases values(1,'pilimi-zlib-0-119999.torrent','d929fc6b92bd4e6e14257c2c97e1e2893d449df8');
             insert into links values(1248518,1);",
        )
        .unwrap();
        drop(db);
        let out = search(&root, &guin, &BTreeMap::new(), 50, 0, &Canceller::default()).unwrap();
        assert_eq!(out.hits.len(), 1);
        assert_eq!(out.hits[0].title, "The Left Hand of Darkness");
        assert_eq!(out.hits[0].torrent.as_deref(), Some("pilimi-zlib-0-119999.torrent"));

        // Without the filter, every record still says whether it is mapped.
        let all = Query { author: "guin".into(), sort: Sort::TitleAsc, ..Default::default() };
        let out = search(&root, &all, &BTreeMap::new(), 50, 0, &Canceller::default()).unwrap();
        let flags: Vec<bool> = out.hits.iter().map(|h| h.downloadable).collect();
        assert_eq!(flags, [false, false, true]); // La Main…, The Dispossessed, The Left Hand…
    }

    #[test]
    fn pagination() {
        let (_dir, root) = fixture();
        let q = Query { author: "guin".into(), sort: Sort::TitleAsc, ..Default::default() };
        let out = search(&root, &q, &BTreeMap::new(), 2, 0, &Canceller::default()).unwrap();
        assert!(out.has_more);
        assert!(matches!(out.total, Some(Count::Exact(3))));
        let out = search(&root, &q, &BTreeMap::new(), 2, 1, &Canceller::default()).unwrap();
        assert_eq!(out.hits.len(), 1);
        assert!(!out.has_more);
    }

    /// Minimal temporary directory, no extra dependency.
    mod tempdir {
        pub struct Dir(pub std::path::PathBuf);
        impl Dir {
            pub fn new() -> Self {
                use std::sync::atomic::{AtomicU32, Ordering};
                static N: AtomicU32 = AtomicU32::new(0);
                let p = std::env::temp_dir().join(format!(
                    "swarmholler-gui-test-{}-{}",
                    std::process::id(),
                    N.fetch_add(1, Ordering::SeqCst)
                ));
                std::fs::create_dir_all(&p).unwrap();
                Self(p)
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }
}

/// Checks against a real catalog: `cargo test --release -- --ignored`.
#[cfg(test)]
mod real {
    use super::*;

    fn root() -> PathBuf {
        std::env::var_os("SWARMHOLLER_ROOT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("..").canonicalize().unwrap())
    }

    #[test]
    #[ignore]
    fn real_catalog() {
        let root = root();
        let spec = SPECS.iter().find(|s| s.key == BOOKS).unwrap();
        let t = Instant::now();
        let f = facets(&root, spec, cache_dir().as_deref()).unwrap();
        eprintln!("facets: {} records, {} languages, {} formats in {:?}", f.records, f.langs.len(), f.formats.len(), t.elapsed());
        let mut all = BTreeMap::new();
        all.insert(BOOKS.to_string(), f);
        let cases: Vec<(&str, Query)> = vec![
            ("le guin / darkness", Query { author: "le guin".into(), title: "darkness".into(), ..Default::default() }),
            ("love, français, epub, années récentes", {
                let mut q = Query { text: "love".into(), sort: Sort::YearDesc, ..Default::default() };
                q.langs.insert("french".into());
                q.formats.insert("epub".into());
                q
            }),
            ("histoire, 1990-2000, sans année exclue, tri titre", Query { text: "histoire".into(), year_min: Some(1990), year_max: Some(2000), include_unknown_year: false, sort: Sort::TitleAsc, ..Default::default() }),
            ("filtres seuls : français + pdf", {
                let mut q = Query::default();
                q.langs.insert("french".into());
                q.formats.insert("pdf".into());
                q
            }),
            ("gutenberg seul, hugo", {
                let mut q = Query { author: "hugo".into(), ..Default::default() };
                q.sources = [Source::Gutenberg].into_iter().collect();
                q
            }),
            ("préfixe ecolo*, exclure guide", Query { text: "ecolo".into(), prefix: true, exclude: "guide".into(), ..Default::default() }),
            ("md5", Query { text: "1da874b3519b4fe8663776188691ff20".into(), ..Default::default() }),
            ("ubik, téléchargeables", Query { title: "ubik".into(), downloadable_only: true, ..Default::default() }),
            ("filtres seuls : français + téléchargeables", {
                let mut q = Query { downloadable_only: true, ..Default::default() };
                q.langs.insert("french".into());
                q
            }),
            ("love, téléchargeables, tri année", Query { text: "love".into(), downloadable_only: true, sort: Sort::YearDesc, ..Default::default() }),
            ("mot très courant 'the', pertinence", Query { text: "the".into(), ..Default::default() }),
        ];
        for (name, q) in cases {
            let out = search(&root, &q, &all, 50, 0, &Canceller::default());
            match out {
                Ok(o) => eprintln!(
                    "{name:45} {:>3} rows, total {:?}, {:?} — first: {} / {} / {}",
                    o.hits.len(), o.total, o.elapsed,
                    o.hits.first().map(|h| h.title.as_str()).unwrap_or("-"),
                    o.hits.first().map(|h| h.year.as_str()).unwrap_or("-"),
                    o.hits.first().map(|h| h.lang.as_str()).unwrap_or("-"),
                ),
                Err(e) => eprintln!("{name:45} ERROR {e}"),
            }
        }
    }
}
