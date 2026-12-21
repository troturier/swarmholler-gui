//! Bridge to the Swarmholler Python CLI for everything that is not local
//! search: downloads, Scry, inventory.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

/// Locates the Swarmholler checkout: environment variable, then ancestors of
/// the executable and of the current directory.
pub fn detect_root() -> PathBuf {
    if let Some(root) = std::env::var_os("SWARMHOLLER_ROOT") {
        return PathBuf::from(root);
    }
    let candidates = [std::env::current_exe().ok(), std::env::current_dir().ok()];
    for start in candidates.into_iter().flatten() {
        if let Some(found) = start.ancestors().find(|p| looks_like_root(p)) {
            return found.to_path_buf();
        }
    }
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Dev/swarmholler"))
        .unwrap_or_default()
}

pub fn looks_like_root(path: &Path) -> bool {
    path.join("swarmholler").is_file() && path.join("federation.py").is_file()
}

pub fn which(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?
        .to_str()?
        .split(':')
        .map(|dir| Path::new(dir).join(program))
        .find(|p| p.is_file())
}

pub fn python(root: &Path) -> PathBuf {
    let venv = root.join(".venv/bin/python");
    if venv.is_file() { venv } else { PathBuf::from("python3") }
}

pub fn scry_key_present() -> bool {
    std::env::var_os("SCRY_API_KEY").is_some()
        || std::env::var_os("HOME").is_some_and(|h| Path::new(&h).join(".scry-key").is_file())
}

/// `swarmholler …` command run from the checkout root.
pub fn cli(root: &Path, args: &[String]) -> Command {
    let mut cmd = Command::new(python(root));
    cmd.arg(root.join("swarmholler")).args(args).current_dir(root);
    cmd
}

#[derive(Clone, Debug, PartialEq)]
pub enum JobState {
    Running,
    Done(String),
    Failed(String),
    Cancelled,
}

/// Long-running task (download) whose output is followed.
pub struct Job {
    pub title: String,
    pub started: Instant,
    pub log: Arc<Mutex<Vec<String>>>,
    pub state: Arc<Mutex<JobState>>,
    child: Arc<Mutex<Option<Child>>>,
}

impl Job {
    /// `staged`: (partial file, destination), renamed on success and
    /// removed otherwise.
    pub fn spawn(title: String, cmd: Command, ctx: eframe::egui::Context, staged: Option<(PathBuf, PathBuf)>) -> Job {
        Self::spawn_seq(title, vec![cmd], ctx, staged)
    }

