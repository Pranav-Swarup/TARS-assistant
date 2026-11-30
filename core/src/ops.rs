use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const LOG_KEEP: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum Op {
    Move { from: PathBuf, to: PathBuf },
    Mkdir { path: PathBuf },
    Trash {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uri: Option<String>,
    },
    Run { cmd: String },
    /// Unpack `archive` into a new folder `dir`.
    Extract { archive: PathBuf, dir: PathBuf },
}

#[derive(Serialize, Deserialize)]
struct Entry {
    ts: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    group: Option<u64>,
    #[serde(flatten)]
    op: Op,
}

/// Context for planning: last search results + folders created by earlier steps of the same plan.
pub struct Ctx<'a> {
    pub last: &'a [PathBuf],
    pub new_dirs: &'a [PathBuf],
    /// files that earlier steps will move into place
    pub new_files: &'a [PathBuf],
    /// folders the user locked in settings
    pub protected: &'a [PathBuf],
}

fn not_protected(p: &Path, ctx: &Ctx) -> Result<(), String> {
    match ctx.protected.iter().find(|d| p.starts_with(d)) {
        Some(d) => Err(format!("{} is protected (settings → protected folders)", short(d))),
        None => Ok(()),
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// Display form: $HOME shown as ~
pub fn short(p: &Path) -> String {
    match p.strip_prefix(home()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

impl Op {
    pub fn describe(&self) -> String {
        match self {
            Op::Move { from, to } => format!("move {} → {}", short(from), short(to)),
            Op::Mkdir { path } => format!("new folder {}", short(path)),
            Op::Trash { path, .. } => format!("trash {}", short(path)),
            Op::Run { cmd } => format!("run `{cmd}`"),
            Op::Extract { archive, dir } => format!("unzip {} → {}", name_of(archive), short(dir)),
        }
    }
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| short(p))
}

const ARCHIVES: &[&str] = &[".tar.gz", ".tar.xz", ".tar.bz2", ".tgz", ".tar", ".zip"];

fn archive_stem(p: &Path) -> Option<String> {
    let n = p.file_name()?.to_string_lossy().into_owned();
    let low = n.to_lowercase();
    ARCHIVES.iter().find(|e| low.ends_with(*e)).map(|e| n[..n.len() - e.len()].to_string())
}

pub fn human(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 { format!("{:.1} GB", b / 1e9) } else if b >= 1e6 { format!("{:.0} MB", b / 1e6) } else { format!("{:.0} KB", (b / 1e3).max(1.0)) }
}

/// Size of a file, or of a folder (stops counting after 20k entries).
pub fn size_of(p: &Path) -> u64 {
    fn walk(p: &Path, left: &mut usize) -> u64 {
        let Ok(m) = fs::symlink_metadata(p) else { return 0 };
        if !m.is_dir() {
            return m.len();
        }
        let Ok(rd) = fs::read_dir(p) else { return 0 };
        let mut total = 0;
        for e in rd.flatten() {
            if *left == 0 {
                break;
            }
            *left -= 1;
            total += walk(&e.path(), left);
        }
        total
    }
    walk(p, &mut 20_000)
}

pub fn free_space(dir: &Path) -> Option<u64> {
    let o = Command::new("df").args(["-B1", "--output=avail"]).arg(dir).output().ok()?;
    String::from_utf8_lossy(&o.stdout).lines().nth(1)?.trim().parse().ok()
}

/// Run with a time limit; kills it if it takes too long.
fn run_limited(cmd: &mut Command, secs: u64) -> Result<std::process::Output, String> {
    use std::io::Read;
    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("can't run {:?}: {e}", cmd.get_program()))?;
    let (mut so, mut se) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let ro = std::thread::spawn(move || { let mut b = Vec::new(); let _ = so.read_to_end(&mut b); b });
    let re = std::thread::spawn(move || { let mut b = Vec::new(); let _ = se.read_to_end(&mut b); b });
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if start.elapsed().as_secs() >= secs {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("took longer than {secs}s, stopped"));
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    };
    Ok(std::process::Output { status, stdout: ro.join().unwrap_or_default(), stderr: re.join().unwrap_or_default() })
}

/// How big an archive gets when unpacked. Refuses zip bombs and things that won't fit.
pub fn check_archive(archive: &Path, dest_parent: &Path) -> Result<u64, String> {
    let low = archive.to_string_lossy().to_lowercase();
    let unpacked: u64 = if low.ends_with(".zip") {
        let o = run_limited(Command::new("unzip").arg("-Zt").arg(archive), 20)?;
        let text = String::from_utf8_lossy(&o.stdout);
        text.split(" bytes uncompressed")
            .next()
            .and_then(|a| a.rsplit(' ').next())
            .and_then(|n| n.trim().parse().ok())
            .ok_or("couldn't read the zip's contents (damaged?)")?
    } else {
        let o = run_limited(Command::new("tar").arg("-tvf").arg(archive), 30)?;
        if !o.status.success() {
            return Err("couldn't read the archive (damaged?)".into());
        }
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter_map(|l| l.split_whitespace().nth(2)?.parse::<u64>().ok())
            .sum()
    };
    let packed = fs::metadata(archive).map(|m| m.len()).unwrap_or(1).max(1);
    if unpacked > 200_000_000 && unpacked / packed > 100 {
        return Err(format!(
            "refusing: {} would unpack to {} ({}× bigger) — looks like a zip bomb",
            name_of(archive), human(unpacked), unpacked / packed
        ));
    }
    let mut probe = dest_parent.to_path_buf();
    while !probe.exists() {
        if !probe.pop() {
            break;
        }
    }
    if let Some(free) = free_space(&probe) {
        if unpacked > free / 10 * 9 {
            return Err(format!("not enough space: needs {}, only {} free", human(unpacked), human(free)));
        }
    }
    Ok(unpacked)
}

fn inside_home(p: &Path) -> Result<(), String> {
    let h = home();
    if p.starts_with(&h) && p != h.as_path() {
        Ok(())
    } else {
        Err(format!("outside your home folder: {}", p.display()))
    }
}

/// Never touch keys, and never trash/move whole config/data/cache roots.
fn protected(p: &Path) -> Result<(), String> {
    let h = home();
    for d in [".ssh", ".gnupg"] {
        if p.starts_with(h.join(d)) {
            return Err(format!("protected path: {}", short(p)));
        }
    }
    for d in [".config", ".local", ".local/share", ".cache", "tars", "tars/persistent"] {
        if p == h.join(d) {
            return Err(format!("protected path: {}", short(p)));
        }
    }
    Ok(())
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn resolve_existing(s: &str, last: &[PathBuf]) -> Result<PathBuf, String> {
    if let Ok(n) = s.trim_start_matches('#').parse::<usize>() {
        return last
            .get(n.wrapping_sub(1))
            .cloned()
            .ok_or_else(|| format!("no result #{n} (last search had {})", last.len()));
    }
    let p = crate::tools::expand(s).ok_or_else(|| format!("use an absolute path or ~/...: {s}"))?;
    p.canonicalize().map_err(|e| format!("{}: {e}", p.display()))
}

/// Parent must exist (or be created earlier in the plan); final component kept as given.
fn resolve_new(s: &str, new_dirs: &[PathBuf]) -> Result<PathBuf, String> {
    let p = crate::tools::expand(s).ok_or_else(|| format!("use an absolute path or ~/...: {s}"))?;
    let name = p.file_name().ok_or_else(|| format!("bad path: {s}"))?.to_owned();
    let parent = p.parent().ok_or_else(|| format!("bad path: {s}"))?;
    if new_dirs.iter().any(|d| d == parent) {
        return Ok(parent.join(name));
    }
    let parent = parent
        .canonicalize()
        .map_err(|e| format!("folder {}: {e}", parent.display()))?;
    Ok(parent.join(name))
}

pub fn plan_move(arg: &str, ctx: &Ctx) -> Result<Op, String> {
    let (a, b) = arg
        .rsplit_once(" to ")
        .ok_or("move: usage: move <path|#n> to <folder|new path>")?;
    let from = match crate::tools::expand(a.trim()) {
        Some(p) if ctx.new_files.contains(&p) => p,
        _ => resolve_existing(a.trim(), ctx.last).map_err(|e| format!("move: {e}"))?,
    };
    inside_home(&from).map_err(|e| format!("move: {e}"))?;
    protected(&from).map_err(|e| format!("move: {e}"))?;
    not_protected(&from, ctx).map_err(|e| format!("move: {e}"))?;
    let b = b.trim();
    let dest = crate::tools::expand(b).ok_or_else(|| format!("move: use an absolute path or ~/...: {b}"))?;
    let name = from.file_name().ok_or("move: source has no name")?.to_owned();
    let to = if dest.is_dir() {
        dest.canonicalize().map_err(|e| format!("move: {e}"))?.join(&name)
    } else if ctx.new_dirs.contains(&dest) {
        dest.join(&name)
    } else {
        resolve_new(b, ctx.new_dirs).map_err(|e| format!("move: {e}"))?
    };
    inside_home(&to).map_err(|e| format!("move: {e}"))?;
    not_protected(&to, ctx).map_err(|e| format!("move: {e}"))?;
    if exists(&to) {
        return Err(format!("move: already exists: {}", short(&to)));
    }
    if to.starts_with(&from) {
        return Err("move: cannot move a folder into itself".into());
    }
    Ok(Op::Move { from, to })
}

pub fn plan_mkdir(arg: &str, ctx: &Ctx) -> Result<Op, String> {
    let path = resolve_new(arg.trim(), ctx.new_dirs).map_err(|e| format!("mkdir: {e}"))?;
    inside_home(&path).map_err(|e| format!("mkdir: {e}"))?;
    not_protected(&path, ctx).map_err(|e| format!("mkdir: {e}"))?;
    if exists(&path) || ctx.new_dirs.contains(&path) {
        return Err(format!("mkdir: already exists: {}", short(&path)));
    }
    Ok(Op::Mkdir { path })
}

/// arg: "<archive|#n> into <folder>" (folder may be created earlier in the plan)
pub fn plan_extract(arg: &str, ctx: &Ctx) -> Result<Op, String> {
    let (a, b) = arg.rsplit_once(" into ").ok_or("unzip: usage: extract <archive> into <folder>")?;
    let a = a.trim();
    let archive = match crate::tools::expand(a) {
        Some(p) if ctx.new_files.contains(&p) => p,
        _ => resolve_existing(a, ctx.last).map_err(|e| format!("unzip: {e}"))?,
    };
    let stem = archive_stem(&archive)
        .ok_or_else(|| format!("unzip: not an archive I can open (zip/tar): {}", name_of(&archive)))?;
    let parent = crate::tools::expand(b.trim()).ok_or("unzip: use an absolute path or ~/...")?;
    let parent = if ctx.new_dirs.contains(&parent) {
        parent
    } else {
        parent.canonicalize().map_err(|e| format!("unzip: folder {}: {e}", parent.display()))?
    };
    inside_home(&parent).map_err(|e| format!("unzip: {e}"))?;
    not_protected(&parent, ctx).map_err(|e| format!("unzip: {e}"))?;
    let mut dir = parent.join(&stem);
    let mut k = 2;
    while exists(&dir) || ctx.new_dirs.contains(&dir) {
        dir = parent.join(format!("{stem} ({k})"));
        k += 1;
    }
    Ok(Op::Extract { archive, dir })
}

pub fn plan_trash(arg: &str, ctx: &Ctx) -> Result<Op, String> {
    if arg.trim().is_empty() {
        return Err("trash: usage: trash <path|#n>".into());
    }
    let path = resolve_existing(arg.trim(), ctx.last).map_err(|e| format!("trash: {e}"))?;
    inside_home(&path).map_err(|e| format!("trash: {e}"))?;
    protected(&path).map_err(|e| format!("trash: {e}"))?;
    not_protected(&path, ctx).map_err(|e| format!("trash: {e}"))?;
    Ok(Op::Trash { path, uri: None })
}

fn trash_uris_for(path: &Path) -> Result<Vec<String>, String> {
    let out = Command::new("gio")
        .args(["trash", "--list"])
        .output()
        .map_err(|e| format!("gio: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .filter(|(_, orig)| Path::new(orig) == path)
        .map(|(u, _)| u.to_string())
        .collect())
}

/// Executes one step. Returns a short note (e.g. command output) on success.
pub fn execute(op: &Op, log: &Path, group: u64) -> Result<String, String> {
    if let Op::Run { cmd } = op {
        return match crate::shell::run(cmd)? {
            (0, out) => Ok(out),
            (code, out) => Err(format!("exited with {code}\n{out}")),
        };
    }
    let logged = match op {
        Op::Run { .. } => unreachable!(),
        Op::Extract { archive, dir } => {
            if !exists(archive) {
                return Err(format!("archive is gone: {}", short(archive)));
            }
            if exists(dir) {
                return Err(format!("already exists: {}", short(dir)));
            }
            check_archive(archive, dir.parent().unwrap_or(dir))?;
            fs::create_dir(dir).map_err(|e| e.to_string())?;
            let low = archive.to_string_lossy().to_lowercase();
            let result = if low.ends_with(".zip") {
                run_limited(Command::new("unzip").arg("-q").arg(archive).arg("-d").arg(dir), 300)
            } else {
                run_limited(Command::new("tar").arg("-xf").arg(archive).arg("-C").arg(dir), 300)
            };
            match result {
                Ok(out) if out.status.success() => {}
                Ok(out) => {
                    let _ = fs::remove_dir_all(dir);
                    return Err(format!("unzip failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
                }
                Err(e) => {
                    let _ = fs::remove_dir_all(dir);
                    return Err(format!("unzip {e}"));
                }
            }
            op.clone()
        }
        Op::Move { from, to } => {
            if !exists(from) {
                return Err(format!("source is gone: {}", short(from)));
            }
            if exists(to) {
                return Err(format!("already exists: {}", short(to)));
            }
            fs::rename(from, to).map_err(|e| {
                if e.raw_os_error() == Some(18) {
                    "moving across drives isn't supported yet".to_string()
                } else {
                    e.to_string()
                }
            })?;
            op.clone()
        }
        Op::Mkdir { path } => {
            if exists(path) {
                return Err(format!("already exists: {}", short(path)));
            }
            fs::create_dir(path).map_err(|e| e.to_string())?;
            op.clone()
        }
        Op::Trash { path, .. } => {
            if !exists(path) {
                return Err(format!("already gone: {}", short(path)));
            }
            let before = trash_uris_for(path)?;
            let status = Command::new("gio")
                .arg("trash")
                .arg(path)
                .status()
                .map_err(|e| e.to_string())?;
            if !status.success() {
                return Err(format!("gio trash failed ({status})"));
            }
            let uri = trash_uris_for(path)?.into_iter().find(|u| !before.contains(u));
            Op::Trash { path: path.clone(), uri }
        }
    };
    if let Op::Trash { uri: None, .. } = &logged {
        return Ok("warning: NOT undoable, couldn't find it in Trash".into());
    }
    match append(log, &logged, group) {
        Ok(()) => Ok(String::new()),
        Err(e) => {
            eprintln!("tars: undo log write failed: {e}");
            Ok("warning: NOT undoable, log write failed".into())
        }
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn append(log: &Path, op: &Op, group: u64) -> std::io::Result<()> {
    let line = serde_json::to_string(&Entry { ts: now(), group: Some(group), op: op.clone() })
        .map_err(std::io::Error::other)?;
    let mut f = OpenOptions::new().create(true).append(true).open(log)?;
    writeln!(f, "{line}")?;
    drop(f);
    let text = fs::read_to_string(log)?;
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() > LOG_KEEP * 2 {
        fs::write(log, lines[lines.len() - LOG_KEEP..].join("\n") + "\n")?;
    }
    Ok(())
}

fn read_log(log: &Path) -> Vec<String> {
    fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(String::from)
        .collect()
}

fn write_log(log: &Path, lines: &[String]) -> Result<(), String> {
    let rest = if lines.is_empty() { String::new() } else { lines.join("\n") + "\n" };
    fs::write(log, rest).map_err(|e| format!("undo log update failed: {e}"))
}

fn undo_one(op: &Op) -> Result<(), String> {
    match op {
        Op::Extract { dir, .. } => {
            if !exists(dir) {
                return Ok(());
            }
            let status = Command::new("gio").arg("trash").arg(dir).status().map_err(|e| e.to_string())?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("couldn't move {} to Trash", short(dir)))
            }
        }
        Op::Run { .. } => Err("shell commands can't be undone".into()),
        Op::Move { from, to } => {
            if !exists(to) {
                return Err(format!("{} no longer exists", short(to)));
            }
            if exists(from) {
                return Err(format!("{} is occupied again", short(from)));
            }
            fs::rename(to, from).map_err(|e| e.to_string())
        }
        Op::Mkdir { path } => fs::remove_dir(path)
            .map_err(|e| format!("can't remove {} ({e}); only empty folders are removed", short(path))),
        Op::Trash { path, uri } => {
            let uri = uri.as_deref().ok_or("no trash record for this item")?;
            if exists(path) {
                return Err(format!("{} is occupied again", short(path)));
            }
            let status = Command::new("gio")
                .args(["trash", "--restore", uri])
                .status()
                .map_err(|e| e.to_string())?;
            if status.success() {
                Ok(())
            } else {
                Err("restore failed (was the Trash emptied?)".into())
            }
        }
    }
}

/// Undoes the most recent plan (all its logged steps, newest first). Returns what was undone.
pub fn undo(log: &Path) -> Result<Vec<String>, String> {
    let mut lines = read_log(log);
    if lines.is_empty() {
        return Err("nothing to undo".into());
    }
    let mut group: Option<Option<u64>> = None;
    let mut done = Vec::new();
    while let Some(last) = lines.last() {
        let entry: Entry = match serde_json::from_str(last) {
            Ok(e) => e,
            Err(e) if done.is_empty() => return Err(format!("corrupt log line: {e}")),
            Err(_) => break,
        };
        match group {
            None => group = Some(entry.group),
            Some(g) if g.is_none() || g != entry.group => break,
            Some(_) => {}
        }
        if let Err(e) = undo_one(&entry.op) {
            write_log(log, &lines)?;
            let after = if done.is_empty() { String::new() } else { format!(" (already undid: {})", done.join("; ")) };
            return Err(format!("{}: {e}{after}", entry.op.describe()));
        }
        done.push(entry.op.describe());
        lines.pop();
        if group == Some(None) {
            break;
        }
    }
    write_log(log, &lines)?;
    Ok(done)
}

/// Discards the newest log entry without reversing it.
pub fn drop_last(log: &Path) -> Result<String, String> {
    let mut lines = read_log(log);
    let last = lines.pop().ok_or("nothing to skip")?;
    let entry: Entry = serde_json::from_str(&last).map_err(|e| format!("corrupt log line: {e}"))?;
    write_log(log, &lines)?;
    Ok(entry.op.describe())
}
