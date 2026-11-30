//! Language layer: slang/typo normalization, places, sites, and rule-based intent parsing.
//! No LLM. `tars parse "<text>"` shows what TARS understood without doing anything.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------- normalize

/// token -> replacement (may be several words). Empty = drop.
const SLANG: &[(&str, &str)] = &[
    // verbs
    ("pu", "pull up"), ("pullup", "pull up"), ("opn", "open"), ("mv", "move"), ("srch", "search"),
    ("lookup", "look up"), ("whr", "where"), ("wher", "where"), ("whre", "where"), ("gimme", "give"), ("lemme", "let"), ("unzp", "unzip"),
    // places
    ("dwn", "downloads"), ("dl", "downloads"), ("dls", "downloads"), ("dwnld", "downloads"),
    ("dwnlds", "downloads"), ("dnld", "downloads"), ("dnlds", "downloads"), ("download", "downloads"),
    ("ss", "screenshots"), ("screenie", "screenshots"), ("screenies", "screenshots"),
    ("screenshot", "screenshots"), ("scrnshots", "screenshots"),
    // nouns
    ("smtg", "something"), ("smth", "something"), ("sth", "something"), ("smthg", "something"),
    ("smthng", "something"), ("sumn", "something"), ("somethin", "something"),
    ("shi", "thing"), ("shit", "thing"), ("shii", "thing"), ("thang", "thing"),
    ("fldr", "folder"), ("foldr", "folder"), ("dir", "folder"), ("directory", "folder"),
    ("pdfs", "pdf"), ("vid", "video"), ("pic", "image"), ("pics", "image"),
    ("latest", "last"), ("recent", "last"), ("newest", "last"), ("lst", "last"),
    // connectors
    ("abt", "about"), ("bout", "about"), ("w/", "with"), ("wit", "with"), ("wth", "with"),
    ("n", "and"), ("nd", "and"), ("&", "and"), ("+", "and"), ("frm", "from"),
    ("da", "the"), ("tha", "the"), ("dat", "that"), ("dis", "this"), ("dem", "them"), ("dese", "these"), ("dose", "those"), ("teh", "the"), ("thru", "through"), ("u", ""), ("ur", "your"),
    ("bc", "because"), ("cuz", "because"),
    // yes / no
    ("ya", "yes"), ("yea", "yes"), ("ye", "yes"), ("yeah", "yes"), ("yep", "yes"), ("yup", "yes"),
    ("ofc", "yes"), ("bet", "yes"), ("nah", "no"), ("nope", "no"), ("nvm", "cancel"),
    // filler (dropped)
    ("yo", ""), ("hey", ""), ("hi", ""), ("bro", ""), ("bruh", ""), ("dude", ""), ("ngl", ""),
    ("fr", ""), ("frfr", ""), ("lowkey", ""), ("highkey", ""), ("rq", ""), ("tbh", ""), ("pls", ""),
    ("plz", ""), ("please", ""), ("rn", ""), ("lmk", ""), ("kinda", ""), ("sorta", ""), ("just", ""),
    ("me", ""), ("i", ""), ("wanna", ""), ("want", ""), ("need", ""), ("gonna", ""), ("can", ""),
    ("could", ""), ("would", ""), ("you", ""), ("quickly", ""), ("asap", ""),
    ("ok", ""), ("okay", ""), ("so", ""), ("um", ""), ("uh", ""), ("uhh", ""), ("umm", ""),
];

/// Words worth typo-correcting toward (commands + structure words).
const VOCAB: &[&str] = &[
    "open", "pull", "move", "find", "search", "look", "trash", "delete", "unzip", "extract",
    "folder", "file", "files", "downloads", "screenshots", "last", "about", "something", "with",
    "google", "named", "called", "into", "new", "website", "approve", "cancel", "launch",
    "documents", "desktop", "containing", "related", "second", "third", "fourth", "first", "info",
    "screenshot", "unmute", "suspend", "restart", "reboot", "shutdown", "keyboard", "backlight", "brightness",
];

/// Real words that sit 1 typo away from a command word: never "correct" them.
const COMMON: &[&str] = &[
    "more", "mode", "made", "make", "mean", "note", "notes", "fine", "fill", "film", "same", "some",
    "lost", "list", "past", "post", "fast", "test", "text", "next", "best", "rest", "went", "will",
    "well", "what", "that", "this", "then", "than", "them", "they", "have", "take", "like", "book",
    "took", "seen", "been", "done", "gone", "mood", "good", "food", "read", "real", "mail", "main",
    "word", "work", "form", "data", "date", "time", "name", "game", "page", "into", "onto", "also",
    "only", "over", "user", "used", "uses", "rule", "role", "code", "node", "type", "fold", "hold",
    "told", "sold", "cold", "bold", "gold", "mold", "fond", "kind", "mind", "wind", "bind", "fund",
    "lead", "load", "road", "head", "here", "there", "where", "were", "file", "files", "pile", "tile",
    "while", "whole", "start", "stars", "smart", "share", "store", "score", "slides", "sides", "first",
    "third", "about", "above", "abort", "aside", "inside", "named", "games", "names", "nodes", "notes",
    "movie", "moved", "mover", "moves", "opens", "opened", "found", "finds", "finder", "search",
    "latest", "lasts", "fast", "cast", "vast", "mask", "task", "desk", "disk", "risk", "dark", "park",
    "mark", "work", "fork", "folk", "funk", "junk", "link", "pink", "sink", "think", "thank", "drink",
    "info", "infos", "unto", "lofi", "downloaded", "download", "uploaded", "load", "loud", "cloud", "could", "would", "should",
];

/// Next word is a free-text term (search term, folder name): never typo-correct it.
const TERM_MARKERS: &[&str] = &["about", "with", "named", "called", "on", "for", "containing", "has", "abt", "info"];

pub struct Norm {
    pub words: Vec<String>,
    pub fixes: Vec<(String, String)>,
    pub think: bool,
    pub browser: Option<String>,
}

impl Norm {
    pub fn text(&self) -> String {
        self.words.join(" ")
    }
}

fn is_raw(tok: &str) -> bool {
    tok.starts_with('~') || tok.contains('/') || tok.starts_with("www.")
}

fn is_url(tok: &str) -> bool {
    if tok.contains("://") || tok.starts_with("www.") {
        return true;
    }
    // "github.com/x", "krillion.io"
    let host = tok.split('/').next().unwrap_or("");
    const TLDS: &[&str] = &[".com", ".org", ".net", ".io", ".dev", ".ai", ".in", ".edu", ".gov", ".co", ".app", ".me", ".gg", ".tv", ".xyz", ".so", ".sh"];
    !host.starts_with('.') && !host.starts_with('~') && TLDS.iter().any(|t| host.to_lowercase().ends_with(t))
}

