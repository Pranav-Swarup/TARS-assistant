//! Talking to the TARS core over its socket, and turning replies into coloured text.

use crate::theme::Theme;
use gtk::glib;
use serde::Deserialize;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Deserialize, Default, Debug, Clone)]
pub struct Item {
    pub key: String,
    pub text: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub state: String,
}

#[derive(Deserialize, Default, Debug, Clone)]
pub struct Reply {
    pub ok: bool,
    pub kind: String,
    pub msg: String,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub output: String,
}

impl Reply {
    pub fn note(ok: bool, msg: &str) -> Reply {
        Reply { ok, kind: "text".into(), msg: msg.into(), ..Default::default() }
    }
}

fn socket_path() -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(dir).join("tars.sock")
}

pub fn ask(line: &str) -> Reply {
    let mut s = match UnixStream::connect(socket_path()) {
        Ok(s) => s,
        Err(e) => return Reply::note(false, &format!("can't reach the core: {e} (is tars.socket running?)")),
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(330)));
    if let Err(e) = writeln!(s, "{}", line.replace('\n', " ")) {
        return Reply::note(false, &format!("send failed: {e}"));
    }
    let mut raw = String::new();
    if let Err(e) = s.read_to_string(&mut raw) {
        return Reply::note(false, &format!("no reply: {e}"));
    }
    serde_json::from_str(&raw).unwrap_or_else(|_| Reply::note(false, raw.trim()))
}

pub fn persistent() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("tars/persistent")
}

pub fn assistant_name() -> String {
    std::fs::read_to_string(persistent().join("config.toml"))
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("name").and_then(|v| v.as_str()).map(str::to_lowercase))
        .unwrap_or_else(|| "tars".into())
}

fn esc(s: &str) -> String {
    glib::markup_escape_text(s).to_string()
}

/// Reply → Pango markup, coloured with the current theme.
pub fn markup(r: &Reply, t: &Theme) -> String {
    let mut out = String::new();
    for (i, line) in r.msg.lines().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let colour = if line.starts_with('⚠') { t.warn } else if !r.ok && r.kind == "text" { t.err } else { t.fg };
        let mark = if i == 0 && !r.ok && r.kind == "text" { "✗ " } else { "" };
        out.push_str(&format!("<span foreground='{colour}'>{mark}{}</span>", esc(line)));
    }
    for it in &r.items {
        let (sym, colour) = match (r.kind.as_str(), it.state.as_str()) {
            ("done", "ok") => ("✓", t.ok),
            ("done", "failed") => ("✗", t.err),
            ("done", "skipped") => ("–", t.dim),
            ("done", _) => ("·", t.dim),
            ("plan", "skip") => ("", t.dim),
            _ => ("", t.fg),
        };
        let (s0, s1) = if it.state == "skip" { ("<s>", "</s>") } else { ("", "") };
        out.push_str(&format!(
            "\n  <span foreground='{}'>{:>2}</span> {}{s0}<span foreground='{colour}'>{}</span>{s1}",
            t.accent,
            esc(&it.key),
            if sym.is_empty() { String::new() } else { format!("<span foreground='{colour}'>{sym}</span> ") },
            esc(&it.text)
        ));
        for l in it.note.lines() {
            out.push_str(&format!("\n      <span foreground='{}'>{}</span>", t.dim, esc(l)));
        }
    }
    if r.kind == "plan" {
        out.push_str(&format!("\n  <span foreground='{}'>yes · no · skip &lt;x&gt; · mod &lt;x&gt; &lt;new path&gt;</span>", t.dim));
    }
    if !r.output.is_empty() {
        out.push_str(&format!("\n<span foreground='{}'>{}</span>", t.dim, esc(&r.output)));
    }
    out
}
