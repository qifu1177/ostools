//! Git-Ansicht: ruft das installierte `git` auf und bereitet dessen Ausgabe auf.
use crate::{msg, patch};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// So viele Revisionen zeigt der Verlauf höchstens.
const MAX_COMMITS: usize = 1000;
/// Mehr Zeilen zeigt Blame nicht.
const MAX_BLAME: usize = 10_000;
/// Längere Diffs werden abgeschnitten, sonst stockt die Oberfläche.
const MAX_DIFF: usize = 400_000;

#[derive(Serialize, Debug)]
pub struct Repo {
    pub root: String,
    /// Leer bei losgelöstem HEAD.
    pub branch: String,
    /// Leer, solange es noch keinen Commit gibt.
    pub head: String,
    pub upstream: String,
    /// "merge", "rebase", "cherry-pick" oder "revert", solange einer davon noch offen ist.
    pub operation: Option<&'static str>,
    pub ahead: u32,
    pub behind: u32,
    pub refs: Vec<Ref>,
    pub remotes: Vec<String>,
    pub stashes: Vec<Stash>,
    pub status: Vec<Change>,
    pub commits: Vec<Commit>,
    pub truncated: bool,
}

#[derive(Serialize, Debug)]
pub struct Ref {
    /// "head", "remote" oder "tag"
    pub kind: &'static str,
    pub name: String,
    pub hash: String,
}

#[derive(Serialize, Debug)]
pub struct Stash {
    pub name: String,
    pub hash: String,
    pub subject: String,
}

/// Ein geänderter Eintrag. `index` und `work` sind die Kennbuchstaben von `git status`.
#[derive(Serialize, Debug, Clone)]
pub struct Change {
    pub path: String,
    /// Früherer Name bei Umbenennungen
    pub from: Option<String>,
    pub index: char,
    pub work: char,
}

#[derive(Serialize, Debug)]
pub struct Commit {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub time: i64,
    pub subject: String,
}

#[derive(Serialize, Debug)]
pub struct Details {
    pub hash: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub committer: String,
    pub commit_time: i64,
    pub message: String,
    pub files: Vec<Change>,
}

/// Ein Commit im Verlauf einer Datei.
#[derive(Serialize, Debug)]
pub struct Revision {
    #[serde(flatten)]
    pub commit: Commit,
    /// Name der Datei in diesem Commit
    pub path: String,
    pub from: Option<String>,
    /// Kennbuchstabe wie bei `git status`
    pub code: char,
}

#[derive(Serialize, Debug)]
pub struct BlameLine {
    pub hash: String,
    pub author: String,
    pub time: i64,
    pub subject: String,
    pub text: String,
}

#[derive(Serialize, Debug)]
pub struct Blame {
    pub lines: Vec<BlameLine>,
    pub truncated: bool,
}

#[derive(Deserialize, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Target {
    /// Änderung einer Datei in einem Commit (gegen den ersten Elternteil)
    Commit { hash: String, path: String, from: Option<String> },
    /// Vorgemerkte Änderung
    Index { path: String, from: Option<String> },
    /// Noch nicht vorgemerkte Änderung
    Work { path: String, untracked: bool },
    /// Alles noch nicht Committete einer Datei, ob vorgemerkt oder nicht
    Head { path: String, from: Option<String> },
}

/// Was `git reset` außer dem Zweig mitnimmt: nichts, den Index oder auch das Arbeitsverzeichnis.
#[derive(Deserialize, Debug, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

