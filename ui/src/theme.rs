//! Colour schemes, transparency and font size (saved in ~/tars/persistent/ui.toml).

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy)]
pub struct Theme {
    pub name: &'static str,
    pub bg: &'static str,
    pub fg: &'static str,
    pub dim: &'static str,
    pub accent: &'static str,
    pub ok: &'static str,
    pub err: &'static str,
    pub warn: &'static str,
}

pub const THEMES: &[Theme] = &[
    Theme { name: "terminal green", bg: "#0b0f0c", fg: "#e6edf3", dim: "#6e7681", accent: "#56d364", ok: "#7ee787", err: "#ff7b72", warn: "#e3b341" },
    Theme { name: "amber", bg: "#0d0800", fg: "#ffb000", dim: "#8a5f00", accent: "#ffd27a", ok: "#c8ff66", err: "#ff6b4a", warn: "#ffe066" },
    Theme { name: "catppuccin", bg: "#1e1e2e", fg: "#cdd6f4", dim: "#6c7086", accent: "#f5c2e7", ok: "#a6e3a1", err: "#f38ba8", warn: "#f9e2af" },
    Theme { name: "nord", bg: "#2e3440", fg: "#d8dee9", dim: "#616e88", accent: "#88c0d0", ok: "#a3be8c", err: "#bf616a", warn: "#ebcb8b" },
    Theme { name: "gruvbox", bg: "#1d2021", fg: "#ebdbb2", dim: "#7c6f64", accent: "#fe8019", ok: "#b8bb26", err: "#fb4934", warn: "#fabd2f" },
    Theme { name: "mono", bg: "#0a0a0a", fg: "#e6e6e6", dim: "#6e6e6e", accent: "#ffffff", ok: "#e6e6e6", err: "#ff6b6b", warn: "#ffffff" },
];

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct UiPrefs {
    pub theme: String,
    /// 0.5 – 1.0
    pub opacity: f64,
    pub font_size: f64,
    /// how many past commands H keeps
    pub history_limit: usize,
    /// hold this key (while the window is focused) to talk: a GDK key name, "" = off
    pub talk_key: String,
    /// send what you said as soon as you let go (otherwise it waits for Enter)
    pub auto_send: bool,
}

impl Default for UiPrefs {
    fn default() -> Self {
        UiPrefs { theme: "terminal green".into(), opacity: 0.90, font_size: 12.0, history_limit: 50, talk_key: "Super_L".into(), auto_send: false }
    }
}

fn file() -> std::path::PathBuf {
    crate::core::persistent().join("ui.toml")
}

impl UiPrefs {
    pub fn load() -> UiPrefs {
        std::fs::read_to_string(file()).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }
    pub fn save(&self) -> Result<(), String> {
        let body = toml::to_string(self).map_err(|e| e.to_string())?;
        std::fs::write(file(), format!("# TARS window look (also editable via `settings`)\n{body}")).map_err(|e| e.to_string())
    }
    pub fn theme(&self) -> Theme {
        *THEMES.iter().find(|t| t.name == self.theme).unwrap_or(&THEMES[0])
    }
}

pub fn css(p: &UiPrefs) -> String {
    let t = p.theme();
    let op = p.opacity.clamp(0.5, 1.0);
    let fs = p.font_size.clamp(8.0, 24.0);
    format!(
        r#"
window.tars {{ background: transparent; }}
window.tars decoration {{ background: transparent; border-radius: 12px; box-shadow: 0 2px 10px alpha(black, 0.35); }}
window.tars.focused decoration {{ box-shadow: 0 3px 14px alpha(black, 0.45); }}
.hist-num {{ color: {accent}; }}
window.tars.listening .focus-dot, window.tars.listening .chevron {{ color: {err}; }}
window.tars.listening .panel {{ border-color: alpha({err}, 0.7); }}
.hist-hint {{ color: {dim}; font-size: {small}pt; margin-top: 6px; }}
.panel {{
  background: alpha({bg}, {op});
  border: 1px solid alpha({fg}, 0.12);
  border-radius: 12px;
  color: {fg};
  font-family: "JetBrains Mono", "Fira Code", "DejaVu Sans Mono", monospace;
  font-size: {fs}pt;
}}
window.tars.focused .panel {{ border-color: alpha({accent}, 0.55); }}
.header {{ padding: 5px 8px 5px 12px; }}
.title {{ color: {dim}; }}
.logo {{ color: {accent}; letter-spacing: -1px; }}
.focus-dot {{ color: alpha({dim}, 0.5); font-size: 8pt; }}
window.tars.focused .focus-dot {{ color: {ok}; }}
.winbtn {{
  min-width: 24px; min-height: 20px; padding: 0; margin-left: 2px;
  background: transparent; border: none; box-shadow: none; color: {dim}; border-radius: 6px;
  font-size: {small}pt;
}}
.winbtn:hover {{ background: alpha({fg}, 0.10); color: {fg}; }}
.winbtn.close:hover {{ background: alpha({err}, 0.25); color: {err}; }}
.prompt-row {{ padding: 2px 12px 10px 12px; }}
.chevron {{ color: {accent}; font-weight: bold; }}
textview.prompt, textview.prompt text {{ background: transparent; color: {fg}; caret-color: {accent}; }}
.out {{ padding: 0 12px 12px 12px; }}
.entry-you {{ color: {dim}; margin-top: 8px; }}
.entry {{ margin-top: 2px; }}
.older {{ color: {dim}; font-size: {small}pt; margin-top: 8px; }}
scrolledwindow, viewport {{ background: transparent; }}
separator.thin {{ background: alpha({fg}, 0.08); min-height: 1px; margin: 0 10px; }}
.big-logo {{ color: {accent}; font-size: 15pt; letter-spacing: -2px; }}
.status-idle {{ color: alpha({dim}, 0.6); }}
.status-busy {{ color: {warn}; }}
.status-done {{ color: {ok}; }}
.status-err  {{ color: {err}; }}
popover contents {{ background: alpha({bg}, 0.97); color: {fg}; border: 1px solid alpha({fg}, 0.15);
  font-family: "JetBrains Mono", "Fira Code", "DejaVu Sans Mono", monospace; font-size: {small}pt; }}
popover button {{ background: alpha({fg}, 0.08); color: {fg}; border: 1px solid alpha({fg}, 0.15); border-radius: 6px; }}
.settings scale slider {{ background: {accent}; border: none; }}
.settings {{ padding: 4px 14px 14px 14px; }}
.settings label.h {{ color: {accent}; margin-top: 10px; }}
.settings entry, .settings spinbutton, .settings dropdown button {{
  background: alpha({fg}, 0.06); color: {fg}; border: 1px solid alpha({fg}, 0.15); border-radius: 6px; min-height: 26px;
}}
.settings button {{ background: alpha({fg}, 0.08); color: {fg}; border: 1px solid alpha({fg}, 0.15); border-radius: 6px; }}
.settings button:hover {{ background: alpha({accent}, 0.20); }}
.settings button.primary {{ background: alpha({accent}, 0.30); }}
.settings scale trough {{ background: alpha({fg}, 0.15); }}
.settings scale highlight {{ background: {accent}; }}
.settings .muted {{ color: {dim}; }}
"#,
        bg = t.bg, fg = t.fg, dim = t.dim, accent = t.accent, ok = t.ok, err = t.err, warn = t.warn,
        op = op, fs = fs, small = (fs - 2.0).max(7.0)
    )
}
