mod act;
mod apps;
mod lang;
mod config;
mod ops;
mod plan;
mod reply;
mod search;
mod shell;
mod system;
mod tools;

use config::{Config, Paths};
use plan::Plan;
use reply::{Item, Reply};
use std::env;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::io::FromRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SD_LISTEN_FDS_START: i32 = 3;

struct State {
    cfg: Config,
    config_error: Option<String>,
    started: u64,
    cache: PathBuf,
    last_results: Vec<PathBuf>,
    plan: Option<Plan>,
    undo_log: PathBuf,
    persistent: PathBuf,
    last_mentioned: Option<PathBuf>,
    /// shutdown/restart waiting for the word "sure"
    power_pending: Option<system::Power>,
}

/// What survives TARS idling out: the last numbered list and the last thing acted on.
#[derive(serde::Serialize, serde::Deserialize, Default)]
struct Session {
    last_results: Vec<PathBuf>,
    last_mentioned: Option<PathBuf>,
}

/// Protected folders from config, as real paths.
fn protected_paths(st: &State) -> Vec<PathBuf> {
    st.cfg
        .protected
        .iter()
        .filter_map(|p| tools::expand(p))
        .map(|p| p.canonicalize().unwrap_or(p))
        .collect()
}

/// The configured work folder (config.toml `work_dir`).
fn work_dir(st: &State) -> PathBuf {
    tools::expand(&st.cfg.work_dir).unwrap_or_else(|| {
        PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(st.cfg.work_dir.trim_start_matches("./"))
    })
}

fn session_file(st: &State) -> PathBuf {
    st.persistent.join("session.json")
}

fn load_session(st: &mut State) {
    if let Ok(text) = std::fs::read_to_string(session_file(st)) {
        if let Ok(s) = serde_json::from_str::<Session>(&text) {
            st.last_results = s.last_results.into_iter().filter(|p| p.exists()).collect();
            st.last_mentioned = s.last_mentioned.filter(|p| p.exists());
        }
    }
}

fn save_session(st: &State) {
    let s = Session { last_results: st.last_results.clone(), last_mentioned: st.last_mentioned.clone() };
    if let Ok(json) = serde_json::to_string(&s) {
        let _ = std::fs::write(session_file(st), json);
    }
}

fn socket_path() -> PathBuf {
    let dir = env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(dir).join("tars.sock")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

fn listener() -> std::io::Result<(UnixListener, bool)> {
    let for_us = env::var("LISTEN_PID").ok().and_then(|p| p.parse::<u32>().ok())
        == Some(std::process::id());
    let one_fd = env::var("LISTEN_FDS").ok().as_deref() == Some("1");
    if for_us && one_fd {
        // SAFETY: systemd passed exactly one listening socket at fd 3.
        return Ok((unsafe { UnixListener::from_raw_fd(SD_LISTEN_FDS_START) }, true));
    }
    let p = socket_path();
    if UnixStream::connect(&p).is_ok() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("a tars daemon is already listening on {}", p.display()),
        ));
    }
    let _ = std::fs::remove_file(&p);
    Ok((UnixListener::bind(&p)?, false))
}

// ---------- plans ----------

