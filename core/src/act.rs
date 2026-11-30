//! Turns understood intents (lang.rs) into actions: opens happen right away,
//! anything that changes files becomes a plan you approve.

use crate::lang::{self, Dest, Intent, Places, Sites, Src, Target};
use crate::reply::{Item, Reply};
use crate::{apps, ops, search, tools, State};
use std::path::{Path, PathBuf};

const MAX_BULK: usize = 25;

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

fn engine_url(engine: Option<&str>, q: &str) -> String {
    let q = tools::enc(q);
    match engine.unwrap_or("google") {
        "youtube" => format!("https://www.youtube.com/results?search_query={q}"),
        "spotify" => format!("https://open.spotify.com/search/{}", q.replace('+', "%20")),
        "github" => format!("https://github.com/search?q={q}"),
        "amazon" => format!("https://www.amazon.in/s?k={q}"),
        "wikipedia" => format!("https://en.wikipedia.org/w/index.php?search={q}"),
        _ => format!("https://www.google.com/search?q={q}"),
    }
}

fn ducky(q: &str) -> String {
    format!("https://duckduckgo.com/?q=%21ducky+{}", tools::enc(q))
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| ops::short(p))
}

/// Ask the user to pick: show candidates numbered and remember them for "the 2nd one".
fn ask(st: &mut State, msg: &str, paths: Vec<PathBuf>) -> Reply {
    let items = paths
        .iter()
        .enumerate()
        .map(|(i, p)| Item { key: (i + 1).to_string(), text: ops::short(p), ..Default::default() })
        .collect();
    st.last_results = paths;
    Reply { ok: true, kind: "results".into(), msg: msg.into(), items, ..Default::default() }
}

/// Search one place, or work folder + downloads. Best first.
fn search_places(st: &State, place: &Option<PathBuf>, terms: &[String], ext: Option<&str>, places: &Places) -> Result<Vec<search::Hit>, String> {
    let dirs: Vec<PathBuf> = match place {
        Some(p) => vec![p.clone()],
        None => vec![places.work_root.clone(), places.named("downloads").map(|p| p.path.clone()).unwrap_or_default()],
    };
    let mut all = Vec::new();
    for d in dirs.iter().filter(|d| d.is_dir()) {
        all.extend(search::search_dir(d, terms, ext, &st.cache)?);
    }
    all.sort_by(|a, b| search::score(b).cmp(&search::score(a)));
    all.truncate(10);
    Ok(all)
}

enum Resolved {
    Files(Vec<PathBuf>),
    Stop(Reply),
}

fn resolve_src(st: &mut State, src: &Src, places: &Places, verb: &str) -> Resolved {
    use Resolved::*;
    match src {
        Src::Latest { place, n, ext } => {
            let files: Vec<PathBuf> = search::recent_files(place, ext.as_deref()).into_iter().take(*n).collect();
            if files.is_empty() {
                Stop(Reply::err(format!("Nothing{} in {}.", ext.as_ref().map(|e| format!(" .{e}")).unwrap_or_default(), ops::short(place))))
            } else {
                Files(files)
            }
        }
        Src::All { place, ext } => {
            let files = search::recent_files(place, ext.as_deref());
            if files.is_empty() {
                Stop(Reply::err(format!("No files{} in {}.", ext.as_ref().map(|e| format!(" .{e}")).unwrap_or_default(), ops::short(place))))
            } else if files.len() > MAX_BULK {
                Stop(Reply::err(format!("That's {} files; I only do up to {MAX_BULK} at once. Narrow it down (e.g. 'all the pdfs').", files.len())))
            } else {
                Files(files)
            }
        }
        Src::Result(n) => match st.last_results.get(n.wrapping_sub(1)) {
            Some(p) => Files(vec![p.clone()]),
            None => Stop(Reply::err(format!("There's no #{n} (last list had {}).", st.last_results.len()))),
        },
        Src::It => match (&st.last_mentioned, st.last_results.len()) {
            (Some(p), _) => Files(vec![p.clone()]),
            (None, 1) => Files(vec![st.last_results[0].clone()]),
            _ => Stop(Reply::err(format!("Which file should I {verb}? Find it first or name it."))),
        },
        Src::Path(s) => match tools::expand(s).and_then(|p| p.canonicalize().ok()) {
            Some(p) => Files(vec![p]),
            None => Stop(Reply::err(format!("Can't find {s}."))),
        },
        Src::Search { place, terms, ext } => {
            let hits = match search_places(st, place, terms, ext.as_deref(), places) {
                Ok(h) => h,
                Err(e) => return Stop(Reply::err(e)),
            };
            let clear = match hits.as_slice() {
                [] => return Stop(Reply::err(format!("Found nothing matching '{}'.", terms.join(" ")))),
                [one] => Some(one.path.clone()),
                [a, b, ..] if search::score(a) >= 2 * search::score(b).max(1) => Some(a.path.clone()),
                _ => None,
            };
            match clear {
                Some(p) => Files(vec![p]),
                None => Stop(ask(
                    st,
                    &format!("A few files match '{}'. Which one? (e.g. '{verb} the 2nd one …')", terms.join(" ")),
                    hits.into_iter().map(|h| h.path).collect(),
                )),
            }
        }
    }
}