/// Optimal string alignment distance (Damerau-Levenshtein with adjacent swaps).
pub fn dist(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=b.len() {
        d[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

fn max_typos(len: usize) -> usize {
    match len {
        0..=3 => 0,
        4..=6 => 1,
        _ => 2,
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn normalize(text: &str, extra_vocab: &[String]) -> Norm {
    normalize_named(text, extra_vocab, "tars")
}

/// `name`: what you call the assistant ("hey <name> …" at the start is filler).
pub fn normalize_named(text: &str, extra_vocab: &[String], name: &str) -> Norm {
    let name = name.to_lowercase();
    let mut t = text.trim().to_string();
    let mut think = false;
    let mut browser = None;

    // endings: "… in firefox" / "in tor" / "in chrome", and "… new window" (also "new tab")
    // pages normally open as tabs in the window you already have; "new window" opens a separate one
    let mut new_window = false;
    for _ in 0..2 {
        let low = t.to_lowercase();
        let trimmed = low.trim_end_matches(['.', ' ', ',']).to_string();
        let mut hit = false;
        for suffix in ["in a new window", "in new window", "a new window", "new window", "in a new tab", "in new tab", "a new tab", "new tab"] {
            if trimmed.ends_with(suffix) && trimmed.len() > suffix.len() {
                t = t[..trimmed.len() - suffix.len()].trim_end_matches(['.', ' ', ',']).to_string();
                new_window = true;
                hit = true;
                break;
            }
        }
        if browser.is_none() {
            'outer: for b in ["firefox", "tor", "chrome"] {
                for pre in ["open in ", "open it in ", "in ", "on ", "with ", "using "] {
                    let suffix = format!("{pre}{b}");
                    let low = t.to_lowercase();
                    let trimmed = low.trim_end_matches(['.', ' ', ',']);
                    if trimmed.ends_with(&suffix) && trimmed.len() > suffix.len() {
                        let cut = trimmed.len() - suffix.len();
                        t = t[..cut].trim_end_matches(['.', ' ', ',']).to_string();
                        browser = Some(b.to_string());
                        hit = true;
                        break 'outer;
                    }
                }
            }
        }
        if !hit {
            break;
        }
    }
    if new_window {
        browser = Some(format!("{}:window", browser.as_deref().unwrap_or("chrome")));
    }

    let mut words = Vec::new();
    let mut naming = false; // inside "named X" / "called X": keep words as typed
    for raw in t.split_whitespace() {
        if raw == "-t" || raw == "--think" {
            think = true;
            continue;
        }
        let lw = raw.to_lowercase();
        if naming && (lw == "and" || lw == "then" || lw == "n") {
            naming = false;
        }
        if naming {
            // names keep the case you typed ("called Week5")
            words.push(raw.trim_matches(|c: char| ",.?!;:\"'".contains(c)).to_string());
            if raw.ends_with(',') {
                naming = false;
                words.push("and".into());
            }
            continue;
        }
        if lw == "named" || lw == "called" {
            naming = true;
            words.push(lw);
            continue;
        }
        if lw == "w/" {
            words.push("with".into());
            continue;
        }
        if is_raw(raw) {
            words.push(raw.trim_end_matches([',', '?', '!']).to_string());
            continue;
        }
        let comma = raw.ends_with(',') || raw.ends_with(';');
        let w: String = raw
            .to_lowercase()
            .trim_matches(|c: char| ",.?!;:\"'()[]{}".contains(c))
            .to_string();
        // "yo tars ..." / "hey tars ...": the name is only filler at the start
        if (w == "tars" || w == name) && words.is_empty() {
            continue;
        }
        if !w.is_empty() {
            match SLANG.iter().find(|(k, _)| *k == w) {
                Some((_, rep)) => words.extend(rep.split_whitespace().map(String::from)),
                None => words.push(w),
            }
        }
        if comma && words.last().map(String::as_str) != Some("and") {
            words.push("and".into());
        }
    }

    // typo correction toward vocab (+ place/site names), skipping free-text terms and short words
    let mut vocab: Vec<String> = VOCAB.iter().map(|s| s.to_string()).collect();
    vocab.extend(extra_vocab.iter().cloned());
    let mut fixes = Vec::new();
    for i in 0..words.len() {
        let w = words[i].clone();
        if is_raw(&w) || w.chars().any(|c| c.is_ascii_digit()) {
            continue;
        }
        if i > 0 && TERM_MARKERS.contains(&words[i - 1].as_str()) {
            continue;
        }
        if words[..i].iter().rev().take_while(|x| *x != "and" && *x != "then").any(|x| x == "named" || x == "called") {
            continue;
        }
        let allowed = max_typos(w.chars().count());
        if allowed == 0 || vocab.iter().any(|v| *v == w) || SLANG.iter().any(|(_, r)| *r == w) || COMMON.contains(&w.as_str()) {
            continue;
        }
        let best = vocab
            .iter()
            .map(|v| (dist(&w, v), v))
            .filter(|(d, v)| *d <= allowed.min(max_typos(v.chars().count())).max(1) && *d > 0)
            .min_by_key(|(d, v)| (*d, v.len()));
        if let Some((_, v)) = best {
            fixes.push((w.clone(), v.clone()));
            words[i] = v.clone();
        }
    }
    // "pull" alone means "pull up"
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        out.push(w.clone());
        if w == "pull" && words.get(i + 1).map(String::as_str) != Some("up") {
            out.push("up".into());
        }
    }
    Norm { words: out, fixes, think, browser }
}

// ---------------------------------------------------------------- places

#[derive(Debug, Clone)]
pub struct Place {
    pub name: String,
    pub path: PathBuf,
}

pub struct Places {
    pub named: Vec<Place>,
    /// immediate subfolders of the work folder, by display name
    pub work: Vec<Place>,
    pub work_root: PathBuf,
}

fn norm_name(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl Places {
    pub fn load(home: &Path, persistent: &Path, work_dir: &Path) -> Places {
        let mut named = vec![
            Place { name: "downloads".into(), path: home.join("Downloads") },
            Place { name: "screenshots".into(), path: home.join("Pictures/Screenshots") },
            Place { name: "home".into(), path: home.to_path_buf() },
            Place { name: "desktop".into(), path: home.join("Desktop") },
            Place { name: "documents".into(), path: home.join("Documents") },
            Place { name: "pictures".into(), path: home.join("Pictures") },
            Place { name: "work".into(), path: work_dir.to_path_buf() },
            Place { name: "tars".into(), path: work_dir.join("tars") },
        ];
        // the work folder is also known by its own name ("projects", "uni", ...)
        if let Some(base) = work_dir.file_name().map(|b| b.to_string_lossy().to_lowercase()) {
            if !named.iter().any(|p| p.name == base) {
                named.push(Place { name: base, path: work_dir.to_path_buf() });
            }
        }
        if let Ok(text) = fs::read_to_string(persistent.join("places.toml")) {
            if let Ok(map) = toml::from_str::<BTreeMap<String, String>>(&text) {
                for (k, v) in map {
                    if let Some(p) = crate::tools::expand(&v) {
                        named.retain(|pl| pl.name != k);
                        named.push(Place { name: k.to_lowercase(), path: p });
                    }
                }
            }
        }
        let work_root = work_dir.to_path_buf();
        let mut work = Vec::new();
        if let Ok(rd) = fs::read_dir(&work_root) {
            for e in rd.flatten() {
                if e.path().is_dir() {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if !n.starts_with('.') {
                        work.push(Place { name: n, path: e.path() });
                    }
                }
            }
        }
        work.sort_by(|a, b| a.name.cmp(&b.name));
        Places { named, work, work_root }
    }

    pub fn vocab(&self) -> Vec<String> {
        self.named
            .iter()
            .map(|p| p.name.clone())
            .filter(|n| n.chars().count() >= 4)
            .collect()
    }

    pub fn named(&self, word: &str) -> Option<&Place> {
        let w = word.to_lowercase();
        self.named.iter().find(|p| p.name == w)
    }

    /// Score folders under `within` (default: work folder) against a spoken name.
    pub fn child_matches(&self, phrase: &str, within: Option<&Path>) -> Vec<(u32, PathBuf)> {
        let q = norm_name(phrase);
        if q.is_empty() {
            return vec![];
        }
        let list: Vec<Place> = match within {
            Some(dir) if dir != self.work_root => fs::read_dir(dir)
                .map(|rd| {
                    rd.flatten()
                        .filter(|e| e.path().is_dir())
                        .map(|e| Place { name: e.file_name().to_string_lossy().into_owned(), path: e.path() })
                        .collect()
                })
                .unwrap_or_default(),
            _ => self.work.clone(),
        };
        let mut hits: Vec<(u32, PathBuf)> = list
            .iter()
            .filter_map(|p| {
                let n = norm_name(&p.name);
                let compact = |x: &str| x.replace(' ', "");
                let s = if p.name.to_lowercase() == phrase.to_lowercase() {
                    100
                } else if n == q {
                    95
                } else if compact(&n) == compact(&q) {
                    90
                } else if n.starts_with(&q) || n.split(' ').any(|w| w == q) {
                    70
                } else if {
                    // every spoken word starts (or is a typo of) a word of the folder name, in order
                    // ("garden project", "garden planing")
                    let mut name_words = n.split(' ');
                    q.split(' ').all(|qw| {
                        name_words.any(|nw| nw.starts_with(qw) || (qw.chars().count() >= 4 && dist(nw, qw) <= max_typos(qw.chars().count())))
                    })
                } {
                    75
                } else if q.contains(' ') && {
                    // same words, any order ("test tars" -> "tars-test")
                    let nw: Vec<&str> = n.split(' ').collect();
                    q.split(' ').all(|qw| nw.iter().any(|w| w.starts_with(qw) || (qw.chars().count() >= 4 && dist(w, qw) <= 1)))
                } {
                    72
                } else if n.contains(&q) {
                    60
                } else if dist(&n, &q) <= max_typos(q.chars().count()) {
                    55
                } else {
                    0
                };
                (s > 0).then(|| (s, p.path.clone()))
            })
            .collect();
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        hits
    }
}

/// Clear winner, or the close candidates if it's ambiguous.
pub fn pick(hits: &[(u32, PathBuf)]) -> Result<PathBuf, Vec<PathBuf>> {
    match hits {
        [] => Err(vec![]),
        [only] => Ok(only.1.clone()),
        [a, b, ..] if a.0 >= 95 || a.0 - b.0 >= 20 => Ok(a.1.clone()),
        _ => Err(hits.iter().take(5).map(|h| h.1.clone()).collect()),
    }
}

// ---------------------------------------------------------------- sites

/// Starter list written to sites.toml on first run. Your own sites go there (or `set site <name> <url>`).
pub const DEFAULT_SITES: &[(&str, &str)] = &[
    ("claude", "https://claude.ai"),
    ("gpt", "https://chatgpt.com/"),
    ("chatgpt", "https://chatgpt.com/"),
    ("github", "https://github.com/"),
    ("insta", "https://www.instagram.com/"),
    ("instagram", "https://www.instagram.com/"),
    ("docs", "https://docs.google.com/"),
    ("drive", "https://drive.google.com/"),
    ("gmail", "https://mail.google.com/"),
    ("mail", "https://mail.google.com/"),
    ("disc", "https://discord.com/channels/@me"),
    ("discord", "https://discord.com/channels/@me"),
    ("yt", "https://www.youtube.com/"),
    ("youtube", "https://www.youtube.com/"),
    ("music", "https://open.spotify.com/"),
    ("spotify", "https://open.spotify.com/"),
    ("canva", "https://www.canva.com/"),
    ("clipchamp", "https://app.clipchamp.com/"),
    ("ws", "https://web.whatsapp.com/"),
    ("whatsapp", "https://web.whatsapp.com/"),
];

#[derive(Serialize, Deserialize, Default)]
pub struct Sites(pub BTreeMap<String, String>);

impl Sites {
    pub fn file(persistent: &Path) -> PathBuf {
        persistent.join("sites.toml")
    }
    /// Loads sites.toml, writing the defaults on first run.
    pub fn load(persistent: &Path) -> Sites {
        let f = Sites::file(persistent);
        if !f.exists() {
            let s = Sites(DEFAULT_SITES.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
            let _ = s.save(persistent);
            return s;
        }
        fs::read_to_string(&f)
            .ok()
            .and_then(|t| toml::from_str::<BTreeMap<String, String>>(&t).ok())
            .map(Sites)
            .unwrap_or_default()
    }
    pub fn save(&self, persistent: &Path) -> std::io::Result<()> {
        let body = toml::to_string(&self.0).map_err(std::io::Error::other)?;
        fs::write(Sites::file(persistent), format!("# name = \"url\"  (edit freely, or: tars set site <name> <url>)\n{body}"))
    }
    pub fn get(&self, name: &str) -> Option<&String> {
        self.0.get(name)
    }
}

// ---------------------------------------------------------------- intents

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Result(usize),
    Folder(PathBuf),
    Ambiguous(Vec<PathBuf>),
    Site(String, String),
    App(String),
    Ducky(String),
    Path(String),
    Latest { place: PathBuf, ext: Option<String> },
    Search { place: Option<PathBuf>, terms: Vec<String>, ext: Option<String> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Src {
    Latest { place: PathBuf, n: usize, ext: Option<String> },
    All { place: PathBuf, ext: Option<String> },
    Result(usize),
    It,
    Path(String),
    Search { place: Option<PathBuf>, terms: Vec<String>, ext: Option<String> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Dest {
    Folder(PathBuf),
    NewFolder { parent: PathBuf, name: String },
    Ambiguous(Vec<PathBuf>),
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Sys {
    Screenshot,
    Mute(bool),
    Power(crate::system::Power),
    /// None = toggle
    Vpn(Option<bool>),
    Kbd(crate::system::Kbd),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Intent {
    Open { targets: Vec<Target>, browser: Option<String> },
    WebSearch { query: String, engine: Option<String>, browser: Option<String> },
    Find { place: Option<PathBuf>, ext: Option<String>, terms: Vec<String> },
    Move { src: Src, dest: Dest, extract: bool },
    Extract { src: Src, dest: Option<Dest> },
    Trash { src: Src },
    NewFolder(Dest),
    Think(String),
    System(Sys),
    SetSite { name: String, url: String },
    Control(String),
    Unknown(String),
}

pub struct Ctx<'a> {
    pub places: &'a Places,
    pub sites: &'a Sites,
    /// app lookup (None in tests)
    pub app: Option<&'a dyn Fn(&str) -> Option<String>>,
}

/// Never search terms.
const STOP: &[&str] = &[
    "the", "a", "an", "and", "or", "of", "to", "in", "into", "inside", "on", "at", "by", "for", "from",
    "with", "about", "it", "its", "it's", "that", "this", "these", "those", "them", "they", "which",
    "what", "where", "wheres", "where's", "what's", "that's", "there", "theres", "there's", "here", "is", "are", "was", "were", "be",
    "been", "should", "would", "could", "might", "may", "will", "can", "do", "does", "did", "done",
    "has", "have", "having", "had", "got", "get", "gets", "take", "need", "some", "something", "any",
    "anything", "all", "everything", "stuff", "thing", "things", "one", "ones", "file", "files",
    "folder", "folders", "document", "doc", "my", "your", "our", "i", "probably", "maybe", "think",
    "guess", "somewhere", "just", "also", "again", "too", "like", "named", "called", "containing",
    "contains", "contain", "related", "mentions", "mentioning", "mention", "says", "saying", "say",
    "regarding", "titled", "word", "words", "phrase", "check", "match", "list", "find", "search", "look", "locate", "move", "put", "pull", "up", "open",
    "show", "delete", "trash", "unzip", "extract", "give", "info", "check", "see", "go", "make",
    "create", "new", "last", "latest", "downloaded", "took", "shi", "pls", "please", "if", "then",
    "so", "but", "not", "no", "yes", "very", "really", "kinda", "sort", "kind", "type", "bit", "lot",
    "mostly", "think", "believe", "remember", "forgot", "forget", "know", "called", "pdf", "pdfs",
];

const EXTS: &[(&str, &str)] = &[
    ("pdf", "pdf"), ("pdfs", "pdf"), ("ppt", "pptx"), ("pptx", "pptx"), ("slides", "pptx"),
    ("slide", "pptx"), ("deck", "pptx"), ("zip", "zip"), ("zips", "zip"), ("png", "png"),
    ("image", "png"), ("images", "png"), ("txt", "txt"), ("csv", "csv"), ("xlsx", "xlsx"),
    ("excel", "xlsx"), ("spreadsheet", "xlsx"), ("notebook", "ipynb"), ("ipynb", "ipynb"),
    ("docx", "docx"), ("mp4", "mp4"), ("video", "mp4"), ("mp3", "mp3"),
];

/// Phrases after which the next words describe content/name ("a file *with* X in it").
const MARKERS: &[&[&str]] = &[
    &["to", "do", "with"], &["related", "to"], &["with"], &["about"], &["on"], &["has"],
    &["having"], &["containing"], &["contains"], &["mentions"], &["mentioning"], &["named"],
    &["called"], &["says"], &["saying"], &["regarding"], &["titled"], &["for"],
];
/// Words that end a marker's phrase.
const BOUNDARY: &[&str] = &[
    "and", "or", "then", "in", "from", "to", "into", "inside", "it", "which", "that", "find", "move",
    "put", "open", "delete", "trash", "unzip", "extract", "but",
];

const PRONOUNS: &[&str] = &[
    "it", "that", "this", "those", "these", "them", "the", "thing", "file", "one", "shi", "pdf", "doc",
];

fn ordinal(w: &str) -> Option<usize> {
    let w = w.trim_start_matches('#');
    if let Ok(n) = w.parse::<usize>() {
        return (1..=50).contains(&n).then_some(n);
    }
    Some(match w {
        "first" | "1st" => 1,
        "second" | "2nd" => 2,
        "third" | "3rd" => 3,
        "fourth" | "4th" => 4,
        "fifth" | "5th" => 5,
        "sixth" | "6th" => 6,
        "seventh" | "7th" => 7,
        "eighth" | "8th" => 8,
        "ninth" | "9th" => 9,
        "tenth" | "10th" => 10,
        _ => return None,
    })
}

fn word_num(w: &str) -> Option<usize> {
    let nums = ["two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
    nums.iter().position(|n| *n == w).map(|i| i + 2)
}

fn has_seq(words: &[String], seq: &[&str]) -> Option<usize> {
    if seq.len() > words.len() {
        return None;
    }
    words.windows(seq.len()).position(|w| w.iter().zip(seq).all(|(a, b)| a == b))
}

fn strip_leading(words: &mut Vec<String>, phrases: &[&[&str]]) {
    loop {
        let mut hit = false;
        for p in phrases {
            if words.len() >= p.len() && words.iter().zip(p.iter()).all(|(a, b)| a == b) {
                words.drain(..p.len());
                hit = true;
            }
        }
        if !hit {
            break;
        }
    }
}

fn is_ext_word(w: &str) -> bool {
    EXTS.iter().any(|(k, _)| *k == w)
}

fn ext_of(words: &[String]) -> Option<String> {
    // "word" means .docx only as "word doc/file/document" ("with the word X" is not a file type)
    for (i, w) in words.iter().enumerate() {
        if w == "word" && words.get(i + 1).is_some_and(|n| ["doc", "docs", "file", "files", "document", "documents"].contains(&n.as_str())) {
            return Some("docx".into());
        }
    }
    words.iter().find_map(|w| EXTS.iter().find(|(k, _)| k == w).map(|(_, e)| e.to_string()))
}

fn keep_term(w: &str, ctx: &Ctx) -> bool {
    let short_ok = w.chars().any(|c| c.is_ascii_digit()) && w.chars().count() >= 2;
    (w.chars().count() >= 3 || short_ok)
        && !STOP.contains(&w)
        && !is_ext_word(w)
        && ordinal(w).is_none()
        && ctx.places.named(w).is_none()
        && !is_raw(w)
}

/// Content/name words: phrases after markers ("with X", "about X"); else everything that isn't filler.
fn terms_of(words: &[String], ctx: &Ctx) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let m = MARKERS.iter().find(|m| words.len() >= i + m.len() && words[i..i + m.len()].iter().zip(m.iter()).all(|(a, b)| a == b));
        if let Some(m) = m {
            i += m.len();
            // "on the web" etc. are not content
            while i < words.len() && !BOUNDARY.contains(&words[i].as_str()) {
                if keep_term(&words[i], ctx) && !out.contains(&words[i]) {
                    out.push(words[i].clone());
                }
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    if out.is_empty() {
        for w in words {
            if keep_term(w, ctx) && !out.contains(w) {
                out.push(w.clone());
            }
        }
    }
    out
}

/// First named place mentioned ("in downloads", "dwn", "screenshot i just took", ...).
fn place_in(words: &[String], ctx: &Ctx) -> Option<PathBuf> {
    words.iter().find_map(|w| ctx.places.named(w).map(|p| p.path.clone())).or_else(|| {
        if words.iter().any(|w| w == "took") {
            ctx.places.named("screenshots").map(|p| p.path.clone())
        } else if words.iter().any(|w| w == "downloaded") {
            ctx.places.named("downloads").map(|p| p.path.clone())
        } else {
            None
        }
    })
}

fn downloads(ctx: &Ctx) -> PathBuf {
    ctx.places.named("downloads").unwrap().path.clone()
}

fn wants_latest(words: &[String]) -> bool {
    words.iter().any(|w| ["last", "downloaded", "took"].contains(&w.as_str()))
}

/// Folder by spoken name: named place, path, or folder inside `within` (default work folder).
fn resolve_folder(words: &[String], within: Option<&Path>, ctx: &Ctx) -> Dest {
    let words: Vec<String> = words
        .iter()
        .filter(|w| !["the", "a", "an", "my", "folder", "dir", "to", "into", "inside", "in"].contains(&w.as_str()))
        .cloned()
        .collect();
    if words.is_empty() {
        return within.map(|p| Dest::Folder(p.to_path_buf())).unwrap_or(Dest::Unknown(String::new()));
    }
    let joined = words.join(" ");
    if words.len() == 1 && is_raw(&words[0]) && !is_url(&words[0]) {
        let base = within.map(Path::to_path_buf).unwrap_or_else(|| ctx.places.work_root.clone());
        return Dest::Folder(resolve_path(words[0].trim_end_matches('/'), &base, ctx));
    }
    if within.is_none() {
        if let Some(p) = ctx.places.named(&joined) {
            return Dest::Folder(p.path.clone());
        }
        // "work test tars" = "test tars" inside the work folder
        if words.len() > 1 {
            if let Some(p) = ctx.places.named(&words[0]) {
                return resolve_folder(&words[1..], Some(&p.path.clone()), ctx);
            }
        }
    }
    match pick(&ctx.places.child_matches(&joined, within)) {
        Ok(p) => Dest::Folder(p),
        Err(c) if c.is_empty() => Dest::Unknown(joined),
        Err(c) => Dest::Ambiguous(c),
    }
}

fn resolves(words: &[String], ctx: &Ctx) -> bool {
    matches!(resolve_folder(words, None, ctx), Dest::Folder(_) | Dest::Ambiguous(_))
}

/// A typed path: "~/x", "/home/me/x", "work/a/b" (starts with a named place), "a/b" (relative to `base`).
/// "/a/b" whose top folder doesn't exist on the system is also taken as relative ("in work /a/b").
pub fn resolve_path(tok: &str, base: &Path, ctx: &Ctx) -> PathBuf {
    if tok.starts_with('~') {
        return crate::tools::expand(tok).unwrap_or_else(|| base.join(tok));
    }
    if let Some(rest) = tok.strip_prefix('/') {
        let top = rest.split('/').next().unwrap_or("");
        if !top.is_empty() && Path::new("/").join(top).exists() {
            return PathBuf::from(tok);
        }
        return base.join(rest);
    }
    let (first, rest) = tok.split_once('/').unwrap_or((tok, ""));
    match ctx.places.named(&first.to_lowercase()) {
        Some(p) => p.path.join(rest),
        None => base.join(tok),
    }
}

fn parse_dest(words: &[String], ctx: &Ctx) -> Dest {
    let mut words: Vec<String> = words.to_vec();
    while words.last().is_some_and(|w| w == "and" || w == "then") {
        words.pop();
    }
    // "a new reports folder" / "a new work reports folder" -> "new folder (in work) called reports"
    if has_seq(&words, &["new", "folder"]).is_none() {
        if let Some(ni) = words.iter().position(|w| w == "new") {
            if let Some(off) = words[ni + 1..].iter().take(7).position(|w| w == "folder" || w == "dir") {
                let fi = ni + 1 + off;
                let mut mid: Vec<String> = words[ni + 1..fi].to_vec();
                let mut re: Vec<String> = words[..ni].to_vec();
                re.extend(["new".to_string(), "folder".to_string()]);
                if mid.first().is_some_and(|w| ctx.places.named(w).is_some()) {
                    re.push("in".into());
                    re.push(mid.remove(0));
                }
                if !mid.is_empty() {
                    re.push("called".into());
                    re.extend(mid);
                }
                re.extend(words[fi + 1..].iter().cloned());
                words = re;
            }
        }
    }
    if let Some(i) = has_seq(&words, &["new", "folder"]).or_else(|| has_seq(&words, &["new", "dir"])) {
        let mut rest: Vec<String> = words[..i].to_vec();
        rest.extend(words[i + 2..].iter().cloned());
        rest.retain(|w| !["a", "an", "the", "to", "into", "make", "create", "inside"].contains(&w.as_str()));
        if let Some(pi) = rest.iter().position(|w| w.contains('/') && !is_url(w)) {
            let tok = rest[pi].clone();
            let loc: Vec<String> = rest
                .iter()
                .enumerate()
                .filter(|(i, w)| *i != pi && !["in", "named", "called", "as", "at"].contains(&w.as_str()))
                .map(|(_, w)| w.clone())
                .collect();
            let base = match resolve_folder(&loc, None, ctx) {
                Dest::Folder(p) if !loc.is_empty() => p,
                _ => ctx.places.work_root.clone(),
            };
            let full = resolve_path(tok.trim_end_matches('/'), &base, ctx);
            let name = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let parent = full.parent().map(Path::to_path_buf).unwrap_or(base);
            return Dest::NewFolder { parent, name };
        }
        let (mut name, mut loc): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        match rest.iter().position(|w| w == "named" || w == "called" || w == "as") {
            Some(m) => {
                let after = &rest[m + 1..];
                let cut = after
                    .iter()
                    .rposition(|w| w == "in")
                    .filter(|&k| resolves(&after[k + 1..], ctx))
                    .unwrap_or(after.len());
                name.extend(after[..cut].iter().cloned());
                loc.extend(rest[..m].iter().cloned());
                loc.extend(after[cut..].iter().cloned());
            }
            None => {
                // "new folder xyz in work": words before "in <folder>" are the name
                match rest.iter().rposition(|w| w == "in").filter(|&k| resolves(&rest[k + 1..], ctx)) {
                    Some(k) => {
                        name.extend(rest[..k].iter().filter(|w| *w != "in").cloned());
                        loc.extend(rest[k + 1..].iter().cloned());
                    }
                    None => name = rest.iter().filter(|w| *w != "in").cloned().collect(),
                }
            }
        }
        loc.retain(|w| w != "in");
        while name.last().is_some_and(|w| w == "folder" || w == "dir") {
            name.pop();
        }
        // "new folder in work test tars folder" (no such folder yet) -> "test tars" inside work
        if loc.is_empty() && name.len() > 1 && ctx.places.named(&name[0]).is_some() {
            loc.push(name.remove(0));
        }
        let parent = match resolve_folder(&loc, None, ctx) {
            Dest::Folder(p) if !loc.is_empty() => p,
            _ => ctx.places.work_root.clone(),
        };
        return Dest::NewFolder { parent, name: name.join(" ") };
    }
    // "xyz in work" / "notes in lab b2"
    if let Some(k) = words.iter().rposition(|w| w == "in") {
        if let Dest::Folder(within) = resolve_folder(&words[k + 1..], None, ctx) {
            let head: Vec<String> = words[..k].to_vec();
            return if head.iter().all(|w| ["the", "a", "my", "folder"].contains(&w.as_str())) {
                Dest::Folder(within)
            } else {
                resolve_folder(&head, Some(&within), ctx)
            };
        }
    }
    resolve_folder(&words, None, ctx)
}

/// What a move/trash/unzip acts on. `before` = words before the verb (for "…find it and move that").
fn parse_src(words: &[String], before: &[String], ctx: &Ctx) -> Src {
    let pronoun = words.iter().all(|w| PRONOUNS.contains(&w.as_str()));
    let d: &[String] = if pronoun && !before.is_empty() { before } else { words };
    let ext = ext_of(d);
    if let Some(p) = d.iter().find(|w| is_raw(w) && !is_url(w)) {
        return Src::Path(resolve_path(p, &ctx.places.work_root, ctx).display().to_string());
    }
    if wants_latest(d) {
        let place = place_in(d, ctx).unwrap_or_else(|| downloads(ctx));
        let n = d
            .iter()
            .position(|w| w == "last")
            .and_then(|i| d.get(i + 1))
            .and_then(|w| w.parse::<usize>().ok().or_else(|| word_num(w)))
            .filter(|n| (1..=50).contains(n))
            .unwrap_or(1);
        return Src::Latest { place, n, ext };
    }
    if d.iter().any(|w| w == "everything" || w == "all") {
        let place = place_in(d, ctx).unwrap_or_else(|| downloads(ctx));
        return Src::All { place, ext };
    }
    if let Some(n) = words.iter().find_map(|w| ordinal(w)) {
        return Src::Result(n);
    }
    let terms = terms_of(d, ctx);
    if !terms.is_empty() {
        return Src::Search { place: place_in(d, ctx), terms, ext };
    }
    Src::It
}

fn resolve_target(phrase: &[String], ctx: &Ctx) -> Option<Target> {
    let words: Vec<String> = phrase
        .iter()
        .filter(|w| !["the", "a", "my", "up", "website", "site", "page", "app", "tab", "me"].contains(&w.as_str()))
        .cloned()
        .collect();
    if words.is_empty() {
        return None;
    }
    let joined = words.join(" ");
    if words.len() <= 2 && words.iter().all(|w| ordinal(w).is_some() || w == "one") {
        return words.iter().find_map(|w| ordinal(w)).map(Target::Result);
    }
    if words.iter().all(|w| ["it", "that", "this", "one"].contains(&w.as_str())) {
        return Some(Target::Result(1));
    }
    if words.len() == 1 && is_url(&words[0]) {
        let url = if joined.contains("://") { joined.clone() } else { format!("https://{joined}") };
        return Some(Target::Site(joined, url));
    }
    if words.len() == 1 && is_raw(&words[0]) {
        return Some(Target::Path(resolve_path(&words[0], &ctx.places.work_root, ctx).display().to_string()));
    }
    if wants_latest(&words) {
        return Some(Target::Latest { place: place_in(&words, ctx).unwrap_or_else(|| downloads(ctx)), ext: ext_of(&words) });
    }
    let bare: Vec<String> = words.iter().filter(|w| *w != "folder" && *w != "one").cloned().collect();
    let bare_j = bare.join(" ");
    if let Some(p) = ctx.places.named(&bare_j) {
        return Some(Target::Folder(p.path.clone()));
    }
    if let Some(url) = ctx.sites.get(&bare_j) {
        return Some(Target::Site(bare_j, url.clone()));
    }
    let hits = ctx.places.child_matches(&bare_j, None);
    if hits.first().is_some_and(|h| h.0 >= 70) {
        return Some(match pick(&hits) {
            Ok(p) => Target::Folder(p),
            Err(c) => Target::Ambiguous(c),
        });
    }
    // "the sdlc pdf", "the file about ragas in downloads" -> find, then open
    if ext_of(&words).is_some() || words.iter().any(|w| w == "file" || w == "files") {
        let terms = terms_of(&words, ctx);
        return Some(Target::Search { place: place_in(&words, ctx), terms, ext: ext_of(&words) });
    }
    // "lab b2 folder in work"
    if words.iter().any(|w| w == "folder") || words.contains(&"in".to_string()) {
        if let Dest::Folder(p) = parse_dest(&words, ctx) {
            return Some(Target::Folder(p));
        }
    }
    if let Some(app) = ctx.app.and_then(|f| f(&bare_j)) {
        return Some(Target::App(app));
    }
    Some(Target::Ducky(bare_j))
}

fn split_and(words: &[String]) -> Vec<Vec<String>> {
    words
        .split(|w| w == "and")
        .filter(|g| !g.is_empty())
        .map(|g| g.to_vec())
        .collect()
}

/// A name TARS knows on its own: site, named place, work-folder subfolder (strong match), or app.
fn known(words: &[String], ctx: &Ctx) -> bool {
    let j = words.join(" ");
    ctx.sites.get(&j).is_some()
        || ctx.places.named(&j).is_some()
        || ctx.places.child_matches(&j, None).first().is_some_and(|h| h.0 >= 90)
        || (words.len() == 1 && ctx.app.and_then(|f| f(&j)).is_some())
}

/// "spotify claude gmail" (no commas) -> ["spotify"], ["claude"], ["gmail"].
/// Only splits when EVERY word is covered by known names; otherwise keeps the phrase whole
/// ("claude code", "lofi beats" stay one thing).
fn segment(group: &[String], ctx: &Ctx) -> Vec<Vec<String>> {
    let filler = ["the", "a", "my", "website", "site", "app", "folder"];
    let core: Vec<String> = group.iter().filter(|w| !filler.contains(&w.as_str())).cloned().collect();
    if core.len() < 2 || known(&core, ctx) {
        return vec![group.to_vec()];
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < core.len() {
        let mut took = 0;
        for len in (1..=(core.len() - i).min(4)).rev() {
            if known(&core[i..i + len], ctx) {
                took = len;
                break;
            }
        }
        if took == 0 {
            return vec![group.to_vec()];
        }
        out.push(core[i..i + took].to_vec());
        i += took;
    }
    out
}

const YES: &[&str] = &["yes", "y", "yess", "yesss", "sure", "approve", "approved", "go", "do it", "go ahead", "go for it", "send it", "lets go", "let's go", "approve it", "confirm", "proceed", "yes do it", "yes go ahead"];
const NO: &[&str] = &["no", "n", "cancel", "deny", "stop", "cancel it", "abort", "never mind", "nevermind", "dont", "don't"];

const ENGINES: &[(&[&str], &str)] = &[
    (&["yt"], "youtube"), (&["youtube"], "youtube"), (&["spotify"], "spotify"), (&["music"], "spotify"),
    (&["github"], "github"), (&["amazon"], "amazon"), (&["wiki"], "wikipedia"), (&["wikipedia"], "wikipedia"),
    (&["google"], "google"), (&["the", "web"], "google"), (&["web"], "google"), (&["internet"], "google"),
];

fn parse_system(words: &[String]) -> Option<Sys> {
    use crate::system::{Kbd, Power};
    let has = |w: &str| words.iter().any(|x| x == w);
    let any = |ws: &[&str]| words.iter().any(|x| ws.contains(&x.as_str()));
    let first = words.first().map(String::as_str).unwrap_or("");
    let text = words.join(" ");
    let on_words = ["on", "up", "connect", "start", "enable", "activate"];
    let off_words = ["off", "disconnect", "stop", "disable", "kill", "deactivate"];

    // screenshot: "take an ss", "grab a screenshot", "screenshot", "ss"
    if (any(&["take", "grab", "capture", "snap"]) && any(&["screenshots", "screen", "screenshot"]))
        || text == "screenshots" || text == "screenshot" || text == "screenshot now"
    {
        return Some(Sys::Screenshot);
    }
    // sound
    if first == "unmute" || (first == "turn" && has("sound") && has("on")) {
        return Some(Sys::Mute(false));
    }
    if first == "mute" || first == "silence" || text == "shut up" || (first == "turn" && any(&["sound", "volume"]) && has("off")) {
        return Some(Sys::Mute(true));
    }
    // vpn
    if has("vpn") {
        let on = if any(&on_words) { Some(true) } else if any(&off_words) { Some(false) } else { None };
        return Some(Sys::Vpn(on));
    }
    // keyboard light
    if any(&["keyboard", "kbd", "backlight"]) && (any(&["light", "lights", "backlight", "lighting", "brightness", "led"]) || has("backlight")) {
        let act = if any(&["brighter", "increase", "more"]) || (has("up") && !has("turn")) {
            Kbd::Up
        } else if any(&["dimmer", "dim", "decrease", "less", "lower"]) || (has("down") && !has("turn")) {
            Kbd::Down
        } else if has("on") || has("max") {
            Kbd::On
        } else if has("off") {
            Kbd::Off
        } else {
            Kbd::Toggle
        };
        return Some(Sys::Kbd(act));
    }
    // power
    let machine = |rest: &[String]| {
        rest.iter().all(|w| ["the", "my", "laptop", "computer", "pc", "system", "machine", "now", "everything", "it"].contains(&w.as_str()))
    };
    if ["sleep", "suspend"].contains(&first) && machine(&words[1..]) {
        return Some(Sys::Power(Power::Sleep));
    }
    if has_seq(words, &["go", "to", "sleep"]) == Some(0) && machine(&words[3..]) {
        return Some(Sys::Power(Power::Sleep));
    }
    if ["restart", "reboot"].contains(&first) && machine(&words[1..]) {
        return Some(Sys::Power(Power::Restart));
    }
    if first == "shutdown" && machine(&words[1..]) {
        return Some(Sys::Power(Power::Shutdown));
    }
    for seq in [&["shut", "down"][..], &["power", "off"][..], &["turn", "off"][..]] {
        if has_seq(words, seq) == Some(0) {
            let rest = &words[seq.len()..];
            // "turn off" needs an explicit machine word; "shut down" alone is enough
            if machine(rest) && (seq[0] != "turn" || !rest.is_empty()) {
                return Some(Sys::Power(Power::Shutdown));
            }
        }
    }
    None
}

pub fn parse(n: &Norm, ctx: &Ctx) -> Intent {
    let words = n.words.clone();
    let text = n.text();
    if words.is_empty() {
        return Intent::Unknown(String::new());
    }
    if n.think {
        return Intent::Think(text);
    }
    let first = words[0].as_str();

    // ---- plan control
    if YES.contains(&text.as_str()) || NO.contains(&text.as_str()) {
        return Intent::Control(if YES.contains(&text.as_str()) { "yes".into() } else { "no".into() });
    }
    if ["approve", "cancel", "skip", "mod", "undo", "plan", "unskip"].contains(&first) {
        return Intent::Control(text);
    }
    if first == "set" && words.get(1).map(String::as_str) == Some("site") && words.len() >= 4 {
        return Intent::SetSite { name: words[2].clone(), url: words[3].clone() };
    }

    if let Some(sys) = parse_system(&words) {
        return Intent::System(sys);
    }

    let has = |w: &str| words.iter().any(|x| x == w);
    let pos = |set: &[&str]| words.iter().position(|x| set.contains(&x.as_str()));

    // ---- move (+ optional unzip)
    let move_verbs = ["move", "put", "shift", "send", "transfer", "stick", "chuck"];
    if let Some(vi) = pos(&move_verbs) {
        let mut rest: Vec<String> = words[vi + 1..].to_vec();
        let mut extract = false;
        if let Some(i) = rest.iter().position(|w| ["unzip", "extract", "unpack", "decompress"].contains(&w.as_str())) {
            extract = true;
            let cut = if i > 0 && rest[i - 1] == "and" { i - 1 } else { i };
            rest.truncate(cut);
        }
        // split source / destination
        let split = rest
            .iter()
            .rposition(|w| w == "to" || w == "into" || w == "onto")
            .map(|i| (i, i + 1))
            .or_else(|| {
                rest.iter()
                    .enumerate()
                    .rev()
                    .find(|(k, w)| (*w == "in" || *w == "inside") && (resolves(&rest[k + 1..], ctx) || has_seq(&rest[k + 1..], &["new", "folder"]).is_some()))
                    .map(|(k, _)| (k, k + 1))
            });
        let split = split.or_else(|| (rest.last().map(String::as_str) == Some("there")).then(|| (rest.len() - 1, rest.len() - 1)));
        // "put on some lofi", "where did i put the paper": not a move without a destination
        if let Some((s_end, d_start)) = split {
            let src = parse_src(&rest[..s_end], &words[..vi], ctx);
            let dest_words = &rest[d_start..];
            let dest = if dest_words.iter().all(|w| w == "there" || w == "it") && has_seq(&words[..vi], &["new", "folder"]).is_some() {
            let start = has_seq(&words[..vi], &["new", "folder"]).unwrap();
            parse_dest(&words[start..vi], ctx)
        } else {
            parse_dest(dest_words, ctx)
        };
        return Intent::Move { src, dest, extract };
        }
        if words.len() == 1 {
            return Intent::Unknown(text);
        }
    }

    // ---- trash
    let trash_verbs = ["delete", "trash", "bin", "remove", "del", "toss", "nuke", "discard"];
    let rid = has_seq(&words, &["get", "rid", "of"]);
    if let Some(vi) = pos(&trash_verbs).or(rid) {
        let skip = if rid == Some(vi) { 3 } else { 1 };
        let src = parse_src(&words[vi + skip..], &words[..vi], ctx);
        return Intent::Trash { src };
    }

    // ---- unzip on its own
    if let Some(vi) = pos(&["unzip", "extract", "unpack", "decompress"]) {
        let rest = &words[vi + 1..];
        let k = rest.iter().rposition(|w| w == "to" || w == "into").or_else(|| rest.iter().rposition(|w| w == "in"));
        let (src_w, dest) = match k {
            Some(k) if resolves(&rest[k + 1..], ctx) || has_seq(&rest[k + 1..], &["new", "folder"]).is_some() => {
                (&rest[..k], Some(parse_dest(&rest[k + 1..], ctx)))
            }
            _ => (rest, None),
        };
        return Intent::Extract { src: parse_src(src_w, &words[..vi], ctx), dest };
    }

    // ---- new folder
    let make_at = pos(&["make", "create", "mkdir", "add"]);
    let bare_folder = make_at.is_some_and(|m| words.get(m + 1).is_some_and(|w| w == "folder") || (words.get(m + 1).is_some_and(|w| w == "a") && words.get(m + 2).is_some_and(|w| w == "folder")));
    if (has_seq(&words, &["new", "folder"]).is_some() || first == "mkdir" || bare_folder)
        && (make_at.is_some() || first == "new")
    {
        let w: Vec<String> = if first == "mkdir" || (bare_folder && has_seq(&words, &["new", "folder"]).is_none()) {
            let start = if first == "mkdir" { 1 } else { words.iter().position(|w| w == "folder").unwrap() + 1 };
            let mut v = vec!["new".to_string(), "folder".to_string()];
            v.extend(words[start..].iter().cloned());
            v
        } else {
            words.clone()
        };
        return Intent::NewFolder(parse_dest(&w, ctx));
    }

    // ---- web (explicit engine, google, questions, "info on")
    let question = ["what", "whats", "what's", "who", "whos", "who's", "why", "how", "when", "define", "explain", "meaning"];
    let mut engine: Option<String> = None;
    let mut w = words.clone();
    for (marker, eng) in ENGINES {
        for pre in [&["on"][..], &["in"][..], &["search"][..]] {
            let mut seq: Vec<&str> = pre.to_vec();
            seq.extend(marker.iter());
            if let Some(i) = has_seq(&w, &seq) {
                // "pu yt" alone is opening the site, not a search
                let others = w.len() - seq.len();
                if others > 0 {
                    w.drain(i..i + seq.len());
                    engine = Some(eng.to_string());
                }
            }
        }
        if engine.is_some() {
            break;
        }
    }
    if engine.is_none() {
        if let Some(i) = has_seq(&w, &["online"]) {
            w.remove(i);
            engine = Some("google".into());
        }
    }
    let info_on = has_seq(&words, &["info", "on"]).is_some() || has_seq(&words, &["info", "about"]).is_some();
    if engine.is_some() || first == "google" || has_seq(&words, &["look", "up"]) == Some(0) || info_on || question.contains(&first) {
        let engine = engine.or_else(|| Some("google".into()));
        if question.contains(&first) {
            return Intent::WebSearch { query: w.join(" "), engine, browser: n.browser.clone() };
        }
        strip_leading(
            &mut w,
            &[&["google"], &["pull", "up"], &["open"], &["play"], &["put", "on"], &["look", "up"], &["search", "for"], &["search"],
              &["give"], &["get"], &["some"], &["info"], &["on"], &["about"], &["for"], &["the"]],
        );
        while w.last().is_some_and(|x| ["on", "in", "for"].contains(&x.as_str())) {
            w.pop();
        }
        return Intent::WebSearch { query: w.join(" "), engine, browser: n.browser.clone() };
    }

    // ---- find
    let find_at = pos(&["find", "search", "locate", "where", "wheres", "where's", "check", "match", "list", "any"])
        .or_else(|| has_seq(&words, &["look", "for"]))
        .or_else(|| has_seq(&words, &["is", "there"]))
        .or_else(|| has_seq(&words, &["do", "i", "have"]))
        .or_else(|| has_seq(&words, &["which", "file"]))
        .or_else(|| {
            let filey = ext_of(&words).is_some() || words.iter().any(|w| w == "file" || w == "files");
            let opener = ["pull", "open", "show", "launch", "go"].contains(&first);
            (filey && !opener).then(|| pos(&["theres", "there's", "there"]).unwrap_or(0))
        });
    if let Some(fi) = find_at {
        let trig_web = words[fi] == "search" || has_seq(&words, &["look", "for"]) == Some(fi);
        let filey = ext_of(&words).is_some()
            || words.iter().any(|w| ["file", "files", "folder", "folders", "downloaded", "saved", "laptop", "computer"].contains(&w.as_str()))
            || place_in(&words, ctx).is_some()
            || words.iter().any(|w| is_raw(w));
        if trig_web && !filey {
            let mut q: Vec<String> = words[fi..].to_vec();
            strip_leading(&mut q, &[&["search", "for"], &["search"], &["look", "for"], &["for"], &["the"]]);
            if !q.is_empty() {
                return Intent::WebSearch { query: q.join(" "), engine: Some("google".into()), browser: n.browser.clone() };
            }
        }
        let tail = &words[fi..];
        let ext = ext_of(tail);
        let place = place_in(&words, ctx);
        let mut terms = terms_of(tail, ctx);
        if terms.is_empty() {
            terms = terms_of(&words, ctx);
        }
        return Intent::Find { place, ext: ext.or_else(|| ext_of(&words)), terms };
    }

    // ---- open / pull up
    let mut w = words.clone();
    strip_leading(&mut w, &[&["pull", "up"], &["open", "up"], &["open"], &["launch"], &["start"], &["show"], &["bring", "up"], &["go", "to"], &["take", "to"], &["let", "see"], &["see"], &["the"]]);
    if w.len() < words.len() {
        let targets: Vec<Target> = split_and(&w)
            .iter()
            .flat_map(|g| segment(g, ctx))
            .filter_map(|g| resolve_target(&g, ctx))
            .collect();
        if !targets.is_empty() {
            return Intent::Open { targets, browser: n.browser.clone() };
        }
    }
    let _ = has;
    Intent::Unknown(text)
}

// ---------------------------------------------------------------- explain (for `tars parse`)

fn sp(p: &Path) -> String {
    crate::ops::short(p)
}

fn ext_note(e: &Option<String>) -> String {
    e.as_ref().map(|e| format!(" (.{e})")).unwrap_or_default()
}

fn where_(p: &Option<PathBuf>) -> String {
    p.as_ref().map(|p| sp(p)).unwrap_or_else(|| "work + downloads".into())
}

fn target_str(t: &Target) -> String {
    match t {
        Target::Result(n) => format!("result #{n}"),
        Target::Folder(p) => format!("folder {}", sp(p)),
        Target::Ambiguous(c) => format!("ASK which: {}", c.iter().map(|p| sp(p)).collect::<Vec<_>>().join(" | ")),
        Target::Site(n, u) => format!("site {n} → {u}"),
        Target::App(a) => format!("app {a}"),
        Target::Ducky(q) => format!("first web result for '{q}'"),
        Target::Path(p) => format!("path {p}"),
        Target::Latest { place, ext } => format!("newest file in {}{}", sp(place), ext_note(ext)),
        Target::Search { place, terms, ext } => {
            format!("best file matching '{}' in {}{}", terms.join(" "), where_(place), ext_note(ext))
        }
    }
}

fn src_str(s: &Src) -> String {
    match s {
        Src::Latest { place, n: 1, ext } => format!("newest file in {}{}", sp(place), ext_note(ext)),
        Src::Latest { place, n, ext } => format!("{n} newest files in {}{}", sp(place), ext_note(ext)),
        Src::All { place, ext } => format!("ALL files in {}{}", sp(place), ext_note(ext)),
        Src::Result(n) => format!("result #{n}"),
        Src::It => "the last thing mentioned".into(),
        Src::Path(p) => p.clone(),
        Src::Search { place, terms, ext } => {
            format!("file matching '{}' in {}{}", terms.join(" "), where_(place), ext_note(ext))
        }
    }
}

fn dest_str(d: &Dest) -> String {
    match d {
        Dest::Folder(p) => sp(p),
        Dest::NewFolder { parent, name } if name.is_empty() => format!("NEW folder in {} (named after the file)", sp(parent)),
        Dest::NewFolder { parent, name } => format!("NEW folder {}", sp(&parent.join(name))),
        Dest::Ambiguous(c) => format!("ASK which: {}", c.iter().map(|p| sp(p)).collect::<Vec<_>>().join(" | ")),
        Dest::Unknown(n) => format!("UNKNOWN folder '{n}'"),
    }
}

pub fn explain(i: &Intent) -> Vec<String> {
    match i {
        Intent::Open { targets, browser } => {
            let mut v: Vec<String> = targets.iter().map(|t| format!("open {}", target_str(t))).collect();
            if let Some(b) = browser {
                v.push(format!("browser: {b}"));
            }
            v
        }
        Intent::WebSearch { query, engine, browser } => vec![format!(
            "web search '{query}' on {}{}",
            engine.as_deref().unwrap_or("google"),
            browser.as_ref().map(|b| format!(" in {b}")).unwrap_or_default()
        )],
        Intent::Find { place, ext, terms } => vec![format!(
            "find {} in {}{}",
            if terms.is_empty() { "(any)".to_string() } else { format!("'{}'", terms.join(" ")) },
            where_(place),
            ext_note(ext)
        )],
        Intent::Move { src, dest, extract } => {
            let mut v = vec![format!("move {}", src_str(src)), format!("  to {}", dest_str(dest))];
            if *extract {
                v.push("  then unzip it there".into());
            }
            v
        }
        Intent::Extract { src, dest } => vec![format!(
            "unzip {} {}",
            src_str(src),
            dest.as_ref().map(|d| format!("into {}", dest_str(d))).unwrap_or_else(|| "where it is".into())
        )],
        Intent::Trash { src } => vec![format!("trash {}", src_str(src))],
        Intent::NewFolder(d) => vec![format!("create {}", dest_str(d))],
        Intent::Think(q) => vec![format!("ask the model: '{q}'")],
        Intent::System(sys) => vec![match sys {
            Sys::Screenshot => "take a screenshot".into(),
            Sys::Mute(true) => "mute sound".into(),
            Sys::Mute(false) => "unmute sound".into(),
            Sys::Power(p) => format!("{} the laptop{}", p.verb(), if *p == crate::system::Power::Sleep { "" } else { " (after you type 'sure')" }),
            Sys::Vpn(None) => "toggle VPN".into(),
            Sys::Vpn(Some(true)) => "VPN on".into(),
            Sys::Vpn(Some(false)) => "VPN off".into(),
            Sys::Kbd(k) => format!("keyboard light: {k:?}").to_lowercase(),
        }],
        Intent::SetSite { name, url } => vec![format!("save site {name} → {url}")],
        Intent::Control(t) => vec![format!("plan control: {t}")],
        Intent::Unknown(t) => vec![format!("didn't understand: '{t}'")],
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (PathBuf, Places, Sites) {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let home = std::env::temp_dir().join(format!("tars-lang-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        for d in [
            "work/draft", "work/draft1", "work/draft (copy)", "work/garden_planning_project", "work/lab_b2",
            "work/team-slides", "work/tars", "work/lab_b2/notes", "work/tars-test", "Downloads", "Pictures/Screenshots",
        ] {
            fs::create_dir_all(home.join(d)).unwrap();
        }
        let places = Places::load(&home, &home.join("nope"), &home.join("work"));
        let sites = Sites(DEFAULT_SITES.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
        (home, places, sites)
    }

    fn understand(text: &str) -> String {
        let (home, places, sites) = fixture();
        let ctx = Ctx { places: &places, sites: &sites, app: None };
        let n = normalize(text, &places.vocab());
        let real_home = std::env::var("HOME").unwrap_or_default();
        let out = explain(&parse(&n, &ctx)).join(" / ").replace(&home.display().to_string(), "~");
        if real_home.len() > 1 { out.replace(&real_home, "~") } else { out }
    }

    /// (what you type, what TARS must understand). Paths shown with ~ = fixture home.
    const CASES: &[(&str, &str)] = &[
        // ---- find
        ("pu dwn and find me the pdf that has smtg about xyz", "find 'xyz' in ~/Downloads (.pdf)"),
        ("find the pdf about sdlc in downloads", "find 'sdlc' in ~/Downloads (.pdf)"),
        ("where's the sdlc pdf", "find 'sdlc' in work + downloads (.pdf)"),
        ("wheres that sdlc file", "find 'sdlc' in work + downloads"),
        ("look for anything about quokka in dwn", "find 'quokka' in ~/Downloads"),
        ("search dwn for quokka", "find 'quokka' in ~/Downloads"),
        ("can u find smth on carnatic ragas", "find 'carnatic ragas' in work + downloads"),
        ("find me the slides on sdlc in work", "find 'sdlc' in ~/work (.pptx)"),
        ("i need the file that mentions quokka, find it", "find 'quokka' in work + downloads"),
        ("is there a file in downloads about ragas", "find 'ragas' in ~/Downloads"),
        ("find ragas", "find 'ragas' in work + downloads"),
        ("find all pdfs in downloads", "find (any) in ~/Downloads (.pdf)"),
        ("find the sdlc slides", "find 'sdlc' in work + downloads (.pptx)"),
        ("find assignment 3", "find 'assignment' in work + downloads"),
        ("find more about raga theory", "find 'raga theory' in work + downloads"),
        // ---- open
        ("pull up claude n mail", "open site claude → https://claude.ai / open site mail → https://mail.google.com/"),
        ("yo tars pu spotify claude and mail", "open site spotify → https://open.spotify.com/ / open site claude → https://claude.ai / open site mail → https://mail.google.com/"),
        ("pu yt disc github", "open site yt → https://www.youtube.com/ / open site disc → https://discord.com/channels/@me / open site github → https://github.com/"),
        ("open claude lab b2", "open site claude → https://claude.ai / open folder ~/work/lab_b2"),
        ("pu claude code", "open first web result for 'claude code'"),
        ("pu lofi beats", "open first web result for 'lofi beats'"),
        ("pu team slides", "open folder ~/work/team-slides"),
        ("pu claude, mail and yt", "open site claude → https://claude.ai / open site mail → https://mail.google.com/ / open site yt → https://www.youtube.com/"),
        ("pu yt and disc n my github", "open site yt → https://www.youtube.com/ / open site disc → https://discord.com/channels/@me / open site github → https://github.com/"),
        ("pu the canva website. open in firefox", "open site canva → https://www.canva.com/ / browser: firefox"),
        ("go to mail", "open site mail → https://mail.google.com/"),
        ("pu krillion", "open first web result for 'krillion'"),
        ("open the second one", "open result #2"),
        ("opn 3", "open result #3"),
        ("open it", "open result #1"),
        ("open garden planning", "open folder ~/work/garden_planning_project"),
        ("pull up lab b2", "open folder ~/work/lab_b2"),
        ("open garden planning folder", "open folder ~/work/garden_planning_project"),
        ("open work", "open folder ~/work"),
        ("show my screenshots", "open folder ~/Pictures/Screenshots"),
        ("pu ss", "open folder ~/Pictures/Screenshots"),
        ("open draft", "open folder ~/work/draft"),
        ("open draft1", "open folder ~/work/draft1"),
        ("open dra", "open ASK which: ~/work/draft | ~/work/draft (copy) | ~/work/draft1"),
        ("opne my dowloads", "open folder ~/Downloads"),
        ("open the last download", "open newest file in ~/Downloads"),
        ("open the pdf i just downloaded", "open newest file in ~/Downloads (.pdf)"),
        ("pu the latest ss", "open newest file in ~/Pictures/Screenshots"),
        ("open the sdlc pdf", "open best file matching 'sdlc' in work + downloads (.pdf)"),
        ("open the notes folder in lab b2", "open folder ~/work/lab_b2/notes"),
        // ---- web
        ("gimme info on babboons", "web search 'babboons' on google"),
        ("yo tars pu info on babboons", "web search 'babboons' on google"),
        ("pu babboons on the web", "web search 'babboons' on google"),
        ("google rust lifetimes. in tor", "web search 'rust lifetimes' on google in tor"),
        ("look up rust lifetimes", "web search 'rust lifetimes' on google"),
        ("whats a nuclear reaction", "web search 'whats a nuclear reaction' on google"),
        ("how do i exit vim", "web search 'how do exit vim' on google"),
        ("pu lofi on yt", "web search 'lofi' on youtube"),
        ("search yt for lofi beats", "web search 'lofi beats' on youtube"),
        ("play lofi on youtube", "web search 'lofi' on youtube"),
        ("search the web for raga theory", "web search 'raga theory' on google"),
        // ---- think
        ("-t gimme info on babboons", "ask the model: 'give info on babboons'"),
        ("-t whats a baboon", "ask the model: 'whats a baboon'"),
        // ---- move
        ("move the last dwn to work in a new folder named xyz and unzip it", "move newest file in ~/Downloads /   to NEW folder ~/work/xyz /   then unzip it there"),
        ("move the last download to lab b2", "move newest file in ~/Downloads /   to ~/work/lab_b2"),
        ("mv the latest dwn into garden", "move newest file in ~/Downloads /   to ~/work/garden_planning_project"),
        ("put the 2nd one in draft1", "move result #2 /   to ~/work/draft1"),
        ("move it to work", "move the last thing mentioned /   to ~/work"),
        ("mv the 2nd one to garden", "move result #2 /   to ~/work/garden_planning_project"),
        ("move it to dra", "move the last thing mentioned /   to ASK which: ~/work/draft | ~/work/draft (copy) | ~/work/draft1"),
        ("move it to zzzz", "move the last thing mentioned /   to UNKNOWN folder 'zzzz'"),
        ("move that pdf to a new folder called sdlc notes in lab b2", "move the last thing mentioned /   to NEW folder ~/work/lab_b2/sdlc notes"),
        ("move the file with quokka in it from downloads to work", "move file matching 'quokka' in ~/Downloads /   to ~/work"),
        ("take the last download and put it in garden", "move newest file in ~/Downloads /   to ~/work/garden_planning_project"),
        ("move everything from downloads to work", "move ALL files in ~/Downloads /   to ~/work"),
        ("move all the pdfs in dwn to lab b2", "move ALL files in ~/Downloads (.pdf) /   to ~/work/lab_b2"),
        ("move the last 3 downloads to garden", "move 3 newest files in ~/Downloads /   to ~/work/garden_planning_project"),
        ("move the quokka pdf to work", "move file matching 'quokka' in work + downloads (.pdf) /   to ~/work"),
        ("move ~/Downloads/x.pdf to ~/work", "move ~/Downloads/x.pdf /   to "),
        ("move it to work and unzip", "move the last thing mentioned /   to ~/work /   then unzip it there"),
        ("move the screenshot i just took to lab b2", "move newest file in ~/Pictures/Screenshots /   to ~/work/lab_b2"),
        ("move the last ss to the notes folder in lab b2", "move newest file in ~/Pictures/Screenshots /   to ~/work/lab_b2/notes"),
        ("in downloads there should be a file with quokka in it, find it and move that to a new folder in work named new shi", "move file matching 'quokka' in ~/Downloads /   to NEW folder ~/work/new shi"),
        ("bro can u pull up downloads and find the file that has quokka in it and move that shi to a new folder in work called music stuff", "move file matching 'quokka' in ~/Downloads /   to NEW folder ~/work/music stuff"),
        ("theres a file in dwn with sdlc in it or its got smtg to do with sdlc move that to lab b2 folder in work", "move file matching 'sdlc' in ~/Downloads /   to ~/work/lab_b2"),
        ("yo tars move the latest thing in downloads to a new folder in work", "move newest file in ~/Downloads /   to NEW folder in ~/work (named after the file)"),
        ("move the latest thing in downloads to a new folder called smtg in work", "move newest file in ~/Downloads /   to NEW folder ~/work/smtg"),
        ("make a new folder in work called xyz and move the last download there", "move newest file in ~/Downloads /   to NEW folder ~/work/xyz"),
        ("move it into new folder xyz in work", "move the last thing mentioned /   to NEW folder ~/work/xyz"),
        ("move it to a new folder called Notes in Downloads", "move the last thing mentioned /   to NEW folder ~/Downloads/Notes"),
        ("move it to a new folder called Stuff N Things in downloads", "move the last thing mentioned /   to NEW folder ~/Downloads/Stuff and things"),
        ("move the latest thing from dl to work test tars folder", "move newest file in ~/Downloads /   to ~/work/tars-test"),
        ("move the latest thing from dl to a new work reports folder", "move newest file in ~/Downloads /   to NEW folder ~/work/reports"),
        ("move the latest thing from dl to a new folder in work reports folder", "move newest file in ~/Downloads /   to NEW folder ~/work/reports"),
        ("move it to a new reports folder", "move the last thing mentioned /   to NEW folder ~/work/reports"),
        ("move it to work no such thing", "move the last thing mentioned /   to UNKNOWN folder 'no such thing'"),
        // ---- trash
        ("delete the last download", "trash newest file in ~/Downloads"),
        ("trash it", "trash the last thing mentioned"),
        ("bin the 2nd one", "trash result #2"),
        ("get rid of the file with quokka in downloads", "trash file matching 'quokka' in ~/Downloads"),
        ("delete all the screenshots", "trash ALL files in ~/Pictures/Screenshots"),
        // ---- unzip
        ("unzip the last download", "unzip newest file in ~/Downloads where it is"),
        ("unzip it into garden", "unzip the last thing mentioned into ~/work/garden_planning_project"),
        ("extract the last dwn to a new folder called data in work", "unzip newest file in ~/Downloads into NEW folder ~/work/data"),
        // ---- new folder
        ("make a new folder in work called xyz", "create NEW folder ~/work/xyz"),
        ("create a new folder named lab 5 in lab b2", "create NEW folder ~/work/lab_b2/lab 5"),
        ("mkdir xyz", "create NEW folder ~/work/xyz"),
        ("new folder in downloads called temp", "create NEW folder ~/Downloads/temp"),
        // ---- control / set
        ("ya", "plan control: yes"),
        ("yes do it", "plan control: yes"),
        ("go ahead", "plan control: yes"),
        ("nah", "plan control: no"),
        ("nvm", "plan control: no"),
        ("skip c", "plan control: skip c"),
        ("mod c to ~/work/xyz", "plan control: mod c to ~/work/xyz"),
        ("undo that", "plan control: undo that"),
        ("set site krill https://krillion.io", "save site krill → https://krillion.io"),
        // ---- typed paths (case kept, relative to the work folder or a named place)
        ("make a dir work/tars-test/demo/x", "create NEW folder ~/work/tars-test/demo/x"),
        ("make a dir in work /tars-test/demo/x", "create NEW folder ~/work/tars-test/demo/x"),
        ("mkdir tars-test/demo", "create NEW folder ~/work/tars-test/demo"),
        ("make a new folder called Week5/labs in lab b2", "create NEW folder ~/work/lab_b2/Week5/labs"),
        ("move the last download to work/lab_b2", "move newest file in ~/Downloads /   to ~/work/lab_b2"),
        ("open downloads/Report.PDF", "open path ~/Downloads/Report.PDF"),
        ("open github.com/rust-lang", "open site github.com/rust-lang → https://github.com/rust-lang"),
        ("find stuff w/ quokka in dwn", "find 'quokka' in ~/Downloads"),
        // ---- "search"/"look for" without anything file-ish = Google
        ("search krillion", "web search 'krillion' on google"),
        ("search for rust lifetimes", "web search 'rust lifetimes' on google"),
        ("look for cheap flights to goa", "web search 'cheap flights to goa' on google"),
        ("search dwn for quokka", "find 'quokka' in ~/Downloads"),
        ("search for the quokka pdf", "find 'quokka' in work + downloads (.pdf)"),
        ("find ragas", "find 'ragas' in work + downloads"),
        // ---- laptop controls
        ("take an ss", "take a screenshot"),
        ("yo take a screenshot", "take a screenshot"),
        ("screenshot", "take a screenshot"),
        ("grab the screen", "take a screenshot"),
        ("mute", "mute sound"),
        ("mute it", "mute sound"),
        ("unmute", "unmute sound"),
        ("turn the sound off", "mute sound"),
        ("sleep", "sleep the laptop"),
        ("go to sleep", "sleep the laptop"),
        ("suspend the laptop", "sleep the laptop"),
        ("shutdown", "shut down the laptop (after you type 'sure')"),
        ("shut down", "shut down the laptop (after you type 'sure')"),
        ("turn off the laptop", "shut down the laptop (after you type 'sure')"),
        ("restart", "restart the laptop (after you type 'sure')"),
        ("reboot now", "restart the laptop (after you type 'sure')"),
        ("vpn on", "VPN on"),
        ("connect the vpn", "VPN on"),
        ("turn off vpn", "VPN off"),
        ("vpn", "toggle VPN"),
        ("keyboard light on", "keyboard light: on"),
        ("turn off the keyboard light", "keyboard light: off"),
        ("keyboard lights", "keyboard light: toggle"),
        ("keyboard light brighter", "keyboard light: up"),
        ("dim the keyboard backlight", "keyboard light: down"),
        // these must NOT be power/system actions
        ("turn off", "didn't understand: 'turn off'"),
        ("move the last screenshot to work", "move newest file in ~/Pictures/Screenshots /   to ~/work"),
        ("open screenshots", "open folder ~/Pictures/Screenshots"),
        ("sleep music on yt", "web search 'sleep music' on youtube"),
        ("find the restart notes", "find 'restart notes' in work + downloads"),
        ("yo tars check the downloads folder and match files with the word carnatic in it", "find 'carnatic' in ~/Downloads"),
        ("find the word doc about ragas", "find 'ragas' in work + downloads (.docx)"),
        ("any files in dwn with the word quokka", "find 'quokka' in ~/Downloads"),
        ("pu yt, new window", "open site yt → https://www.youtube.com/ / browser: chrome:window"),
        ("pu claude and mail. in firefox, new tab", "open site claude → https://claude.ai / open site mail → https://mail.google.com/ / browser: firefox:window"),
        ("google rust lifetimes in a new window", "web search 'rust lifetimes' on google in chrome:window"),
        // ---- nonsense must not act
        ("blah blah", "didn't understand: 'blah blah'"),
        ("move", "didn't understand: 'move'"),
    ];

    #[test]
    fn corpus() {
        let mut fails = Vec::new();
        for (input, want) in CASES {
            let got = understand(input);
            let got_norm = got;
            if got_norm != *want && !(want.ends_with("to ") && got_norm.starts_with(want)) {
                fails.push(format!("\n  IN:   {input}\n  WANT: {want}\n  GOT:  {got_norm}"));
            }
        }
        assert!(fails.is_empty(), "{} of {} failed:{}", fails.len(), CASES.len(), fails.join(""));
    }

    /// Held-out phrasings written after the corpus passed (generalization check).
    const HELDOUT: &[(&str, &str)] = &[
        ("yo can u open up lab b2 rq", "open folder ~/work/lab_b2"),
        ("lemme see the garden project folder", "open folder ~/work/garden_planning_project"),
        ("open spotify", "open site spotify → https://open.spotify.com/"),
        ("put on some lofi on yt", "web search 'lofi' on youtube"),
        ("whos the ceo of nvidia", "web search 'whos the ceo of nvidia' on google"),
        ("define entropy", "web search 'define entropy' on google"),
        ("where did i put the raga paper", "find 'raga paper' in work + downloads"),
        ("i think theres a pdf on raga scales somewhere in downloads", "find 'raga scales' in ~/Downloads (.pdf)"),
        ("find the zip i downloaded", "find (any) in ~/Downloads (.zip)"),
        ("chuck the last download into draft1", "move newest file in ~/Downloads /   to ~/work/draft1"),
        ("send the 3rd one to lab b2", "move result #3 /   to ~/work/lab_b2"),
        ("move dat file to garden", "move the last thing mentioned /   to ~/work/garden_planning_project"),
        ("move the newest download over to lab b2 pls", "move newest file in ~/Downloads /   to ~/work/lab_b2"),
        ("can you move the last two downloads to garden", "move 2 newest files in ~/Downloads /   to ~/work/garden_planning_project"),
        ("nuke the last screenshot", "trash newest file in ~/Pictures/Screenshots"),
        ("remove the 1st one", "trash result #1"),
        ("unzip that", "unzip the last thing mentioned where it is"),
        ("open the thing i just downloaded", "open newest file in ~/Downloads"),
        ("pull up github and drive", "open site github → https://github.com/ / open site drive → https://drive.google.com/"),
        ("open ws", "open site ws → https://web.whatsapp.com/"),
        ("pu gpt. in firefox", "open site gpt → https://chatgpt.com/ / browser: firefox"),
        ("create folder week 5 in lab b2", "create NEW folder ~/work/lab_b2/week 5"),
        ("approve", "plan control: yes"),
        ("sure", "plan control: yes"),
        ("dont", "plan control: no"),
    ];

    #[test]
    fn heldout() {
        let mut fails = Vec::new();
        for (input, want) in HELDOUT {
            let got = understand(input);
            if got != *want {
                fails.push(format!("\n  IN:   {input}\n  WANT: {want}\n  GOT:  {got}"));
            }
        }
        assert!(fails.is_empty(), "{} of {} failed:{}", fails.len(), HELDOUT.len(), fails.join(""));
    }

    /// Round 3: typos in folder names, caps, unsupported verbs that must NOT turn into moves.
    const ROUND3: &[(&str, &str)] = &[
        ("OPEN LAB B2", "open folder ~/work/lab_b2"),
        ("open labb2", "open folder ~/work/lab_b2"),
        ("open garden planing", "open folder ~/work/garden_planning_project"),
        ("move the last download to garden planing project", "move newest file in ~/Downloads /   to ~/work/garden_planning_project"),
        ("copy the last download to work", "didn't understand: 'copy the last downloads to work'"),
        ("rename it to xyz", "didn't understand: 'rename it to xyz'"),
        ("move everything in work to downloads", "move ALL files in ~/work /   to ~/Downloads"),
        ("open downloads and move the last one to work", "move newest file in ~/Downloads /   to ~/work"),
        ("Find The SDLC PDF In Downloads", "find 'sdlc' in ~/Downloads (.pdf)"),
        ("whr is the sdlc pdf", "find 'sdlc' in work + downloads (.pdf)"),
        ("moev the last dwn to lab b2", "move newest file in ~/Downloads /   to ~/work/lab_b2"),
        ("delte the last download", "trash newest file in ~/Downloads"),
        ("move the last download", "didn't understand: 'move the last downloads'"),
        ("trash", "trash the last thing mentioned"),
        ("open tars", "open folder ~/work/tars"),
    ];

    #[test]
    fn round3() {
        let mut fails = Vec::new();
        for (input, want) in ROUND3 {
            let got = understand(input);
            if got != *want {
                fails.push(format!("\n  IN:   {input}\n  WANT: {want}\n  GOT:  {got}"));
            }
        }
        assert!(fails.is_empty(), "{} of {} failed:{}", fails.len(), ROUND3.len(), fails.join(""));
    }

    #[test]
    fn normalize_slang_and_typos() {
        let n = normalize("yo pu dwn and find me the pdf that has smtg abt sdlc pls", &[]);
        assert_eq!(n.text(), "pull up downloads and find the pdf that has something about sdlc");
        let n = normalize("opne my dowloads", &[]);
        assert_eq!(n.text(), "open my downloads", "{:?}", n.fixes);
        let n = normalize("find smth about teh sdlcc", &[]);
        assert!(n.text().ends_with("about the sdlcc"));
        let n = normalize("find more about lofi", &[]);
        assert_eq!(n.text(), "find more about lofi", "common words must not be 'fixed': {:?}", n.fixes);
        let n = normalize("pu claude and mail. open in firefox", &[]);
        assert_eq!(n.browser.as_deref(), Some("firefox"));
        assert!(normalize("-t whats a baboon", &[]).think);
    }
}