#[derive(Deserialize, Debug)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Action {
    Stage { paths: Vec<String> },
    Unstage { paths: Vec<String> },
    /// Unversionierte Dateien in die .gitignore im Wurzelordner eintragen; mit „/“ am Ende ist es ein Ordner
    Ignore { paths: Vec<String> },
    /// Einzelne Zeilen vormerken (`target` = Arbeitsverzeichnis) oder zurücknehmen (`target` = Index).
    /// `lines` zählen im angezeigten Diff `shown`.
    Lines { target: Target, lines: Vec<usize>, shown: String },
    /// Einzelne Zeilen im Arbeitsverzeichnis verwerfen; die Felder wie bei `Lines`.
    DiscardLines { target: Target, lines: Vec<usize>, shown: String },
    Commit { message: String, amend: bool },
    Checkout { name: String },
    /// Zweig der Gegenstelle als lokalen Zweig auschecken
    Track { name: String },
    Branch { name: String, at: String },
    DeleteBranch { names: Vec<String> },
    Fetch,
    Pull,
    Push,
    Merge { name: String },
    /// Den aktuellen Zweig auf `onto` neu aufsetzen
    Rebase { onto: String },
    CherryPick { hash: String },
    /// Die Änderungen eines Commits durch einen neuen Commit zurücknehmen
    Revert { hash: String },
    /// Den aktuellen Zweig auf `hash` setzen
    Reset { hash: String, mode: ResetMode },
    /// Den offenen Vorgang fortsetzen, seinen aktuellen Commit auslassen oder ihn abbrechen
    Continue,
    Skip,
    Abort,
    Stash,
    StashApply { name: String },
    StashPop { name: String },
    StashDrop { name: String },
}

fn command(dir: &str) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        // Das bloße Ansehen soll weder den Dateiwächter aus den Einstellungen des Repositorys noch gpg starten.
        .args(["-c", "core.fsmonitor=false", "-c", "log.showSignature=false", "-c", "core.quotepath=false", "-c", "diff.suppressBlankEmpty=false"])
        // Ohne Terminal darf git nicht auf eine Eingabe warten.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        // Vorgeschlagene Nachrichten (Merge, Rebase) werden übernommen, statt einen Editor zu öffnen.
        .env("GIT_EDITOR", "true")
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

fn output(dir: &str, args: &[&str]) -> Result<Output, String> {
    if !Path::new(dir).is_absolute() || !Path::new(dir).is_dir() {
        return Err(msg("err.git_dir", &[dir]));
    }
    command(dir).args(args).output().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => msg("err.git_missing", &[]),
        _ => msg("err.git", &[&e.to_string()]),
    })
}

fn failure(out: &Output) -> String {
    let text = [&out.stderr, &out.stdout].map(|b| String::from_utf8_lossy(b).trim().to_string());
    msg("err.git", &[text.iter().find(|t| !t.is_empty()).map_or("", String::as_str)])
}

