use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::{env, fs};

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub name: String,
    pub idle_timeout_secs: u64,
    /// Your main work folder: its folders can be named without a path.
    pub work_dir: String,
    /// NetworkManager VPN name for "vpn on/off" ("" = the only one you have)
    pub vpn: String,
    /// Folders TARS never changes: nothing moved/trashed/unzipped/created in or out of them.
    pub protected: Vec<String>,
    /// Extra programs/words `run` must never execute.
    pub forbidden: Vec<String>,
    /// Your own commands: type the name, the exact shell command runs.
    pub commands: std::collections::BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            name: "TARS".into(),
            idle_timeout_secs: 120,
            work_dir: "~/Documents".into(),
            vpn: String::new(),
            protected: Vec::new(),
            forbidden: Vec::new(),
            commands: Default::default(),
        }
    }
}



pub struct Paths {
    pub config_file: PathBuf,
    pub data: PathBuf,
    pub cache: PathBuf,
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env::var_os("HOME").expect("HOME not set")).join(fallback))
}

impl Paths {
    pub fn resolve() -> Self {
        let home = PathBuf::from(env::var_os("HOME").expect("HOME not set"));
        let root = env::var_os("TARS_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("tars"));
        let persistent = root.join("persistent");
        Self {
            config_file: persistent.join("config.toml"),
            data: persistent,
            cache: xdg("XDG_CACHE_HOME", ".cache").join("tars"),
        }
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        fs::create_dir_all(self.config_file.parent().unwrap())?;
        fs::create_dir_all(&self.data)?;
        fs::create_dir_all(&self.cache)?;
        if !self.config_file.exists() {
            save(self, &Config::default()).map_err(std::io::Error::other)?;
        }
        Ok(())
    }
}

pub fn apply_env(c: &mut Config) {
    if let Some(v) = env::var("TARS_IDLE_SECS").ok().and_then(|s| s.parse().ok()) {
        c.idle_timeout_secs = v;
    }
}

fn validate(c: &Config) -> Result<(), String> {
    let n = c.name.trim();
    if n.is_empty() || n.chars().count() > 32 {
        return Err("name must be 1-32 characters".into());
    }
    if !(5..=86_400).contains(&c.idle_timeout_secs) {
        return Err("idle_timeout_secs must be between 5 and 86400".into());
    }
    for k in c.commands.keys() {
        if k.trim().is_empty() || k.contains('\n') {
            return Err("custom command names can't be empty".into());
        }
    }
    Ok(())
}

pub fn load(paths: &Paths) -> Result<Config, String> {
    let at = paths.config_file.display();
    let text = fs::read_to_string(&paths.config_file).map_err(|e| format!("{at}: {e}"))?;
    let mut c: Config = toml::from_str(&text).map_err(|e| format!("{at}: {e}"))?;
    apply_env(&mut c);
    validate(&c).map_err(|e| format!("{at}: {e}"))?;
    Ok(c)
}

fn q(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

fn list(v: &[String]) -> String {
    if v.is_empty() {
        return "[]".into();
    }
    format!("[\n{}\n]", v.iter().map(|x| format!("  {},", q(x))).collect::<Vec<_>>().join("\n"))
}

/// Writes config.toml with comments (validated first). Used by the settings screen.
pub fn save(paths: &Paths, c: &Config) -> Result<(), String> {
    validate(c)?;
    let mut cmds = String::new();
    for (k, v) in &c.commands {
        cmds.push_str(&format!("{} = {}\n", q(k), q(v)));
    }
    let text = format!(
        r#"# TARS config. Edit here, or type `settings` in the TARS window.

# What the assistant is called (also the terminal command).
name = {}

# Seconds of quiet before the core exits (it wakes again on the next request).
idle_timeout_secs = {}

# Your main work folder. Folders inside it can be named without a path
# ("move it to lab notes"), and you can call it by its own name too.
work_dir = {}

# VPN for "vpn on/off" (its name in Network settings). Empty = the only VPN you have.
vpn = {}

# Folders TARS never changes: nothing is moved, trashed, unzipped or created in or out of them.
protected = {}

# Extra programs/words that `run` must never execute (on top of the built-in blocklist).
forbidden = {}

# Your own commands: typing the name runs the exact shell command.
[commands]
{}"#,
        q(&c.name), c.idle_timeout_secs, q(&c.work_dir), q(&c.vpn), list(&c.protected), list(&c.forbidden), cmds
    );
    fs::write(&paths.config_file, text).map_err(|e| format!("{}: {e}", paths.config_file.display()))
}
