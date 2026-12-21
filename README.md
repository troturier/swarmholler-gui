# Swarmholler GUI

A native desktop app (Rust, [egui](https://github.com/emilk/egui)) for
[Swarmholler](https://github.com/emberian/swarmholler), the offline search
engine for books and papers built from Anna's Archive dumps and other
catalogs. **The user interface is in French.**

It searches Swarmholler's SQLite indexes directly, which makes room for many
more filters than the original web page offers. Downloads, the online Scry
search and the inventory still go through Swarmholler's own Python
command line, so its verification logic is reused rather than rewritten.

> This is an unofficial companion project. It is not affiliated with the
> Swarmholler authors or with Anna's Archive.

![Search with covers and the "downloadable only" filter](docs/search.png)

## Contents

- [Features](#features)
- [How it works](#how-it-works)
- [Requirements](#requirements)
- [1. Install Swarmholler](#1-install-swarmholler)
- [2. Build the catalogs](#2-build-the-catalogs)
- [3. Build and run the app](#3-build-and-run-the-app)
- [Using the app](#using-the-app)
- [Downloads and privacy](#downloads-and-privacy)
- [Configuration and files](#configuration-and-files)
- [Troubleshooting](#troubleshooting)
- [Development](#development)
- [Limitations](#limitations)
- [Legal notice](#legal-notice)

## Features

**Search**

- Any field, title, author, words to exclude, exact phrase in the title,
  prefix matching (`ecolo` also finds `écologie`), lookup by MD5.
- Sources: Z-Library snapshot (2022), Project Gutenberg, LibGen, Z-Library 3
  (2022–2023) and arXiv. Only the indexes you have built are enabled.
- Languages: the catalogs mix English names (`french`) and ISO codes (`fr`).
  The app groups them under one French label and shows how many records each
  language has.
- Formats with record counts, plus one-click groups (e-books, PDF/DjVu,
  text/office, comics).
- Publication year range, with or without records that have no year.
- "Downloadable only": records the app can actually fetch, either over HTTPS
  (Gutenberg, arXiv) or through a torrent that is known to hold the file. A
  green arrow marks these records in the result list, and the record panel
  names the torrent.
- Sorting by relevance (bm25), catalog order, title, author or year.
- Paging, exact or capped result counts, and a history of recent searches.
- Book covers in the result list and the record panel. Hovering a result shows
  the same full-size cover next to the pointer, following it. See
  [Covers](#covers).
- Changing a filter reruns the current search. Enter runs a new one.

**Record details and actions**

- Full record, copy the MD5 or the whole record, other titles by the same
  author, search on Open Library.
- Project Gutenberg: download the EPUB or plain text over HTTPS.
- arXiv: download the PDF.
- Find the torrent that holds a file (metadata only, no peers contacted).
- BitTorrent download of one file, after a confirmation dialog.

**Other tabs**

- *Article par DOI*: open-access PDF through OpenAlex.
- *Recherche en ligne*: Scry search of the February 2026 Anna's Archive
  snapshot, with collection and document-type filters (API key required).
- *Téléchargements*: downloaded files, open them or their folder, change the
  download folder.
- *Transferts BitTorrent*: the BitTorrent queue. See
  [BitTorrent transfers](#bittorrent-transfers).
- *Index locaux*: which indexes are installed and **runs the build steps**
  for you. Each step shows its prerequisites, network use and size, asks for
  confirmation, then streams its log with a cancel button. Also shows free
  disk space, whether `curl`, `aria2c`, `xz` and a Scry key are available, and
  Swarmholler's `inventory.py` report.
- *Paramètres*: Swarmholler folder, **download folder** (typed or picked with
  the desktop's folder dialog), results per page, number of simultaneous
  BitTorrent transfers, BitTorrent timeout, light/dark/system theme.

Other long tasks (DOI, Gutenberg, arXiv, torrent lookup) show in a panel at the
bottom of the window, with a live log and a cancel button. Cancelling stops the
whole process group, including the `aria2c` or `curl` process started by the
command. Closing the window stops every running task the same way.

![Project Gutenberg record with direct downloads](docs/gutenberg.png)

## How it works

```
┌──────────────────────────── swarmholler-gui ────────────────────────────┐
│ Search, filters, facets  ──►  SQLite (read-only, immutable=1)           │
│                                swarmholler.db, libgen.db, zlib3.db,     │
│                                arxiv.db                                 │
│ Gutenberg / arXiv files  ──►  curl (HTTPS)                              │
│ DOI, BitTorrent, torrent ──►  ./swarmholler --doi / --get / --manifest  │
│ lookup, Scry, inventory       --scry --json / inventory.py (Python)     │
└─────────────────────────────────────────────────────────────────────────┘
```

- Searches run on a background thread. Each query has an 8-second budget and
  is cancelled when you start a new one.
- Facets (language and format counts) are computed once per index and cached.
  The first run on the starter catalog takes about 8 seconds.
- The app never writes to an index.

## Requirements

Tested on Ubuntu with a Wayland session. Other Linux desktops should work. The
download and file-opening code assumes a POSIX system with `xdg-open`.

| Tool | Needed for | Ubuntu package |
|---|---|---|
| Rust 1.95 or newer | building the app | [rustup](https://rustup.rs) |
| C compiler | the bundled SQLite | `build-essential` |
| Python 3.11+ with SQLite FTS5 | Swarmholler itself | `python3` |
| `venv` support or [uv](https://docs.astral.sh/uv/) | Python dependencies | `python3-venv` (or `python3.X-venv`) |
| curl | catalog downloads, Gutenberg/arXiv files | `curl` |
| aria2 | anything over BitTorrent | `aria2` |
| xz | SciMag index only | `xz-utils` |

Check that your Python has FTS5:

```sh
python3 -c "import sqlite3; sqlite3.connect(':memory:').execute('create virtual table t using fts5(x)'); print('FTS5 OK')"
```

## 1. Install Swarmholler

```sh
mkdir -p ~/Dev && cd ~/Dev
git clone https://github.com/emberian/swarmholler.git
cd swarmholler
python3 -m venv .venv
.venv/bin/python -m pip install duckdb==2.0.1 orjson isal
```

If `python3 -m venv` fails because `ensurepip` is missing, either install the
venv package (`sudo apt install python3-venv`) or use uv:

```sh
uv venv --python "$(command -v python3)" .venv
uv pip install --python .venv/bin/python duckdb==2.0.1 orjson isal
```

Quick check, no index needed (downloads one open-access paper into
`downloads/`):

```sh
./swarmholler --doi 10.21105/joss.00024
```

## 2. Build the catalogs

You can run every step below from the app's **Index locaux** tab instead of a
terminal: build the app first (step 3), open the tab, and click "Lancer…" on
each step. The tab greys out steps whose prerequisites are missing and lists
what they need. It runs one step at a time, asks for confirmation (with an
explicit warning for BitTorrent steps), and offers to delete the temporary
file an interrupted build leaves behind (`building.db`, `mapping.db`).

![Index tab with a build step waiting for confirmation](docs/indexes.png)

To use a terminal instead, run every command from the Swarmholler folder. Each index is independent:
build only what you need. Figures marked *measured* come from building on the
author's machine. The others come from
[Swarmholler's guide](https://github.com/emberian/swarmholler/blob/main/GUIDE.md).

| Index | Searched by the app | Download | Disk | Network |
|---|---|---|---|---|
| Starter catalog (`swarmholler.db`) | yes | 4.2 GiB *(measured)* | 1.7 GiB index + 4.2 GiB inputs | HTTPS (Hugging Face, Gutenberg) |
| LibGen (`libgen.db`) | yes | part of ~1.73 GiB of tables | not documented | BitTorrent |
| Sci-Hub DOI list (`aa_dois`) | used for DOI lookups | same tables | not documented | BitTorrent |
| Z-Library 3 (`zlib3.db`) | yes | Hugging Face dataset | not documented | HTTPS, BitTorrent for the file mapping |
| arXiv (`arxiv.db`) | yes | Hugging Face dataset | not documented | HTTPS |
| SciMag (`scimag`) | used by the CLI | 5.18 GB input | 2.05 GB index | HTTPS |
| Torrent mapping (`releases.db`) | needed for BitTorrent downloads and the "downloadable" filter | 21 MB *(measured)* | 66 MB *(measured)* | HTTPS (Wayback Machine) |
| Manifest index (`archive_map.db`) | widens the "downloadable" filter | up to 21.6 GB | same | Wayback Machine |
| Native shards (`native_aa`) | not yet | ~260 GB compressed | more than that | BitTorrent |

### Starter catalog (recommended first step)

Z-Library records up to August 2022 plus the Project Gutenberg catalog.
**11,861,725 records**. On the author's machine it took about 7 minutes and
produced a 1.83 GB database (*measured*). Allow about 11 GiB free during the
build.

```sh
.venv/bin/python fetch.py   # downloads 18 Parquet files + Gutenberg, checks SHA-256
.venv/bin/python build.py   # builds swarmholler.db with its FTS5 index
```

Keep the `data/*.parquet` files: the torrent mapping step reads them. A build
needs a fresh folder: `build.py` refuses to overwrite an existing
`swarmholler.db`.

### Anna's Archive tables: LibGen and Sci-Hub DOIs

These steps join a **public BitTorrent swarm** (install `aria2` first). See
[Downloads and privacy](#downloads-and-privacy).

```sh
python3 aa_sync.py bootstrap   # verifies the December inventory and metadata release
python3 aa_sync.py tables      # fetches five compressed tables, about 1.73 GiB
python3 libgen.py build        # 7.67 M LibGen fiction and non-fiction rows
python3 aa_dois.py build       # 88.3 M Sci-Hub DOI entries
```

### Torrent mapping (needed for BitTorrent downloads)

Without this step, no Z-Library record is marked as downloadable and the
BitTorrent button stays hidden: Swarmholler cannot tell which torrent holds a
file ("No unique release mapped"). It only takes a few seconds:

```sh
python3 aa_sync.py bootstrap                               # 2 pinned files over HTTPS, SHA-256 checked
.venv/bin/python map_torrents.py aa-index/torrents.json   # writes releases.db, reads data/*.parquet
```

`bootstrap` downloads the December torrent inventory and one metadata
`.torrent` from the Wayback Machine. It does not join any swarm. On the
author's machine both commands took 35 seconds and linked 5,998,794 records
to 126 torrents (*measured*). The **Index locaux** tab shows which mapping
files are present.

To mirror every torrent manifest for offline lookups (about 21.6 GB, can take
a day or more, resumable):

```sh
python3 mirror_manifests.py
python3 mirror_manifests.py --status
```

### Z-Library 3 (2022–2023)

After the starter catalog and the table download:

```sh
.venv/bin/python zlib3.py build
python3 zlib3.py map aa-index/native/*/mariadb/*zlib3_files*.dat.gz aa-index/torrents.json
```

### arXiv

```sh
.venv/bin/python arxiv_index.py build   # 3.2 M arXiv IDs with abstract and PDF links
```

### SciMag (requires `xz`)

```sh
python3 scimag.py build   # 64 M DOI-to-file candidates from the April 2017 dump
```

### Native shards

`aa_sync.py journals` / `aa_sync.py all` import Anna's Archive's own search
shards (about 260 GB). The app does not search them yet. Use Swarmholler's CLI
or web page for those. See Swarmholler's guide.

To see what is installed, open the **Index locaux** tab or run
`python3 inventory.py`.

## 3. Build and run the app

The app finds Swarmholler automatically when it lives in a subfolder of the
Swarmholler checkout. The simplest layout is `swarmholler/app`:

```sh
cd ~/Dev/swarmholler
git clone https://github.com/troturier/swarmholler-gui.git app
echo 'app/' >> .git/info/exclude      # keep Swarmholler's own git status clean
cd app
cargo build --release
./target/release/swarmholler-gui
```

If you clone it elsewhere, point it at Swarmholler:

```sh
SWARMHOLLER_ROOT=~/Dev/swarmholler ./target/release/swarmholler-gui
```

You can also change the folder later in the **Paramètres** tab.

Add it to the application menu:

```sh
sed "s|@EXEC@|$PWD/target/release/swarmholler-gui|" swarmholler-gui.desktop \
  > ~/.local/share/applications/swarmholler-gui.desktop
```

## Using the app

| Field | Example | Notes |
|---|---|---|
| Tous les champs | `left hand darkness` | Every word must match, in the title or the author |
| Tous les champs | `1da874b3519b4fe8663776188691ff20` | A 32-character MD5 looks up that exact file |
| Titre | `terre*` | A trailing `*` matches a word prefix |
| Auteur | `le guin` | |
| Exclure les mots | `résumé guide` | Removes records that contain any of these words |
| Titre : expression exacte | `main gauche` | Words must appear next to each other, in that order |

Accents are ignored (`miserables` finds `Misérables`). A word that appears in
millions of records with relevance sorting can take a few seconds. Add a
filter if a search times out.

### Covers

Covers come from two sources, cached in `~/.cache/swarmholler-gui/covers/`:

- **Project Gutenberg** covers, for Gutenberg records.
- **Open Library**: the app searches Open Library by main title and first
  author, then downloads the matching cover. It shows the work, not always
  the exact edition, and the record panel says so. French editions are found
  less often than English ones.

The Z-Library data does carry a `cover_url` for most records, but those
hosts (`covers.zlibcdn2.com`, `static.3lib.net`, an old LibGen IP) were
blocked or unreachable when this was written, and some countries block them
by court order. The app does not use them.

Hovering a row shows its cover at full size next to the pointer. The first
preview appears once the pointer rests for half a second (egui's tooltip
delay); after that it follows the pointer and switches rows immediately.

Only rows on screen trigger a lookup, two at a time. Each lookup sends the
title and author to openlibrary.org, or the book number to gutenberg.org. In
**Paramètres** you can turn covers off, limit them to Gutenberg, or clear the
cache.

### BitTorrent transfers

![BitTorrent transfer queue](docs/transfers.png)

"Télécharger via BitTorrent…" adds the file to a queue in the **Transferts
BitTorrent** tab, after a confirmation dialog. The tab title shows how many
transfers are active.

- Up to *n* transfers run at once (1 to 4, set in **Paramètres**, default 2).
  The others wait for a free slot.
- Each running transfer shows a progress bar with the downloaded size, speed,
  seeders, connections and time left, read from aria2c's output.
  Swarmholler's CLI asks aria2c for a summary every 15 seconds, so the bar
  moves in 15-second steps.
- Before aria2c starts, the bar reads "Préparation": the CLI fetches the
  torrent manifest and locates the file inside it.
- Actions: cancel one transfer or all of them, retry a failed, cancelled or
  interrupted one, open the file or its folder, remove finished entries.
- Common errors get a plain explanation: no known torrent, file already
  present, timeout, not enough disk space, MD5 mismatch.
- The list is kept across restarts. Transfers that were queued or running
  when the app closed come back as "Interrompu" and wait for you to click
  "Relancer". Nothing restarts on its own.
- Each transfer saves into the download folder chosen when it was queued.

## Downloads and privacy

| Action | What leaves your machine |
|---|---|
| Local search, filters | Nothing |
| Covers (if enabled) | Title and author to openlibrary.org, or the book number to gutenberg.org |
| Index build steps | Depends on the step: HTTPS (Hugging Face, Wayback Machine, figshare) or a public BitTorrent swarm. The tab says which before you confirm |
| Gutenberg EPUB/text, arXiv PDF | An HTTPS request to gutenberg.org or arxiv.org |
| Article par DOI | The DOI goes to OpenAlex, then a request goes to the PDF host |
| Recherche en ligne (Scry) | Your query goes to Scry |
| Locate a torrent | A request to the Wayback Machine (or DHT with the CLI's `--peers`) |
| BitTorrent download | **Your IP address and the torrent infohash are visible to every peer. aria2 may upload pieces while downloading.** It stops seeding when done |
| `aa_sync.py`, `zlib3.py map` | Same as BitTorrent download |

Files land in the download folder: `downloads/` inside the Swarmholler folder
unless you pick another one in **Paramètres** or **Téléchargements**. The app
passes it to the CLI with `--output-dir` and uses it for its own HTTPS
downloads. A BitTorrent download keeps the file only if its MD5 matches the
catalog. That proves you
got the expected bytes, not that the file is safe or correctly attributed.

## Configuration and files

| Path | Content |
|---|---|
| `~/.local/share/swarmholler-gui/app.ron` | Settings (including the download folder), last search, search history, BitTorrent transfer list |
| `~/.cache/swarmholler-gui/` | Facet cache, keyed on each index's size and date. Safe to delete |
| `~/.cache/swarmholler-gui/covers/` | Cover images (`.jpg`) and "no cover" markers (`.none`). Safe to delete |
| `SWARMHOLLER_ROOT` | Environment variable that overrides the Swarmholler folder |
| `<swarmholler>/downloads/` | Default download folder |

The **Recalculer les filtres** button in **Index locaux** clears the facet
cache after you rebuild an index.

## Troubleshooting

| Symptom | Fix |
|---|---|
| "Aucun index local" in the header | Build at least the starter catalog, then restart the app or apply the folder again in **Paramètres** |
| "Ce dossier ne contient pas le programme swarmholler" | The folder must contain the `swarmholler` script and `federation.py` |
| BitTorrent button greyed out | Install aria2: `sudo apt install aria2` |
| BitTorrent download fails with "No unique release mapped", or "Téléchargeables uniquement" only keeps Gutenberg | Build `releases.db` (see [Torrent mapping](#torrent-mapping-needed-for-bittorrent-downloads)) |
| BitTorrent download starts but never finishes | No peer is seeding that torrent right now. A catalog entry can outlive every seed. Raise the timeout in **Paramètres** or retry later |
| "Parcourir…" reports that no folder picker is installed | Install `kdialog` (KDE) or `zenity` (GNOME), or type the path and click "Appliquer" |
| "Recherche trop longue" | The query matched too much to sort within 8 seconds. Add words or filters |
| Scry tab says the key is missing | Set `SCRY_API_KEY` or create `~/.scry-key`, then restart |
| `python3 -m venv` fails | See [Install Swarmholler](#1-install-swarmholler) (uv fallback) |
| Language list empty for a while at startup | Facets are being computed (about 8 s the first time) |
| Few covers for French books | Open Library has fewer French editions. Gutenberg records always have one |
| A build step says "Interrompue" | An earlier run was cancelled and left a temporary file. Click the "Supprimer …" button under the step, then run it again |

## Development

```
src/
├── main.rs      window setup
├── app.rs       all UI code (French strings)
├── catalog.rs   per-index schemas, query builder, facets
├── covers.rs    Gutenberg and Open Library covers, disk cache
├── steps.rs     index build steps, prerequisites, free space
├── lang.rs      language normalisation and French labels
├── bridge.rs    Python CLI, curl, background jobs
├── transfers.rs BitTorrent queue records, aria2c progress parsing, folder picker
└── capture.rs   scripted screenshots (debug builds only)
```

```sh
cargo test                           # unit tests on a tiny generated database
cargo test --release -- --ignored    # timings against your real catalog, and a
                                     # local re-run of the bootstrap step
```

The ignored test looks for the catalog in the parent folder, or in
`SWARMHOLLER_ROOT`.

Debug builds can run a scripted scenario and save a screenshot, which is how
the images above were made:

```sh
cargo build
SWARMHOLLER_GUI_CAPTURE=/tmp/shot.ppm \
SWARMHOLLER_GUI_SCRIPT='reset=1;author=le guin;lang=french;format=epub;sort_year=1' \
  ./target/debug/swarmholler-gui
```

Script keys: `reset`, `text`, `title`, `author`, `lang`, `format`, `year_min`,
`sort_year`, `downloadable`, `gutenberg_only`, `doi`, `torrent`,
`download_dir`, `hover_row=<n>` (forces the hover preview open on row *n*),
`demo_transfers` (sample transfers in every state, no network),
`confirm_step=<key>` (opens a build step's confirmation), `demo_step=<key>`
(fake running step, no script started),
and `tab=doi|scry|downloads|transfers|indexes|settings`. The output is a PPM image.

## Limitations

- The `native_aa` shards and the IACR ePrint index are not searched yet.
- The LibGen, Z-Library 3 and arXiv adapters follow the schemas in
  Swarmholler's build scripts. They were tested on generated databases only.
  The starter catalog was tested on the real data.
- The Scry tab has not been tested against the live service.
- Language and format counts cover each whole index. They ignore the current
  source filter.
- Linux only for now: downloads and file opening assume `xdg-open` and a POSIX
  shell environment.

## Legal notice

Swarmholler indexes metadata from shadow libraries. Searching metadata is one
thing. Downloading copyrighted works you have no right to is another, and it
is illegal in many countries. BitTorrent transfers expose your IP address.
Only download files you are allowed to obtain. Public-domain works from
Project Gutenberg and open-access papers are the safe path, and the app
offers direct downloads for both.

## License

[MIT](LICENSE). This license covers this app only, not Swarmholler or the catalogs it indexes.