fn git(dir: &str, args: &[&str]) -> Result<String, String> {
    let out = output(dir, args)?;
    if !out.status.success() {
        return Err(failure(&out));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Welcher Vorgang nach Konflikten oder aus dem Terminal noch offen ist.
fn operation(root: &str) -> Result<Option<&'static str>, String> {
    // Rebase zuerst: Er kann selbst CHERRY_PICK_HEAD hinterlassen.
    const MARKS: [(&str, &str); 5] =
        [("rebase-merge", "rebase"), ("rebase-apply/rebasing", "rebase"), ("MERGE_HEAD", "merge"), ("CHERRY_PICK_HEAD", "cherry-pick"), ("REVERT_HEAD", "revert")];
    let mut args = vec!["rev-parse"];
    for (file, _) in MARKS {
        args.extend(["--git-path", file]);
    }
    let paths = git(root, &args)?;
    Ok(paths.lines().zip(MARKS).find(|(path, _)| Path::new(root).join(path).exists()).map(|(_, (_, op))| op))
}

/// Liest den ganzen Zustand des Repositorys, in dem `dir` liegt.
pub fn load(dir: &str) -> Result<Repo, String> {
    let top = output(dir, &["rev-parse", "--show-toplevel"])?;
    if !top.status.success() {
        // Alles andere (z. B. „dubious ownership“) soll der Benutzer im Wortlaut sehen.
        let why = String::from_utf8_lossy(&top.stderr).to_lowercase();
        return Err(if why.contains("not a git repository") || why.contains("kein git-repository") { msg("err.git_norepo", &[dir]) } else { failure(&top) });
    }
    let root = String::from_utf8_lossy(&top.stdout).trim_end_matches(['\r', '\n']).to_string();

    let head = output(&root, &["rev-parse", "--verify", "-q", "HEAD"])?;
    let head = String::from_utf8_lossy(&head.stdout).trim().to_string();
    let branch = output(&root, &["symbolic-ref", "--short", "-q", "HEAD"])?;
    let branch = String::from_utf8_lossy(&branch.stdout).trim().to_string();

    let refs = parse_refs(&git(&root, &["for-each-ref", "--format=%(refname)%00%(objectname)%00%(*objectname)", "refs/heads", "refs/remotes", "refs/tags"])?);
    let remotes = git(&root, &["remote"])?.lines().map(str::to_string).collect();
    let stashes = git(&root, &["stash", "list", "--format=%gd%x00%H%x00%gs"])?
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\0');
            Some(Stash { name: f.next()?.into(), hash: f.next()?.into(), subject: f.next()?.into() })
        })
        .collect();
    let status = parse_status(&git(&root, &["status", "--porcelain=v1", "-z", "--untracked-files=all"])?);

    // Ohne upstream scheitert rev-list; dann bleibt alles leer.
    let out = output(&root, &["rev-parse", "--abbrev-ref", "@{upstream}"])?;
    let upstream = if out.status.success() { String::from_utf8_lossy(&out.stdout).trim().to_string() } else { String::new() };
    let (mut ahead, mut behind) = (0, 0);
    if !upstream.is_empty() {
        let count = git(&root, &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"])?;
        let mut n = count.split_whitespace().map(|n| n.parse().unwrap_or(0));
        (ahead, behind) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
    }

    let limit = format!("--max-count={}", MAX_COMMITS + 1);
    let mut args = vec!["log", "-z", "--date-order", &limit, "--format=%H%x1f%P%x1f%an%x1f%at%x1f%s", "--branches", "--tags", "--remotes"];
    if !head.is_empty() {
        args.push("HEAD");
    }
    args.push("--");
    let mut commits = parse_log(&git(&root, &args)?);
    let truncated = commits.len() > MAX_COMMITS;
    commits.truncate(MAX_COMMITS);

    let operation = operation(&root)?;
    Ok(Repo { root, branch, head, upstream, operation, ahead, behind, refs, remotes, stashes, status, commits, truncated })
}

fn parse_refs(text: &str) -> Vec<Ref> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split('\0');
            let (full, object, peeled) = (f.next()?, f.next()?, f.next()?);
            let (kind, name) = if let Some(n) = full.strip_prefix("refs/heads/") {
                ("head", n)
            } else if let Some(n) = full.strip_prefix("refs/remotes/") {
                ("remote", n)
            } else {
                ("tag", full.strip_prefix("refs/tags/")?)
            };
            // origin/HEAD ist nur ein Verweis auf einen anderen Zweig.
            if kind == "remote" && name.ends_with("/HEAD") {
                return None;
            }
            // Annotierte Tags zeigen auf ein Tag-Objekt; gebraucht wird der Commit dahinter.
            let hash = if peeled.is_empty() { object } else { peeled };
            Some(Ref { kind, name: name.into(), hash: hash.into() })
        })
        .collect()
}

/// Ausgabe von `git status --porcelain=v1 -z`.
pub fn parse_status(text: &str) -> Vec<Change> {
    let mut fields = text.split('\0');
    let mut list = Vec::new();
    while let Some(f) = fields.next() {
        let mut chars = f.chars();
        let (Some(index), Some(work), Some(' ')) = (chars.next(), chars.next(), chars.next()) else { continue };
        // Bei Umbenennungen folgt der alte Name als eigenes Feld.
        let from = [index, work].iter().any(|c| matches!(c, 'R' | 'C')).then(|| fields.next().map(str::to_string)).flatten();
        list.push(Change { path: chars.as_str().into(), from, index, work });
    }
    list
}

fn parse_log(text: &str) -> Vec<Commit> {
    text.split('\0')
        .filter_map(|record| {
            let mut f = record.splitn(5, '\u{1f}');
            Some(Commit {
                hash: f.next().filter(|h| !h.is_empty())?.into(),
                parents: f.next()?.split_whitespace().map(str::to_string).collect(),
                author: f.next()?.into(),
                time: f.next()?.parse().ok()?,
                subject: f.next()?.into(),
            })
        })
        .collect()
}

