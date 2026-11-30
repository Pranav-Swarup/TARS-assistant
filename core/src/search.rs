use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Hit {
    pub path: PathBuf,
    pub count: u32,
    pub name_match: bool,
}

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RESULTS: usize = 10;
const NAME_BONUS: u32 = 10;

fn run(cmd: &mut Command) -> Result<String, String> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run {:?}: {e}", cmd.get_program()))?;
    let mut out = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("search timed out after {}s", TIMEOUT.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(reader.join().unwrap_or_default())
}

pub fn find(arg: &str, cache: &Path) -> Result<(PathBuf, String, Vec<Hit>), String> {
    let mut toks: Vec<&str> = arg.split_whitespace().collect();
    let mut ext: Option<String> = None;
    let mut i = 0;
    while i < toks.len() {
        match toks[i] {
            "--pdf" => {
                ext = Some("pdf".into());
                toks.remove(i);
            }
            "--ext" if i + 1 < toks.len() => {
                ext = Some(toks[i + 1].trim_start_matches('.').to_lowercase());
                toks.drain(i..=i + 1);
            }
            _ => i += 1,
        }
    }
    if toks.len() < 2 {
        return Err("find: usage: find <dir> <words...> [--pdf | --ext X]".into());
    }
    let dir = crate::tools::expand(toks[0])
        .ok_or_else(|| format!("find: use an absolute path or ~/...: {}", toks[0]))?;
    if !dir.is_dir() {
        return Err(format!("find: not a folder: {}", dir.display()));
    }
    let terms: Vec<String> = toks[1..]
        .iter()
        .map(|t| t.to_lowercase())
        .filter(|t| t.chars().count() >= 3)
        .collect();
    if terms.is_empty() {
        return Err("find: search words must be 3+ characters".into());
    }
    let hits = search_dir(&dir, &terms, ext.as_deref(), cache)?;
    Ok((dir, terms.join(" "), hits))
}

pub fn score(h: &Hit) -> u32 {
    h.count + if h.name_match { NAME_BONUS } else { 0 }
}

/// Content (rga) + filename matches for `terms` under `dir`, best first.
pub fn search_dir(dir: &Path, terms: &[String], ext: Option<&str>, cache: &Path) -> Result<Vec<Hit>, String> {
    let ext = ext.map(String::from);
    let glob = ext.as_ref().map(|e| format!("*.{e}"));

    let mut rga = Command::new("rga");
    rga.arg(format!("--rga-cache-path={}", cache.join("rga").display()))
        .args(["-i", "-F", "--count-matches", "-j", "4"]);
    if let Some(g) = &glob {
        rga.args(["--iglob", g]);
    }
    for t in terms {
        rga.args(["-e", t]);
    }
    rga.arg(dir);

    let mut hits: Vec<Hit> = Vec::new();
    // if rga isn't installed, still search filenames
    let content = match run(&mut rga) {
        Ok(c) => c,
        Err(e) if e.starts_with("cannot run") => {
            eprintln!("tars: {e} (content search off, names only)");
            String::new()
        }
        Err(e) => return Err(e),
    };
    for line in content.lines() {
        if let Some((p, c)) = line.rsplit_once(':') {
            if let Ok(count) = c.trim().parse() {
                hits.push(Hit { path: PathBuf::from(p), count, name_match: false });
            }
        }
    }

    let mut rg = Command::new("rg");
    rg.arg("--files");
    if let Some(g) = &glob {
        rg.args(["--iglob", g]);
    }
    rg.arg(dir);
    for line in run(&mut rg)?.lines() {
        let p = PathBuf::from(line);
        let name = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if terms.iter().any(|t| name.contains(t.as_str())) {
            match hits.iter_mut().find(|h| h.path == p) {
                Some(h) => h.name_match = true,
                None => hits.push(Hit { path: p, count: 0, name_match: true }),
            }
        }
    }

        hits.sort_by(|a, b| score(b).cmp(&score(a)));
    hits.truncate(MAX_RESULTS);
    Ok(hits)
}

fn is_partial(p: &Path) -> bool {
    let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    n.starts_with('.') || n.ends_with(".crdownload") || n.ends_with(".part") || n.ends_with(".tmp") || n.ends_with(".download")
}

/// Files directly inside `dir` (not subfolders), newest first. Skips hidden and half-downloaded files.
pub fn recent_files(dir: &Path, ext: Option<&str>) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = rd
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
        .map(|e| e.path())
        .filter(|p| !is_partial(p))
        .filter(|p| match ext {
            Some(x) => p.extension().map(|e| e.to_string_lossy().eq_ignore_ascii_case(x)).unwrap_or(false),
            None => true,
        })
        .filter_map(|p| std::fs::metadata(&p).and_then(|m| m.modified()).ok().map(|t| (t, p)))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.into_iter().map(|(_, p)| p).collect()
}