/// mkdir steps for `p` and any missing parents, top-down (each is its own undoable step).
fn mkdir_steps(p: &Path) -> Vec<String> {
    let mut missing = Vec::new();
    let mut cur = p.to_path_buf();
    while !cur.exists() {
        missing.push(cur.clone());
        match cur.parent() {
            Some(x) => cur = x.to_path_buf(),
            None => break,
        }
    }
    missing.reverse();
    missing.iter().map(|m| format!("mkdir {}", m.display())).collect()
}

/// Folder to put things in, plus the steps that create it (if new).
fn resolve_dest(st: &mut State, dest: &Dest, first_file: Option<&Path>) -> Result<(PathBuf, Vec<String>), Reply> {
    match dest {
        Dest::Folder(p) if p.is_dir() => Ok((p.clone(), vec![])),
        Dest::Folder(p) if p.exists() => Err(Reply::err(format!("{} is a file, not a folder.", ops::short(p)))),
        Dest::Folder(p) => Err(Reply::err(format!(
            "{} doesn't exist. To make it: '… to a new folder {}'.",
            ops::short(p),
            ops::short(p)
        ))),
        Dest::NewFolder { parent, name } => {
            let name = if name.trim().is_empty() {
                match first_file {
                    Some(f) => f
                        .file_stem()
                        .map(|s| s.to_string_lossy().trim_end_matches(".tar").to_string())
                        .unwrap_or_else(|| "new folder".into()),
                    None => return Err(Reply::err("What should the new folder be called?")),
                }
            } else {
                name.trim().to_string()
            };
            let p = parent.join(&name);
            let steps = mkdir_steps(&p);
            Ok((p, steps))
        }
        Dest::Ambiguous(c) => Err(ask(st, "Which folder did you mean? (answer like 'move it to <exact name>')", c.clone())),
        Dest::Unknown(n) => Err(Reply::err(format!(
            "No folder called '{n}' in your work folder. To make it: '… to a new folder called {n}'."
        ))),
    }
}

fn plan(st: &mut State, texts: Vec<String>) -> Reply {
    let refs: Vec<&str> = texts.iter().map(String::as_str).collect();
    crate::propose(st, &refs)
}

fn is_archive(p: &Path) -> bool {
    let n = p.to_string_lossy().to_lowercase();
    [".zip", ".tar", ".tar.gz", ".tgz", ".tar.xz", ".tar.bz2"].iter().any(|e| n.ends_with(e))
}

