//! Structured replies (JSON over the socket). The CLI renders them; the UI will too.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Default, Debug)]
pub struct Item {
    pub key: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// plan: "" | "skip";  done: "ok" | "failed" | "skipped" | "not run"
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub state: String,
}

#[derive(Serialize, Deserialize, Default, Debug)]
pub struct Reply {
    pub ok: bool,
    /// "text" | "results" | "plan" | "done"
    pub kind: String,
    pub msg: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Item>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
}

impl Reply {
    pub fn text(msg: impl Into<String>) -> Self {
        Reply { ok: true, kind: "text".into(), msg: msg.into(), ..Default::default() }
    }
    pub fn err(msg: impl Into<String>) -> Self {
        Reply { ok: false, kind: "text".into(), msg: msg.into(), ..Default::default() }
    }
    /// Adapter for older tools that return "ok ..." / Err(String).
    pub fn from_result(r: Result<String, String>) -> Self {
        match r {
            Ok(s) => Reply::text(s.strip_prefix("ok ").unwrap_or(&s).to_string()),
            Err(e) => Reply::err(e),
        }
    }
}

pub fn render(r: &Reply) -> String {
    let mut out = String::new();
    if !r.ok && r.kind == "text" {
        out.push_str("✗ ");
    }
    out.push_str(&r.msg);
    match r.kind.as_str() {
        "results" => {
            for it in &r.items {
                out.push_str(&format!("\n  {:>2}  {}", it.key, it.text));
                if !it.note.is_empty() {
                    out.push_str(&format!("   ({})", it.note));
                }
            }
        }
        "plan" => {
            for it in &r.items {
                if it.state == "skip" {
                    out.push_str(&format!("\n  {}  (skip) {}", it.key, it.text));
                } else {
                    out.push_str(&format!("\n  {}  {}", it.key, it.text));
                }
            }
            out.push_str("\n  approve · cancel · skip <x> · mod <x> <new path>");
        }
        "done" => {
            for it in &r.items {
                let mark = match it.state.as_str() {
                    "ok" => "✓",
                    "failed" => "✗",
                    "skipped" => "–",
                    _ => "·",
                };
                out.push_str(&format!("\n  {} {}  {}", it.key, mark, it.text));
                if it.state == "not run" || it.state == "skipped" {
                    out.push_str(&format!("  ({})", it.state));
                }
                if !it.note.is_empty() {
                    for (n, line) in it.note.lines().enumerate() {
                        out.push_str(if n == 0 { "\n      " } else { "\n      " });
                        out.push_str(line);
                    }
                }
            }
        }
        _ => {}
    }
    if !r.output.is_empty() {
        out.push('\n');
        out.push_str(&r.output);
    }
    out
}
