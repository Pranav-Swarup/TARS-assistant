use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::{env, fs};

#[derive(Debug, Clone)]
pub struct App {
    pub id: String,
    pub name: String,
    pub generic: String,
    pub keywords: Vec<String>,
}

fn app_dirs() -> Vec<PathBuf> {
    let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
    let data_home = env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let data_dirs = env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());

    let mut dirs = vec![data_home.join("applications")];
    dirs.extend(data_dirs.split(':').filter(|s| !s.is_empty()).map(|d| PathBuf::from(d).join("applications")));
    dirs.push(PathBuf::from("/var/lib/snapd/desktop/applications"));
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
    dirs.push(home.join(".local/share/flatpak/exports/share/applications"));

    let mut seen = HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    dirs
}

fn parse(path: &Path) -> Option<Option<App>> {
    let text = fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut kv: HashMap<&str, &str> = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            kv.entry(k.trim()).or_insert(v.trim());
        }
    }
    if kv.get("Type") != Some(&"Application") {
        return None;
    }
    if kv.get("NoDisplay") == Some(&"true") || kv.get("Hidden") == Some(&"true") {
        return Some(None);
    }
    let name = kv.get("Name")?.to_string();
    let id = path.file_stem()?.to_string_lossy().into_owned();
    Some(Some(App {
        id,
        name,
        generic: kv.get("GenericName").unwrap_or(&"").to_string(),
        keywords: kv
            .get("Keywords")
            .unwrap_or(&"")
            .split(';')
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect(),
    }))
}

pub fn all() -> Vec<App> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for dir in app_dirs() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for p in files {
            if p.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Some(stem) = p.file_stem().map(|s| s.to_string_lossy().into_owned()) else { continue };
            if seen.contains(&stem) {
                continue;
            }
            if let Some(entry) = parse(&p) {
                seen.insert(stem);
                if let Some(app) = entry {
                    out.push(app);
                }
            }
        }
    }
    out
}

fn is_subseq(q: &str, s: &str) -> bool {
    let mut it = s.chars();
    q.chars().all(|c| it.any(|x| x == c))
}

fn score(q: &str, a: &App) -> u32 {
    let name = a.name.to_lowercase();
    let id = a.id.to_lowercase();
    if name == q || id == q {
        return 100;
    }
    if name.starts_with(q) {
        return 80;
    }
    if name.split(|c: char| !c.is_alphanumeric()).any(|w| w.starts_with(q)) {
        return 70;
    }
    if id.contains(q) {
        return 60;
    }
    if std::iter::once(&a.generic)
        .chain(a.keywords.iter())
        .any(|k| k.to_lowercase().contains(q))
    {
        return 50;
    }
    if is_subseq(q, &name) {
        return 30;
    }
    0
}

fn default_browser_id() -> Option<String> {
    let out = std::process::Command::new("xdg-settings")
        .args(["get", "default-web-browser"])
        .output()
        .ok()?;
    let s = String::from_utf8(out.stdout).ok()?;
    let id = s.trim().strip_suffix(".desktop")?.to_string();
    (!id.is_empty()).then_some(id)
}

pub fn search(query: &str) -> Vec<(u32, App)> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    let default_browser = matches!(q.as_str(), "browser" | "web" | "web browser" | "internet")
        .then(default_browser_id)
        .flatten();
    let mut hits: Vec<(u32, App)> = all()
        .into_iter()
        .map(|a| {
            let s = if default_browser.as_deref() == Some(a.id.as_str()) { 100 } else { score(&q, &a) };
            (s, a)
        })
        .filter(|(s, _)| *s > 0)
        .collect();
    hits.sort_by(|(sa, a), (sb, b)| sb.cmp(sa).then(a.name.len().cmp(&b.name.len())));
    hits
}

pub fn list(query: &str) -> Result<String, String> {
    let hits = search(query);
    if hits.is_empty() {
        return Err(format!("apps: no match for '{}'", query.trim()));
    }
    let shown: Vec<String> = hits
        .iter()
        .take(5)
        .map(|(s, a)| format!("[{s}] {} ({})", a.name, a.id))
        .collect();
    Ok(format!("ok {} matches: {}", hits.len(), shown.join(" | ")))
}

pub fn launch(query: &str) -> Result<String, String> {
    if query.trim().is_empty() {
        return Err("app: which app?".into());
    }
    let (_, app) = search(query)
        .into_iter()
        .next()
        .ok_or_else(|| format!("app: no match for '{}'", query.trim()))?;
    crate::tools::launch(&["gtk-launch", &app.id])?;
    Ok(format!("ok launched {} ({})", app.name, app.id))
}