pub fn handle_text(st: &mut State, text: &str) -> Reply {
    let places = Places::load(&home(), &st.persistent, &crate::work_dir(st));
    let mut sites = Sites::load(&st.persistent);
    let app_lookup = |q: &str| -> Option<String> {
        apps::search(q).into_iter().next().filter(|(s, _)| *s >= 80).map(|(_, a)| a.id)
    };
    let mut vocab = places.vocab();
    vocab.extend(sites.0.keys().filter(|k| k.chars().count() >= 4).cloned());
    let n = lang::normalize_named(text, &vocab, &st.cfg.name);
    let intent = lang::parse(&n, &lang::Ctx { places: &places, sites: &sites, app: Some(&app_lookup) });
    eprintln!("tars: understood {:?}", lang::explain(&intent));

    match intent {
        Intent::Control(t) => match t.as_str() {
            "yes" => crate::dispatch(st, "approve"),
            "no" => crate::dispatch(st, "cancel"),
            t if t.starts_with("undo") && t != "undo skip" => crate::dispatch(st, "undo"),
            t => crate::dispatch(st, t),
        },

        Intent::SetSite { name, url } => {
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return Reply::err("The address should start with https://");
            }
            sites.0.insert(name.clone(), url.clone());
            match sites.save(&st.persistent) {
                Ok(()) => Reply::text(format!("Saved: {name} → {url}")),
                Err(e) => Reply::err(format!("Couldn't save sites.toml: {e}")),
            }
        }

        Intent::System(sys) => {
            use crate::system::{self, Power};
            match sys {
                lang::Sys::Screenshot => {
                    let dir = places.named("screenshots").map(|p| p.path.clone()).unwrap_or_else(|| home().join("Pictures/Screenshots"));
                    Reply::from_result(system::screenshot(&dir))
                }
                lang::Sys::Mute(on) => Reply::from_result(system::mute(on)),
                lang::Sys::Kbd(k) => Reply::from_result(system::keyboard(k)),
                lang::Sys::Vpn(on) => Reply::from_result(system::vpn(on, &st.cfg.vpn)),
                lang::Sys::Power(Power::Sleep) => Reply::from_result(system::power(Power::Sleep)),
                lang::Sys::Power(p) => {
                    st.power_pending = Some(p);
                    Reply::text(format!("Type 'sure' to {} now. Anything else cancels.", p.verb()))
                }
            }
        }

        Intent::Think(q) => Reply::err(format!(
            "The model isn't set up yet (that's a later step). Without -t I'd search the web for '{q}'."
        )),

        Intent::WebSearch { query, engine, browser } => {
            if query.trim().is_empty() {
                return Reply::err("Search for what?");
            }
            Reply::from_result(tools::open_urls(&[engine_url(engine.as_deref(), &query)], browser.as_deref()))
        }

        Intent::Find { place, ext, terms } => {
            let hits: Vec<PathBuf> = if terms.is_empty() {
                let dirs = match &place {
                    Some(p) => vec![p.clone()],
                    None => vec![places.named("downloads").map(|p| p.path.clone()).unwrap_or_default()],
                };
                dirs.iter().flat_map(|d| search::recent_files(d, ext.as_deref())).take(10).collect()
            } else {
                match search_places(st, &place, &terms, ext.as_deref(), &places) {
                    Ok(h) => h.into_iter().map(|h| h.path).collect(),
                    Err(e) => return Reply::err(e),
                }
            };
            if hits.is_empty() {
                st.last_results.clear();
                return Reply::err(format!(
                    "Nothing{}{} {}.",
                    if terms.is_empty() { String::new() } else { format!(" matching '{}'", terms.join(" ")) },
                    ext.as_ref().map(|e| format!(" (only .{e} files)")).unwrap_or_default(),
                    place.as_ref().map(|p| format!("in {}", ops::short(p))).unwrap_or_else(|| "in your work folder or downloads".into())
                ));
            }
            if hits.len() == 1 {
                st.last_mentioned = Some(hits[0].clone());
            }
            let msg = if terms.is_empty() { "Newest:".to_string() } else { format!("'{}':", terms.join(" ")) };
            ask(st, &msg, hits)
        }

        Intent::Open { targets, browser } => {
            // resolve everything first; if anything is unclear, ask and open nothing
            let mut urls: Vec<String> = Vec::new();
            let mut files: Vec<PathBuf> = Vec::new();
            let mut app_ids: Vec<String> = Vec::new();
            for t in targets {
                match t {
                    Target::Site(_, u) => urls.push(u),
                    Target::Ducky(q) => urls.push(ducky(&q)),
                    Target::App(id) => app_ids.push(id),
                    Target::Folder(p) => files.push(p),
                    Target::Path(s) => match tools::expand(&s) {
                        Some(p) => files.push(p),
                        None => return Reply::err(format!("Use a full path or ~/…: {s}")),
                    },
                    Target::Result(n) => match st.last_results.get(n.wrapping_sub(1)) {
                        Some(p) => files.push(p.clone()),
                        None => return Reply::err(format!("There's no #{n} (last list had {}).", st.last_results.len())),
                    },
                    Target::Latest { place, ext } => match search::recent_files(&place, ext.as_deref()).into_iter().next() {
                        Some(p) => files.push(p),
                        None => return Reply::err(format!("Nothing in {}.", ops::short(&place))),
                    },
                    Target::Search { place, terms, ext } => {
                        match resolve_src(st, &Src::Search { place, terms, ext }, &places, "open") {
                            Resolved::Files(f) => files.extend(f),
                            Resolved::Stop(r) => return r,
                        }
                    }
                    Target::Ambiguous(c) => return ask(st, "Which one? (e.g. 'open 2')", c),
                }
            }
            let mut done = Vec::new();
            if !urls.is_empty() {
                match tools::open_urls(&urls, browser.as_deref()) {
                    Ok(m) => done.push(m),
                    Err(e) => return Reply::err(e),
                }
            }
            for id in &app_ids {
                match tools::launch(&["gtk-launch", id]) {
                    Ok(()) => done.push(format!("launched {id}")),
                    Err(e) => return Reply::err(e),
                }
            }
            for f in &files {
                match tools::open(&f.to_string_lossy()) {
                    Ok(_) => done.push(format!("opened {}", ops::short(f))),
                    Err(e) => return Reply::err(e),
                }
            }
            if let Some(f) = files.iter().rev().find(|f| f.is_file()) {
                st.last_mentioned = Some(f.clone());
            }
            Reply::text(done.join("\n"))
        }

        Intent::Move { src, dest, extract } => {
            let files = match resolve_src(st, &src, &places, "move") {
                Resolved::Files(f) => f,
                Resolved::Stop(r) => return r,
            };
            let (dir, mkdir) = match resolve_dest(st, &dest, files.first().map(|p| p.as_path())) {
                Ok(x) => x,
                Err(r) => return r,
            };
            let mut texts: Vec<String> = mkdir;
            for f in &files {
                texts.push(format!("move {} to {}", f.display(), dir.display()));
            }
            if extract {
                let archives: Vec<&PathBuf> = files.iter().filter(|f| is_archive(f)).collect();
                if archives.is_empty() {
                    return Reply::err(format!("You said unzip, but {} isn't a zip/tar.", name_of(&files[0])));
                }
                let mut unpack = 0;
                for a in &archives {
                    match ops::check_archive(a, &dir) {
                        Ok(n) => unpack += n,
                        Err(e) => return Reply::err(e),
                    }
                }
                for a in archives {
                    texts.push(format!("extract {} into {}", dir.join(a.file_name().unwrap()).display(), dir.display()));
                }
                let mut r = plan(st, texts);
                if r.ok && unpack >= 500_000_000 && !r.msg.contains("unpacks to") {
                    r.msg = format!("⚠ Big: unpacks to {}. Sure?\n{}", ops::human(unpack), r.msg);
                }
                return r;
            }
            plan(st, texts)
        }

        Intent::Extract { src, dest } => {
            let files = match resolve_src(st, &src, &places, "unzip") {
                Resolved::Files(f) => f,
                Resolved::Stop(r) => return r,
            };
            let (dir, mkdir) = match &dest {
                None => (files[0].parent().map(Path::to_path_buf).unwrap_or_else(home), vec![]),
                Some(d) => match resolve_dest(st, d, files.first().map(|p| p.as_path())) {
                    Ok(x) => x,
                    Err(r) => return r,
                },
            };
            let mut texts: Vec<String> = mkdir;
            for f in &files {
                if let Err(e) = ops::check_archive(f, &dir) {
                    return Reply::err(e);
                }
                texts.push(format!("extract {} into {}", f.display(), dir.display()));
            }
            plan(st, texts)
        }

        Intent::Trash { src } => {
            let files = match resolve_src(st, &src, &places, "trash") {
                Resolved::Files(f) => f,
                Resolved::Stop(r) => return r,
            };
            plan(st, files.iter().map(|f| format!("trash {}", f.display())).collect())
        }

        Intent::NewFolder(dest) => match dest {
            Dest::Folder(p) => Reply::err(format!("{} already exists.", ops::short(&p))),
            d => match resolve_dest(st, &d, None) {
                Ok((p, steps)) if steps.is_empty() => Reply::err(format!("{} already exists.", ops::short(&p))),
                Ok((_, steps)) => plan(st, steps),
                Err(r) => r,
            },
        },

        Intent::Unknown(_) => {
            const HUH: &[&str] = &[
                "huh, wym?",
                "wdym gng",
                "what did you mean?",
                "sorry, didn't get that.",
                "i don't get what u meant.",
                "say that another way?",
                "lost me there.",
            ];
            let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() as usize).unwrap_or(0);
            Reply::err(HUH[n % HUH.len()])
        }
    }
}