fn check_hash(hash: &str) -> Result<(), String> {
    if hash.len() >= 4 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(msg("err.git_name", &[hash]))
    }
}

/// Ein Name, der mit „-“ beginnt, läse git als Option.
fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.starts_with('-') || name.contains('\0') {
        Err(msg("err.git_name", &[name]))
    } else {
        Ok(())
    }
}

fn parents(root: &str, hash: &str) -> Result<Vec<String>, String> {
    check_hash(hash)?;
    Ok(git(root, &["show", "--no-patch", "--format=%P", hash, "--"])?.split_whitespace().map(str::to_string).collect())
}

pub fn details(root: &str, hash: &str) -> Result<Details, String> {
    check_hash(hash)?;
    let text = git(root, &["show", "--no-patch", "--format=%H%x00%P%x00%an%x00%ae%x00%at%x00%cn%x00%ct%x00%B", hash, "--"])?;
    let mut f = text.splitn(8, '\0').map(str::to_string);
    let mut next = || f.next().unwrap_or_default();
    let hash = next();
    let parents: Vec<String> = next().split_whitespace().map(str::to_string).collect();
    let (author, email, time) = (next(), next(), next().parse().unwrap_or(0));
    let (committer, commit_time) = (next(), next().parse().unwrap_or(0));
    let message = next().trim_end().to_string();

    let mut args = vec!["diff-tree", "-r", "-z", "-M", "--name-status", "--no-commit-id"];
    match parents.first() {
        Some(p) => args.extend([p.as_str(), &hash]),
        None => args.extend(["--root", &hash]),
    }
    args.push("--");
    let list = git(root, &args)?;
    let mut fields = list.split('\0');
    let mut files = Vec::new();
    while let Some(code) = fields.next().and_then(|c| c.chars().next()) {
        let from = matches!(code, 'R' | 'C').then(|| fields.next().unwrap_or_default().to_string());
        let Some(path) = fields.next() else { break };
        files.push(Change { path: path.into(), from, index: code, work: ' ' });
    }
    Ok(Details { hash, parents, author, email, time, committer, commit_time, message, files })
}

/// Die Commits bis `hash`, die die Datei geändert haben, auch unter früheren Namen.
pub fn history(root: &str, hash: &str, path: &str) -> Result<Vec<Revision>, String> {
    check_hash(hash)?;
    let limit = format!("--max-count={MAX_COMMITS}");
    // U+0001 trennt die Commits; die Dateiangaben dahinter sind durch NUL getrennt.
    let format = "--format=%x01%H%x1f%P%x1f%an%x1f%at%x1f%s";
    let text = git(root, &["--literal-pathspecs", "log", "--follow", "-M", "-z", "--name-status", &limit, format, hash, "--", path])?;
    // Von neu nach alt: Vor einer Umbenennung hieß die Datei anders.
    let mut name = path.to_string();
    Ok(text
        .split('\u{1}')
        .filter_map(|record| {
            let mut fields = record.split('\0');
            let commit = parse_log(fields.next()?).pop()?;
            let code = fields.next().and_then(|c| c.trim_start().chars().next()).unwrap_or('M');
            let from = matches!(code, 'R' | 'C').then(|| fields.next().map(str::to_string)).flatten();
            let path = fields.next().filter(|p| !p.is_empty()).map_or_else(|| name.clone(), str::to_string);
            name = from.clone().unwrap_or_else(|| path.clone());
            Some(Revision { commit, path, from, code })
        })
        .collect())
}

/// Wer jede Zeile der Datei im Stand `hash` zuletzt geändert hat. `work` meint den Stand im Arbeitsverzeichnis;
/// noch nicht committete Zeilen bekommen dort eine Commit-ID aus lauter Nullen.
pub fn blame(root: &str, hash: &str, path: &str) -> Result<Blame, String> {
    let mut args = vec!["blame", "--porcelain", "--no-textconv"];
    if hash != "work" {
        check_hash(hash)?;
        args.push(hash);
    }
    args.extend(["--", path]);
    let out = output(root, &args)?;
    if !out.status.success() {
        return Err(failure(&out));
    }
    if out.stdout.contains(&0) {
        return Err(msg("err.git_binary", &[]));
    }
    Ok(parse_blame(&String::from_utf8_lossy(&out.stdout)))
}