fn plan_view(p: &Plan, msg: String) -> Reply {
    Reply {
        ok: true,
        kind: "plan".into(),
        msg,
        items: p
            .steps
            .iter()
            .enumerate()
            .map(|(i, s)| Item {
                key: plan::key(i),
                text: s.op.describe(),
                state: if s.skipped { "skip".into() } else { String::new() },
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

fn propose(st: &mut State, texts: &[&str]) -> Reply {
    let prot = protected_paths(st);
    match Plan::build(now_ms(), texts, &st.last_results, &prot) {
        Ok(p) => {
            let replaced = st.plan.is_some();
            let n = p.steps.len();
            let mut msg = if n == 1 { "Confirm:".to_string() } else { format!("Plan ({n} steps):") };
            if replaced {
                msg.push_str("  (previous plan dropped)");
            }
            if let Some(w) = p.warning() {
                msg = format!("{w}\n{msg}");
            }
            let r = plan_view(&p, msg);
            st.plan = Some(p);
            r
        }
        Err(e) => Reply::err(e),
    }
}

fn approve(st: &mut State) -> Reply {
    let Some(p) = st.plan.take() else { return Reply::err("nothing to approve") };
    if p.steps.iter().all(|s| s.skipped) {
        return Reply::err("every step is skipped; nothing to do");
    }
    let mut items = Vec::new();
    let mut failed = false;
    for (i, s) in p.steps.iter().enumerate() {
        let mut it = Item { key: plan::key(i), text: s.op.describe(), ..Default::default() };
        if s.skipped {
            it.state = "skipped".into();
        } else if failed {
            it.state = "not run".into();
        } else {
            match ops::execute(&s.op, &st.undo_log, p.id) {
                Ok(note) => {
                    it.state = "ok".into();
                    it.note = note;
                    match &s.op {
                        ops::Op::Move { to, .. } => st.last_mentioned = Some(to.clone()),
                        ops::Op::Extract { dir, .. } => st.last_mentioned = Some(dir.clone()),
                        _ => {}
                    }
                }
                Err(e) => {
                    it.state = "failed".into();
                    it.note = e;
                    failed = true;
                }
            }
        }
        items.push(it);
    }
    let msg = if failed {
        "Stopped at a failed step. `undo` reverses the steps that ran.".to_string()
    } else {
        "Done.".to_string()
    };
    Reply { ok: !failed, kind: "done".into(), msg, items, ..Default::default() }
}

fn edit_plan(st: &mut State, verb: &str, arg: &str) -> Reply {
    let last = st.last_results.clone();
    let prot = protected_paths(st);
    let Some(p) = st.plan.as_mut() else { return Reply::err("no plan to change") };
    let (k, rest) = arg.split_once(' ').map(|(k, r)| (k, r.trim())).unwrap_or((arg, ""));
    let Some(i) = plan::index(k) else { return Reply::err(format!("{verb}: which step? (a, b, c...)")) };
    if i >= p.steps.len() {
        return Reply::err(format!("no step '{}'", plan::key(i)));
    }
    let result = match verb {
        "skip" => p.toggle_skip(i).map(|_| ()),
        _ => p.modify(i, rest, &last, &prot),
    };
    match result {
        Ok(()) => plan_view(p, "Updated plan:".into()),
        Err(e) => Reply::err(e),
    }
}

// ---------- dispatch ----------

fn find_reply(st: &mut State, arg: &str) -> Reply {
    match search::find(arg, &st.cache) {
        Ok((dir, terms, hits)) => {
            st.last_results = hits.iter().map(|h| h.path.clone()).collect();
            let items = hits
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    let rel = h.path.strip_prefix(&dir).unwrap_or(&h.path);
                    let mut tags = Vec::new();
                    if h.count > 0 {
                        tags.push(format!("{} hit{}", h.count, if h.count == 1 { "" } else { "s" }));
                    }
                    if h.name_match {
                        tags.push("name".to_string());
                    }
                    Item { key: (i + 1).to_string(), text: rel.display().to_string(), note: tags.join(", "), ..Default::default() }
                })
                .collect::<Vec<_>>();
            let msg = if items.is_empty() {
                format!("Nothing for '{terms}' in {}", ops::short(&dir))
            } else {
                format!("'{terms}' in {}:", ops::short(&dir))
            };
            Reply { ok: true, kind: "results".into(), msg, items, ..Default::default() }
        }
        Err(e) => {
            st.last_results.clear();
            Reply::err(e)
        }
    }
}

fn parse_reply(st: &State, text: &str) -> Reply {
    let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
    let places = lang::Places::load(&home, &st.persistent, &work_dir(st));
    let sites = lang::Sites::load(&st.persistent);
    let app_lookup = |q: &str| -> Option<String> {
        apps::search(q).into_iter().next().filter(|(s, _)| *s >= 80).map(|(_, a)| a.name)
    };
    let mut vocab = places.vocab();
    vocab.extend(sites.0.keys().filter(|k| k.chars().count() >= 4).cloned());
    let n = lang::normalize_named(text, &vocab, &st.cfg.name);
    let intent = lang::parse(&n, &lang::Ctx { places: &places, sites: &sites, app: Some(&app_lookup) });
    let mut items = vec![Item { key: "heard".into(), text: n.text(), ..Default::default() }];
    if !n.fixes.is_empty() {
        let f = n.fixes.iter().map(|(a, b)| format!("{a}→{b}")).collect::<Vec<_>>().join(", ");
        items.push(Item { key: "fixed".into(), text: f, ..Default::default() });
    }
    for line in lang::explain(&intent) {
        items.push(Item { key: "→".into(), text: line, ..Default::default() });
    }
    let ok = !matches!(intent, lang::Intent::Unknown(_));
    Reply { ok, kind: "results".into(), msg: "Understood as (nothing was done):".into(), items, ..Default::default() }
}

fn dispatch(st: &mut State, cmd: &str) -> Reply {
    // shutdown/restart only on the exact word "sure"; anything else cancels it
    if let Some(p) = st.power_pending.take() {
        if cmd.trim().eq_ignore_ascii_case("sure") {
            return Reply::from_result(system::power(p));
        }
        if ["no", "n", "cancel", "nah", "nvm", "stop"].contains(&cmd.trim().to_lowercase().as_str()) {
            return Reply::text(format!("OK, not going to {}.", p.verb()));
        }
        let mut r = dispatch_inner(st, cmd);
        r.msg = format!("(Didn't {}.) {}", p.verb(), r.msg);
        return r;
    }
    dispatch_inner(st, cmd)
}

fn dispatch_inner(st: &mut State, cmd: &str) -> Reply {
    // your own commands (settings → custom commands) run exactly as written
    if let Some(script) = st.cfg.commands.iter().find(|(k, _)| k.trim().eq_ignore_ascii_case(cmd.trim())).map(|(_, v)| v.clone()) {
        return match shell::run_for(&script, 300) {
            Ok((0, out)) => Reply { output: out, ..Reply::text(format!("ran {}", cmd.trim())) },
            Ok((code, out)) => Reply { output: out, ..Reply::err(format!("{} exited with {code}", cmd.trim())) },
            Err(e) => Reply::err(e),
        };
    }
    if cmd == "config-get" {
        return match serde_json::to_string(&st.cfg) {
            Ok(j) => Reply { kind: "config".into(), output: j, ..Reply::text("config") },
            Err(e) => Reply::err(e.to_string()),
        };
    }
    if let Some(json) = cmd.strip_prefix("config-set ") {
        return config_set(st, json);
    }
    let (verb, arg) = cmd.split_once(' ').map(|(v, a)| (v, a.trim())).unwrap_or((cmd, ""));
    match verb {
        "ping" => Reply::text("pong"),
        "toggle" => Reply::text("toggle"),
        "status" => Reply::text(format!(
            "name={} pid={} uptime={}s idle={}s config={} plan={}",
            st.cfg.name,
            std::process::id(),
            now() - st.started,
            st.cfg.idle_timeout_secs,
            if st.config_error.is_some() { "ERROR(using defaults)" } else { "ok" },
            if st.plan.is_some() { "pending" } else { "none" }
        )),
        "open" | "find" | "move" | "mv" | "mkdir" | "trash" if !low_level(arg) => act::handle_text(st, cmd),
        "open" => match arg.trim_start_matches('#').parse::<usize>() {
            Ok(n) => match st.last_results.get(n.wrapping_sub(1)) {
                Some(p) => Reply::from_result(tools::open(&p.to_string_lossy())),
                None => Reply::err(format!("no result #{n} (last search had {})", st.last_results.len())),
            },
            Err(_) => Reply::from_result(tools::open(arg)),
        },
        "app" => Reply::from_result(apps::launch(arg)),
        "apps" => Reply::from_result(apps::list(arg)),
        "find" => find_reply(st, arg),
        "parse" => parse_reply(st, arg),

        // actions -> plans
        "move" | "mv" | "mkdir" | "trash" => propose(st, &[cmd]),
        "do" => {
            let texts: Vec<&str> = arg.split(" then ").collect();
            propose(st, &texts)
        }
        "run" if arg.is_empty() => Reply::err("run: usage: run <command>"),
        "run" => match shell::classify_with(arg, &st.cfg.forbidden, &protected_paths(st)) {
            shell::Tier::Block(why) => Reply::err(format!("blocked: {why}")),
            shell::Tier::Ask => propose(st, &[cmd]),
            shell::Tier::Auto => match shell::run(arg) {
                Ok((0, out)) => Reply { output: out, ..Reply::text(format!("ran `{arg}`")) },
                Ok((code, out)) => Reply { output: out, ..Reply::err(format!("`{arg}` exited with {code}")) },
                Err(e) => Reply::err(e),
            },
        },

        // plan control
        "plan" => match &st.plan {
            Some(p) => plan_view(p, "Current plan:".into()),
            None => Reply::text("no plan pending"),
        },
        "approve" | "yes" | "y" => approve(st),
        "cancel" | "no" | "n" | "deny" => match st.plan.take() {
            Some(_) => Reply::text("Cancelled."),
            None => Reply::err("no plan to cancel"),
        },
        "skip" | "mod" => edit_plan(st, verb, arg),

        // undo
        "undo" if arg == "skip" => match ops::drop_last(&st.undo_log) {
            Ok(d) => Reply::text(format!("Discarded (not reversed): {d}")),
            Err(e) => Reply::err(e),
        },
        "undo" => match ops::undo(&st.undo_log) {
            Ok(done) => Reply {
                items: done.iter().enumerate().map(|(i, d)| Item { key: (i + 1).to_string(), text: d.clone(), ..Default::default() }).collect(),
                kind: "results".into(),
                ..Reply::text("Undid:")
            },
            Err(e) if e == "nothing to undo" => Reply::err(e),
            Err(e) => Reply::err(format!("{e}\n  (`undo skip` discards this entry)")),
        },

        "" => Reply::err("empty request"),
        _ => act::handle_text(st, cmd),
    }
}

/// Save settings from the window. Renaming also gives you a terminal command with the new name.
fn config_set(st: &mut State, json: &str) -> Reply {
    let new: Config = match serde_json::from_str(json) {
        Ok(c) => c,
        Err(e) => return Reply::err(format!("bad settings: {e}")),
    };
    let paths = Paths::resolve();
    if let Err(e) = config::save(&paths, &new) {
        return Reply::err(e);
    }
    let mut note = String::new();
    let old_cmd = st.cfg.name.to_lowercase();
    let new_cmd = new.name.to_lowercase();
    if old_cmd != new_cmd {
        note = rename_command(&old_cmd, &new_cmd);
    }
    st.cfg = new;
    Reply::text(format!("Saved.{note}"))
}

/// ~/.local/bin/<name> → tars, so the terminal command follows the assistant's name.
fn rename_command(old: &str, new: &str) -> String {
    let bin = PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(".local/bin");
    let ok_name = |n: &str| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    // remove the old alias if it's ours
    if old != "tars" && ok_name(old) {
        let p = bin.join(old);
        if std::fs::read_link(&p).map(|t| t.ends_with("tars")).unwrap_or(false) {
            let _ = std::fs::remove_file(&p);
        }
    }
    if new == "tars" {
        return String::new();
    }
    if !ok_name(new) {
        return format!(" (no terminal command: '{new}' has spaces or symbols; keep using `tars`)");
    }
    let target = bin.join(new);
    let taken = std::process::Command::new("sh").args(["-c", &format!("command -v {new}")]).output().map(|o| o.status.success()).unwrap_or(false);
    if target.exists() || taken {
        return format!(" (`{new}` is already a command on this system, so the terminal command stays `tars`)");
    }
    match std::os::unix::fs::symlink(bin.join("tars"), &target) {
        Ok(()) => format!(" Terminal command is now `{new}` (and `tars` still works)."),
        Err(e) => format!(" (couldn't create `{new}` command: {e})"),
    }
}

/// Exact CLI form (starts with a path, URL or result number) vs. natural language.
fn low_level(arg: &str) -> bool {
    let first = arg.split_whitespace().next().unwrap_or("");
    first.starts_with('/') || first.starts_with('~') || first.starts_with('#')
        || first.parse::<usize>().is_ok() || first.starts_with("http://") || first.starts_with("https://")
}

fn handle(s: UnixStream, st: &mut State) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut line = String::new();
    if BufReader::new(&s).read_line(&mut line)? == 0 {
        return Ok(()); // connected and closed without sending: liveness probe
    }
    let cmd = line.trim();
    // pick up edits from the settings screen (or by hand) without restarting
    match config::load(&Paths::resolve()) {
        Ok(c) => {
            st.cfg = c;
            st.config_error = None;
        }
        Err(e) => st.config_error = Some(e),
    }
    let reply = dispatch(st, cmd);
    save_session(st);
    eprintln!("tars: '{cmd}' -> ok={} kind={} msg={:?}", reply.ok, reply.kind, reply.msg);
    let json = serde_json::to_string(&reply).unwrap_or_else(|_| r#"{"ok":false,"kind":"text","msg":"serialize error"}"#.into());
    (&s).write_all(json.as_bytes())?;
    (&s).write_all(b"\n")?;
    Ok(())
}

fn daemon() -> std::io::Result<()> {
    let paths = Paths::resolve();
    paths.ensure()?;
    let (cfg, config_error) = match config::load(&paths) {
        Ok(c) => (c, None),
        Err(e) => {
            eprintln!("tars: CONFIG ERROR, using defaults: {e}");
            let mut c = Config::default();
            config::apply_env(&mut c);
            (c, Some(e))
        }
    };

    let (l, activated) = listener()?;
    let mut st = State {
        cfg,
        config_error,
        started: now(),
        cache: paths.cache.clone(),
        last_results: Vec::new(),
        plan: None,
        undo_log: paths.data.join("undo.jsonl"),
        persistent: paths.data.clone(),
        last_mentioned: None,
        power_pending: None,
    };
    load_session(&mut st);
    let idle = st.cfg.idle_timeout_secs;
    let last = Arc::new(AtomicU64::new(st.started));
    eprintln!(
        "tars: up name={} pid={} socket_activated={} idle_timeout={}s",
        st.cfg.name, std::process::id(), activated, idle
    );

    {
        let last = last.clone();
        thread::spawn(move || loop {
            thread::sleep(Duration::from_secs(1));
            if now().saturating_sub(last.load(Ordering::Relaxed)) >= idle {
                eprintln!("tars: idle {idle}s, exiting");
                if !activated {
                    let _ = std::fs::remove_file(socket_path());
                }
                std::process::exit(0);
            }
        });
    }

    for conn in l.incoming() {
        match conn {
            Ok(s) => {
                last.store(now(), Ordering::Relaxed);
                if let Err(e) = handle(s, &mut st) {
                    eprintln!("tars: client error: {e}");
                }
                last.store(now(), Ordering::Relaxed);
            }
            Err(e) => eprintln!("tars: accept error: {e}"),
        }
    }
    Ok(())
}

/// Runs locally, no daemon needed: shows paths and the resolved config, or the error.
fn show_config() -> i32 {
    let paths = Paths::resolve();
    if let Err(e) = paths.ensure() {
        eprintln!("tars: cannot create folders: {e}");
        return 1;
    }
    println!("config: {}", paths.config_file.display());
    println!("data:   {}", paths.data.display());
    println!("cache:  {}", paths.cache.display());
    match config::load(&paths) {
        Ok(c) => {
            println!("---\n{}", toml::to_string(&c).unwrap_or_default().trim_end());
            0
        }
        Err(e) => {
            eprintln!("CONFIG ERROR: {e}");
            1
        }
    }
}

fn client(cmd: &str, raw_json: bool) -> i32 {
    let p = socket_path();
    let mut s = match UnixStream::connect(&p) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("tars: cannot reach daemon at {}: {e}", p.display());
            eprintln!("      check: systemctl --user status tars.socket");
            return 1;
        }
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(60)));
    if let Err(e) = writeln!(s, "{cmd}") {
        eprintln!("tars: send failed: {e}");
        return 1;
    }
    let mut raw = String::new();
    if let Err(e) = s.read_to_string(&mut raw) {
        eprintln!("tars: no reply: {e}");
        return 1;
    }
    if raw.trim().is_empty() {
        eprintln!("tars: daemon closed connection with no reply");
        return 1;
    }
    if raw_json {
        println!("{}", raw.trim_end());
    }
    match serde_json::from_str::<Reply>(&raw) {
        Ok(r) => {
            if !raw_json {
                println!("{}", reply::render(&r));
            }
            if r.ok { 0 } else { 1 }
        }
        Err(_) => {
            if !raw_json {
                println!("{}", raw.trim_end());
            }
            1
        }
    }
}

fn main() {
    let mut args: Vec<String> = env::args().skip(1).collect();
    // zsh passes "# comment" through as arguments; a lone "#" starts a comment ("#2" still means result 2)
    if let Some(i) = args.iter().position(|a| a == "#") {
        args.truncate(i);
    }
    let raw_json = args.first().map(String::as_str) == Some("--json");
    if raw_json {
        args.remove(0);
    }
    let code = match args.first().map(String::as_str) {
        None => { eprintln!("usage: tars daemon | tars config | tars [--json] <command>"); 2 }
        Some("daemon") => match daemon() {
            Ok(()) => 0,
            Err(e) => { eprintln!("tars: daemon failed: {e}"); 1 }
        },
        Some("config") => show_config(),
        Some(_) => client(&args.join(" "), raw_json),
    };
    std::process::exit(code);
}
