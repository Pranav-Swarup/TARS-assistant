use std::path::PathBuf;
use std::process::{Command, Stdio};

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

pub(crate) fn expand(p: &str) -> Option<PathBuf> {
    if p == "~" {
        Some(home())
    } else if let Some(rest) = p.strip_prefix("~/") {
        Some(home().join(rest))
    } else if p.starts_with('/') {
        Some(PathBuf::from(p))
    } else {
        None
    }
}

pub fn open(target: &str) -> Result<String, String> {
    let t = target.trim();
    if t.is_empty() {
        return Err("open: nothing to open".into());
    }
    let arg = if t.starts_with("http://") || t.starts_with("https://") {
        t.to_string()
    } else if t.contains("://") {
        return Err(format!("open: scheme not allowed: {t}"));
    } else {
        let p = expand(t).ok_or_else(|| format!("open: use an absolute path or ~/...: {t}"))?;
        let p = p.canonicalize().map_err(|e| format!("open: {}: {e}", p.display()))?;
        p.to_string_lossy().into_owned()
    };
    launch(&["xdg-open", &arg])?;
    Ok(format!("ok opened {arg}"))
}

pub(crate) fn launch(cmd: &[&str]) -> Result<(), String> {
    let label = cmd.join(" ");
    let mut child = Command::new("systemd-run")
        .args(["--user", "--scope", "--collect", "--quiet", "--slice=app.slice", "--"])
        .args(cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| format!("launch failed: {e}"))?;
    std::thread::spawn(move || match child.wait() {
        Ok(s) if !s.success() => eprintln!("tars: '{label}' exited with {s}"),
        Err(e) => eprintln!("tars: '{label}' wait failed: {e}"),
        _ => {}
    });
    Ok(())
}

/// Percent-encode for a URL query.
pub fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
        .unwrap_or(false)
}

/// Open URLs in one new window (tabs). browser: None = Chrome (falls back to the default browser).
pub fn open_urls(urls: &[String], browser: Option<&str>) -> Result<String, String> {
    if urls.is_empty() {
        return Err("nothing to open".into());
    }
    for u in urls {
        if !(u.starts_with("https://") || u.starts_with("http://")) {
            return Err(format!("not a web address: {u}"));
        }
    }
    let refs: Vec<&str> = urls.iter().map(String::as_str).collect();
    // "chrome" = tabs in your open window; "chrome:window" = a separate new window
    let (which, window) = match browser.unwrap_or("chrome").split_once(':') {
        Some((b, w)) => (b, w == "window"),
        None => (browser.unwrap_or("chrome"), false),
    };
    match which {
        "chrome" if on_path("google-chrome") => {
            let mut cmd = vec!["google-chrome"];
            if window {
                cmd.push("--new-window");
            }
            cmd.extend(&refs);
            launch(&cmd)?;
        }
        "firefox" if on_path("firefox") => {
            let mut cmd = vec!["firefox"];
            for (i, u) in refs.iter().enumerate() {
                cmd.push(if i == 0 && window { "--new-window" } else { "--new-tab" });
                cmd.push(u);
            }
            launch(&cmd)?;
        }
        "tor" => {
            for u in &refs {
                launch(&["gtk-launch", "start-tor-browser", u])?;
            }
        }
        _ => {
            for u in &refs {
                launch(&["xdg-open", u])?;
            }
        }
    }
    let n = if urls.len() == 1 { "1 tab".to_string() } else { format!("{} tabs", urls.len()) };
    Ok(if window { format!("opened {n} in a new {which} window") } else { format!("opened {n} in {which}") })
}