/// Ausgabe von `git blame --porcelain`: Die Angaben zu einem Commit stehen nur bei seiner ersten Zeile.
fn parse_blame(text: &str) -> Blame {
    let mut known: HashMap<&str, (&str, i64, &str)> = HashMap::new();
    let mut lines = Vec::new();
    let mut hash = None;
    for line in text.split_terminator('\n') {
        let Some(current) = hash else {
            hash = line.split(' ').next();
            continue;
        };
        let entry = known.entry(current).or_default();
        if let Some(content) = line.strip_prefix('\t') {
            if lines.len() == MAX_BLAME {
                return Blame { lines, truncated: true };
            }
            let (author, time, subject) = *entry;
            let text = content.strip_suffix('\r').unwrap_or(content);
            lines.push(BlameLine { hash: current.into(), author: author.into(), time, subject: subject.into(), text: text.into() });
            hash = None;
        } else if let Some(v) = line.strip_prefix("author ") {
            entry.0 = v;
        } else if let Some(v) = line.strip_prefix("author-time ") {
            entry.1 = v.parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("summary ") {
            entry.2 = v;
        }
    }
    Blame { lines, truncated: false }
}

pub fn diff(root: &str, target: &Target) -> Result<String, String> {
    Ok(cut(String::from_utf8_lossy(&diff_bytes(root, target)?).into_owned()))
}

/// Der Diff unverändert, damit sich daraus auch Patches für Dateien ohne UTF-8 bauen lassen.
fn diff_bytes(root: &str, target: &Target) -> Result<Vec<u8>, String> {
    // Externe Diff-Programme und Filter aus den Einstellungen des Repositorys bleiben außen vor.
    let mut args = vec!["diff", "--no-color", "--no-ext-diff", "--no-textconv", "-M", "-U3", "--src-prefix=a/", "--dst-prefix=b/"];
    let parent;
    let (path, from) = match target {
        Target::Commit { hash, path, from } => {
            parent = parents(root, hash)?.into_iter().next();
            match &parent {
                Some(p) => args.extend([p.as_str(), hash]),
                None => args.splice(0..1, ["diff-tree", "-p", "--root", "--no-commit-id"]).for_each(drop),
            }
            if parent.is_none() {
                args.push(hash);
            }
            (path, from.as_ref())
        }
        Target::Index { path, from } => {
            args.push("--cached");
            (path, from.as_ref())
        }
        Target::Head { path, from } => {
            args.push("HEAD");
            (path, from.as_ref())
        }
        Target::Work { path, untracked } => {
            if *untracked {
                args.extend(["--no-index", "--", "/dev/null", path]);
                // --no-index meldet Unterschiede mit dem Rückgabewert 1.
                let out = output(root, &args)?;
                return match out.status.code() {
                    Some(0 | 1) => Ok(out.stdout),
                    _ => Err(failure(&out)),
                };
            }
            (path, None)
        }
    };
    args.push("--");
    args.extend(from.map(String::as_str));
    args.push(path);
    // Ein Dateiname wie „*.txt“ ist kein Muster.
    args.insert(0, "--literal-pathspecs");
    let out = output(root, &args)?;
    if !out.status.success() {
        return Err(failure(&out));
    }
    Ok(out.stdout)
}

fn apply_lines(root: &str, target: &Target, lines: &[usize], shown: &str, discard: bool) -> Result<(), String> {
    // `reverse`: rückwärts anwenden. `cached`: nur den Index ändern, nicht die Datei.
    let (reverse, cached) = match target {
        Target::Work { .. } => (discard, !discard),
        Target::Index { .. } if !discard => (true, true),
        _ => return Err(msg("err.git_lines", &[])),
    };
    let raw = diff_bytes(root, target)?;
    // Die Zeilennummern gelten nur für genau den Diff, den der Benutzer vor sich hat.
    if cut(String::from_utf8_lossy(&raw).into_owned()) != shown {
        return Err(msg("err.git_changed", &[]));
    }
    let patch = patch::select(&raw, &lines.iter().copied().collect(), reverse).ok_or_else(|| msg("err.git_lines", &[]))?;
    let mut args = vec!["apply", "--whitespace=nowarn"];
    if cached {
        args.push("--cached");
    }
    if reverse {
        args.push("-R");
    }
    let failed = |e: std::io::Error| msg("err.git", &[&e.to_string()]);
    let mut child = command(root).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(failed)?;
    // Das Ende des Blocks schließt die Eingabe, sonst wartet git weiter.
    let written = child.stdin.take().map(|mut input| input.write_all(&patch));
    let out = child.wait_with_output().map_err(failed)?;
    if !out.status.success() {
        return Err(failure(&out));
    }
    written.unwrap_or(Ok(())).map_err(failed)
}

fn cut(mut text: String) -> String {
    if text.len() > MAX_DIFF {
        let mut end = MAX_DIFF;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n…");
    }
    text
}

/// Führt eine Aktion aus, die das Repository verändert.
pub fn act(root: &str, action: &Action) -> Result<(), String> {
    let with_paths = |head: &[&str], paths: &[String]| -> Result<(), String> {
        // Ohne Pfade wirkten die Befehle auf alles.
        if paths.is_empty() {
            return Ok(());
        }
        // Nur hier, wo Pfade folgen: „stash --include-untracked“ ließe mit dieser Option die neuen Dateien liegen.
        let mut args = vec!["--literal-pathspecs"];
        args.extend_from_slice(head);
        args.push("--");
        args.extend(paths.iter().map(String::as_str));
        git(root, &args).map(drop)
    };
    let run = |args: &[&str]| git(root, args).map(drop);
    match action {
        Action::Stage { paths } => with_paths(&["add", "-A"], paths),
        Action::Unstage { paths } => with_paths(&["reset", "-q"], paths),
        Action::Ignore { paths } => ignore(root, paths),
        Action::Lines { target, lines, shown } => apply_lines(root, target, lines, shown, false),
        Action::DiscardLines { target, lines, shown } => apply_lines(root, target, lines, shown, true),
        Action::Commit { message, amend } => {
            let mut args = vec!["commit", "-m", message];
            if *amend {
                args.push("--amend");
            }
            run(&args)
        }
        Action::Checkout { name } => {
            check_name(name)?;
            run(&["checkout", name, "--"])
        }
        Action::Track { name } => {
            check_name(name)?;
            run(&["checkout", "--track", name, "--"])
        }
        Action::Branch { name, at } => {
            check_name(name)?;
            check_name(at)?;
            run(&["checkout", "-b", name, at, "--"])
        }
        // -D: Auch nicht zusammengeführte Zweige; davor warnt die Oberfläche.
        // Lässt sich einer nicht löschen, löscht git die übrigen trotzdem und meldet den Fehler.
        Action::DeleteBranch { names } => {
            names.iter().try_for_each(|name| check_name(name))?;
            // Ohne Namen meldet git einen Fehler.
            if names.is_empty() {
                return Ok(());
            }
            let mut args = vec!["branch", "-D"];
            args.extend(names.iter().map(String::as_str));
            run(&args)
        }
        Action::Fetch => run(&["fetch", "--all", "--prune"]),
        // Nur vorspulen; ein Merge oder Rebase bleibt eine bewusste Entscheidung im Terminal.
        Action::Pull => run(&["pull", "--ff-only"]),
        Action::Push => push(root),
        Action::Merge { name } => {
            check_name(name)?;
            run(&["merge", "--no-edit", name])
        }
        Action::Rebase { onto } => {
            check_name(onto)?;
            run(&["rebase", onto])
        }
        Action::CherryPick { hash } => pick(root, &["cherry-pick"], hash),
        Action::Revert { hash } => pick(root, &["revert", "--no-edit"], hash),
        Action::Reset { hash, mode } => {
            check_hash(hash)?;
            let flag = match mode {
                ResetMode::Soft => "--soft",
                ResetMode::Mixed => "--mixed",
                ResetMode::Hard => "--hard",
            };
            run(&["reset", "-q", flag, hash, "--"])
        }
        Action::Continue => resume(root, "--continue"),
        Action::Skip => resume(root, "--skip"),
        Action::Abort => resume(root, "--abort"),
        Action::Stash => run(&["stash", "push", "--include-untracked"]),
        Action::StashApply { name } => {
            check_name(name)?;
            run(&["stash", "apply", name])
        }
        Action::StashPop { name } => {
            check_name(name)?;
            run(&["stash", "pop", name])
        }
        Action::StashDrop { name } => {
            check_name(name)?;
            run(&["stash", "drop", name])
        }
    }
}

fn ignore(root: &str, paths: &[String]) -> Result<(), String> {
    let status = parse_status(&git(root, &["status", "--porcelain=v1", "-z", "--untracked-files=all"])?);
    let mut added = String::new();
    for path in paths {
        // Versionierte Dateien ignoriert git nicht, und ein Zeilenumbruch ergäbe ein zweites Muster.
        let new = |c: &Change| c.index == '?' && (c.path == *path || (path.ends_with('/') && c.path.starts_with(path.as_str())));
        if path.contains(['\n', '\r']) || !status.iter().any(new) {
            return Err(msg("err.git_name", &[path]));
        }
        // Der „/“ am Anfang bindet das Muster an genau diesen Pfad; er entschärft auch „#“ und „!“.
        added.push('/');
        let name = path.trim_end_matches(' ');
        for c in name.chars() {
            if matches!(c, '\\' | '*' | '?' | '[') {
                added.push('\\');
            }
            added.push(c);
        }
        // Leerzeichen am Ende zählen nur mit „\“.
        added.push_str(&"\\ ".repeat(path.len() - name.len()));
        added.push('\n');
    }
    if added.is_empty() {
        return Ok(());
    }
    let file = Path::new(root).join(".gitignore");
    let failed = |e: std::io::Error| msg("err.git", &[&e.to_string()]);
    // Ein Link könnte aus dem Repository herausführen.
    if file.is_symlink() {
        return Err(msg("err.git_name", &[".gitignore"]));
    }
    let old = match std::fs::read(&file) {
        Ok(old) => old,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(failed(e)),
    };
    if old.last().is_some_and(|&b| b != b'\n') {
        added.insert(0, '\n');
    }
    let mut out = std::fs::OpenOptions::new().append(true).create(true).open(&file).map_err(failed)?;
    out.write_all(added.as_bytes()).map_err(failed)
}

/// Cherry-Pick oder Revert eines Commits. Bei einem Merge-Commit zählen die Änderungen gegenüber dem ersten Elternteil.
fn pick(root: &str, command: &[&str], hash: &str) -> Result<(), String> {
    let mainline: &[&str] = if parents(root, hash)?.len() > 1 { &["-m", "1"] } else { &[] };
    git(root, &[command, mainline, &[hash]].concat()).map(drop)
}

fn resume(root: &str, flag: &str) -> Result<(), String> {
    let op = operation(root)?.ok_or_else(|| msg("err.git_noop", &[]))?;
    git(root, &[op, flag]).map(drop)
}

fn push(root: &str) -> Result<(), String> {
    if output(root, &["rev-parse", "--abbrev-ref", "@{upstream}"])?.status.success() {
        return git(root, &["push"]).map(drop);
    }
    // Neuer Zweig: auf origin (sonst die erste Gegenstelle) anlegen und verfolgen.
    let branch = git(root, &["symbolic-ref", "--short", "HEAD"])?;
    let remotes = git(root, &["remote"])?;
    let remote = remotes.lines().find(|r| *r == "origin").or_else(|| remotes.lines().next()).ok_or_else(|| msg("err.git_noremote", &[]))?;
    git(root, &["push", "-u", remote, branch.trim()]).map(drop)
}
