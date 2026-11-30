//! Laptop controls: screenshot, sound, keyboard light, VPN, power.

use std::path::Path;
use std::process::Command;

fn out(cmd: &mut Command) -> Result<String, String> {
    let o = cmd.output().map_err(|e| format!("can't run {:?}: {e}", cmd.get_program()))?;
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
        return Err(if err.is_empty() { format!("{:?} failed", cmd.get_program()) } else { err });
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

// ---------- screenshot

/// Full screen, saved like GNOME does: ~/Pictures/Screenshots/Screenshot From <date>.png
pub fn screenshot(dir: &Path) -> Result<String, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let stamp = out(Command::new("date").arg("+%Y-%m-%d %H-%M-%S"))?.trim().to_string();
    let file = dir.join(format!("Screenshot From {stamp}.png"));
    out(Command::new("gnome-screenshot").arg("-f").arg(&file))?;
    if !file.exists() {
        return Err("screenshot didn't save (is gnome-screenshot installed?)".into());
    }
    Ok(format!("Saved {}", crate::ops::short(&file)))
}

// ---------- sound

fn is_muted() -> Result<bool, String> {
    Ok(out(Command::new("wpctl").args(["get-volume", "@DEFAULT_AUDIO_SINK@"]))?.contains("[MUTED]"))
}

pub fn mute(on: bool) -> Result<String, String> {
    let muted = is_muted()?;
    if muted == on {
        return Ok(if on { "Already muted." } else { "Already unmuted." }.into());
    }
    out(Command::new("wpctl").args(["set-mute", "@DEFAULT_AUDIO_SINK@", if on { "1" } else { "0" }]))?;
    Ok(if on { "Muted." } else { "Unmuted." }.into())
}

// ---------- keyboard light (UPower, no root needed)

fn kbd_call(method: &str, arg: Option<i32>) -> Result<i32, String> {
    let mut c = Command::new("gdbus");
    c.args([
        "call", "--system", "--dest", "org.freedesktop.UPower",
        "--object-path", "/org/freedesktop/UPower/KbdBacklight",
        "--method", &format!("org.freedesktop.UPower.KbdBacklight.{method}"),
    ]);
    if let Some(a) = arg {
        c.arg(a.to_string());
    }
    let s = out(&mut c)?;
    Ok(s.trim().trim_start_matches('(').trim_end_matches(",)").trim_end_matches(')').parse().unwrap_or(0))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kbd {
    On,
    Off,
    Toggle,
    Up,
    Down,
}

pub fn keyboard(act: Kbd) -> Result<String, String> {
    let max = kbd_call("GetMaxBrightness", None).map_err(|_| "no keyboard light found".to_string())?;
    let cur = kbd_call("GetBrightness", None)?;
    let want = match act {
        Kbd::On => max,
        Kbd::Off => 0,
        Kbd::Toggle => if cur > 0 { 0 } else { max },
        Kbd::Up => (cur + 1).min(max),
        Kbd::Down => (cur - 1).max(0),
    };
    if want == cur {
        return Ok(match (act, cur) {
            (Kbd::Off, _) | (Kbd::Down, 0) => "Keyboard light is already off.".into(),
            _ => format!("Keyboard light is already at {cur}/{max}."),
        });
    }
    kbd_call("SetBrightness", Some(want))?;
    Ok(if want == 0 { "Keyboard light off.".into() } else { format!("Keyboard light {want}/{max}.") })
}

// ---------- VPN (NetworkManager)

fn vpns() -> Result<Vec<(String, bool)>, String> {
    let s = out(Command::new("nmcli").args(["-t", "-f", "NAME,TYPE,ACTIVE", "connection", "show"]))?;
    Ok(s.lines()
        .filter_map(|l| {
            let parts: Vec<&str> = l.rsplitn(3, ':').collect(); // ACTIVE, TYPE, NAME (names may contain ':')
            (parts.len() == 3 && (parts[1] == "vpn" || parts[1] == "wireguard")).then(|| (parts[2].replace("\\:", ":"), parts[0] == "yes"))
        })
        .collect())
}

/// on: Some(true)=connect, Some(false)=disconnect, None=toggle. `name` from config ("" = the only VPN).
pub fn vpn(on: Option<bool>, name: &str) -> Result<String, String> {
    let all = vpns()?;
    let (name, active) = if name.is_empty() {
        match all.as_slice() {
            [one] => one.clone(),
            [] => return Err("No VPN set up in Network settings.".into()),
            _ => return Err(format!(
                "Several VPNs ({}). Set vpn = \"<name>\" in ~/tars/persistent/config.toml.",
                all.iter().map(|v| v.0.as_str()).collect::<Vec<_>>().join(", ")
            )),
        }
    } else {
        match all.iter().find(|v| v.0 == name) {
            Some(v) => v.clone(),
            None => return Err(format!("No VPN called '{name}' (have: {}).", all.iter().map(|v| v.0.as_str()).collect::<Vec<_>>().join(", "))),
        }
    };
    let want = on.unwrap_or(!active);
    if want == active {
        return Ok(format!("{name} VPN is already {}.", if active { "on" } else { "off" }));
    }
    let verb = if want { "up" } else { "down" };
    // GNOME pops up its own password box if one is needed
    out(Command::new("nmcli").args(["connection", verb, "id", &name]))?;
    Ok(format!("{name} VPN {}.", if want { "connected" } else { "disconnected" }))
}

// ---------- power

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Power {
    Sleep,
    Shutdown,
    Restart,
}

impl Power {
    pub fn verb(self) -> &'static str {
        match self {
            Power::Sleep => "sleep",
            Power::Shutdown => "shut down",
            Power::Restart => "restart",
        }
    }
}

pub fn power(p: Power) -> Result<String, String> {
    let arg = match p {
        Power::Sleep => "suspend",
        Power::Shutdown => "poweroff",
        Power::Restart => "reboot",
    };
    // detach so the reply gets back before the machine goes down
    crate::tools::launch(&["systemctl", arg])?;
    Ok(format!("Going to {}…", p.verb()))
}