    /// Runs commands one after the other, stopping at the first failure.
    pub fn spawn_seq(
        title: String,
        cmds: Vec<Command>,
        ctx: eframe::egui::Context,
        staged: Option<(PathBuf, PathBuf)>,
    ) -> Job {
        let log = Arc::new(Mutex::new(Vec::new()));
        let state = Arc::new(Mutex::new(JobState::Running));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
        let (log_w, state_w, slot) = (log.clone(), state.clone(), child_slot.clone());
        std::thread::spawn(move || {
            let total = cmds.len();
            let mut outcome: Result<String, String> = Ok(String::new());
            for (n, mut cmd) in cmds.into_iter().enumerate() {
                if *state_w.lock().unwrap() != JobState::Running {
                    break;
                }
                if total > 1 {
                    log_w.lock().unwrap().push(format!("▶ Étape {}/{total} : {}", n + 1, describe(&cmd)));
                }
                cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null());
                // Unbuffered Python output so progress shows up live.
                cmd.env("PYTHONUNBUFFERED", "1");
                // Own process group: cancelling also stops aria2c or curl started underneath.
                cmd.process_group(0);
                let mut child = match cmd.spawn() {
                    Ok(child) => child,
                    Err(e) => {
                        outcome = Err(format!("Lancement impossible : {e}"));
                        break;
                    }
                };
                let readers: Vec<Box<dyn std::io::Read + Send>> =
                    vec![Box::new(child.stdout.take().unwrap()), Box::new(child.stderr.take().unwrap())];
                let pid = child.id();
                *slot.lock().unwrap() = Some(child);
                // cancel() may have run before the child was stored.
                if *state_w.lock().unwrap() != JobState::Running {
                    kill_group(pid);
                }
                let stdout_last = Arc::new(Mutex::new(String::new()));
                let stderr_last = Arc::new(Mutex::new(String::new()));
                let mut threads = Vec::new();
                for (i, reader) in readers.into_iter().enumerate() {
                    let log = log_w.clone();
                    let last = if i == 0 { stdout_last.clone() } else { stderr_last.clone() };
                    let ctx = ctx.clone();
                    threads.push(std::thread::spawn(move || {
                        for line in BufReader::new(reader).lines().map_while(Result::ok) {
                            // aria2c rewrites its progress line with \r.
                            let line = line.rsplit('\r').next().unwrap_or_default().trim_end().to_string();
                            if line.is_empty() {
                                continue;
                            }
                            *last.lock().unwrap() = line.clone();
                            log.lock().unwrap().push(line);
                            ctx.request_repaint();
                        }
                    }));
                }
                for t in threads {
                    let _ = t.join();
                }
                let status = loop {
                    let mut guard = slot.lock().unwrap();
                    let Some(child) = guard.as_mut() else { break None };
                    match child.try_wait() {
                        Ok(Some(status)) => break Some(status),
                        Ok(None) => {}
                        Err(_) => break None,
                    }
                    drop(guard);
                    std::thread::sleep(std::time::Duration::from_millis(100));
                };
                if status.is_some_and(|s| s.success()) {
                    outcome = Ok(stdout_last.lock().unwrap().clone());
                } else {
                    let err = stderr_last.lock().unwrap().clone();
                    // argparse prefixes its errors with "swarmholler: error: ".
                    let err = err.split(": error: ").last().unwrap_or(&err).to_string();
                    outcome = Err(if err.is_empty() { "Échec sans message".into() } else { err });
                    break;
                }
            }
            let mut st = state_w.lock().unwrap();
            let mut outcome = outcome;
            if let Some((part, dest)) = &staged {
                if outcome.is_ok() && *st == JobState::Running {
                    if let Err(e) = std::fs::rename(part, dest) {
                        outcome = Err(format!("Renommage impossible : {e}"));
                    }
                } else {
                    let _ = std::fs::remove_file(part);
                }
            }
            if *st == JobState::Running {
                *st = match outcome {
                    Ok(msg) => JobState::Done(msg),
                    Err(e) => JobState::Failed(e),
                };
            }
            ctx.request_repaint();
        });
        Job { title, started: Instant::now(), log, state, child: child_slot }
    }

    pub fn cancel(&self) {
        let mut st = self.state.lock().unwrap();
        if *st == JobState::Running {
            if let Some(child) = self.child.lock().unwrap().as_mut() {
                kill_group(child.id());
                let _ = child.kill();
            }
            *st = JobState::Cancelled;
        }
    }

    pub fn state(&self) -> JobState {
        self.state.lock().unwrap().clone()
    }
}

/// Stops a process group created with `process_group(0)`.
fn kill_group(pgid: u32) {
    let _ = Command::new("kill").args(["-TERM", "--", &format!("-{pgid}")]).stderr(Stdio::null()).status();
}

/// "python build.py" style label for the log.
fn describe(cmd: &Command) -> String {
    std::iter::once(cmd.get_program())
        .chain(cmd.get_args())
        .map(|a| {
            let a = a.to_string_lossy();
            a.rsplit('/').next().unwrap_or(&a).to_string()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Result of a background computation.
pub struct Pending<T>(Receiver<T>);

impl<T: Send + 'static> Pending<T> {
    pub fn spawn(ctx: &eframe::egui::Context, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
        Pending(rx)
    }

    pub fn poll(&self) -> Option<T> {
        self.0.try_recv().ok()
    }
}

/// Runs a command and decodes its JSON output.
pub fn run_json(mut cmd: Command) -> Result<serde_json::Value, String> {
    let out = cmd.stdin(Stdio::null()).output().map_err(|e| format!("Lancement impossible : {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("Échec sans message");
        return Err(line.split(": error: ").last().unwrap_or(line).to_string());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("Réponse illisible : {e}"))
}

pub fn inventory(root: &Path) -> Result<serde_json::Value, String> {
    let mut cmd = Command::new(python(root));
    cmd.arg(root.join("inventory.py")).current_dir(root);
    run_json(cmd)
}

pub struct DownloadedFile {
    pub path: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
}

/// Default download folder, the one the CLI uses without `--output-dir`.
pub fn default_downloads_dir(root: &Path) -> PathBuf {
    root.join("downloads")
}

pub fn list_downloads(dir: &Path) -> Vec<DownloadedFile> {
    let mut files: Vec<DownloadedFile> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            meta.is_file().then(|| DownloadedFile {
                path: e.path(),
                size: meta.len(),
                modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            })
        })
        .collect();
    files.sort_by(|a, b| b.modified.cmp(&a.modified));
    files
}

/// Opens a file, folder or URL with the system handler.
pub fn open_external(target: &str) {
    let _ = Command::new("xdg-open")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Direct HTTPS download (Gutenberg, arXiv) with curl into `part`.
/// `Job` does the final rename (see `staged`).
pub fn curl(url: &str, part: &Path) -> Command {
    let mut cmd = Command::new("curl");
    cmd.args(["--proto", "=https", "--fail", "--location", "--show-error", "--silent", "--max-filesize", "268435456"])
        .arg("--output")
        .arg(part)
        .arg(url);
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(job: &Job) -> JobState {
        for _ in 0..300 {
            let st = job.state();
            if st != JobState::Running {
                return st;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        job.state()
    }

    #[test]
    fn job_success_failure_and_cancel() {
        let ctx = eframe::egui::Context::default();
        let mut ok = Command::new("sh");
        ok.args(["-c", "echo progression; echo /tmp/fichier.pdf"]);
        assert_eq!(wait(&Job::spawn("ok".into(), ok, ctx.clone(), None)), JobState::Done("/tmp/fichier.pdf".into()));

        let mut ko = Command::new("sh");
        ko.args(["-c", "echo 'swarmholler: error: Expected a 32-digit MD5' >&2; exit 2"]);
        assert_eq!(wait(&Job::spawn("ko".into(), ko, ctx.clone(), None)), JobState::Failed("Expected a 32-digit MD5".into()));

        // Sequences stop at the first failure.
        let mut first = Command::new("sh");
        first.args(["-c", "echo un"]);
        let mut second = Command::new("sh");
        second.args(["-c", "echo deux >&2; exit 3"]);
        let mut third = Command::new("sh");
        third.args(["-c", "echo trois"]);
        let seq = Job::spawn_seq("seq".into(), vec![first, second, third], ctx.clone(), None);
        assert_eq!(wait(&seq), JobState::Failed("deux".into()));
        let log = seq.log.lock().unwrap().join("|");
        assert!(log.contains("un") && !log.contains("trois"), "{log}");

        // The grandchild (sleep) must go away with its parent.
        let mut long = Command::new("sh");
        long.args(["-c", "sleep 30 & wait"]);
        let job = Job::spawn("long".into(), long, ctx.clone(), None);
        std::thread::sleep(std::time::Duration::from_millis(200));
        let pgid = job.child.lock().unwrap().as_ref().unwrap().id();
        job.cancel();
        assert_eq!(wait(&job), JobState::Cancelled);
        std::thread::sleep(std::time::Duration::from_millis(200));
        let alive = Command::new("pgrep").args(["-g", &pgid.to_string()]).output().unwrap();
        assert!(alive.stdout.is_empty(), "processes left: {}", String::from_utf8_lossy(&alive.stdout));

        // Partial file: renamed on success, removed on failure.
        let dir = std::env::temp_dir().join(format!("swarmholler-gui-job-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (part, dest) = (dir.join("a.part"), dir.join("a.txt"));
        let mut write = Command::new("sh");
        write.arg("-c").arg("echo contenu > \"$1\"").arg("sh").arg(&part);
        assert!(matches!(wait(&Job::spawn("w".into(), write, ctx.clone(), Some((part.clone(), dest.clone())))), JobState::Done(_)));
        assert!(dest.is_file() && !part.exists());
        let mut fail = Command::new("sh");
        fail.arg("-c").arg("echo x > \"$1\"; exit 1").arg("sh").arg(&part);
        assert!(matches!(wait(&Job::spawn("f".into(), fail, ctx, Some((part.clone(), dir.join("b.txt"))))), JobState::Failed(_)));
        assert!(!part.exists() && !dir.join("b.txt").exists());
        std::fs::remove_file(&dest).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
