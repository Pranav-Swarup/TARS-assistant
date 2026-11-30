//! A plan = lettered steps (a, b, c...) approved together.
//! Editing: `skip c` (toggle), `mod c <new path or command>`.

use crate::ops::{self, Ctx, Op};
use std::path::{Path, PathBuf};

pub struct Step {
    pub op: Op,
    pub skipped: bool,
}

pub struct Plan {
    pub id: u64,
    pub steps: Vec<Step>,
}

pub fn key(i: usize) -> String {
    ((b'a' + i as u8) as char).to_string()
}

pub fn index(k: &str) -> Option<usize> {
    let k = k.trim().trim_end_matches([')', '.', ':']);
    let c = k.chars().next()?;
    (k.chars().count() == 1 && c.is_ascii_lowercase()).then(|| (c as u8 - b'a') as usize)
}

/// Turn one step's text ("move X to Y", "mkdir X", "trash X", "run CMD") into an Op.
pub fn step_from_text(text: &str, ctx: &Ctx, protected: &[PathBuf]) -> Result<Op, String> {
    let text = text.trim();
    let (verb, arg) = text.split_once(' ').map(|(v, a)| (v, a.trim())).unwrap_or((text, ""));
    match verb {
        "move" | "mv" => ops::plan_move(arg, ctx),
        "mkdir" => ops::plan_mkdir(arg, ctx),
        "trash" => ops::plan_trash(arg, ctx),
        "extract" | "unzip" => ops::plan_extract(arg, ctx),
        "run" => run_op(arg, protected),
        "" => Err("empty step".into()),
        other => Err(format!("unknown step '{other}' (use move, mkdir, trash, extract, run)")),
    }
}

fn run_op(cmd: &str, protected: &[PathBuf]) -> Result<Op, String> {
    if cmd.is_empty() {
        return Err("run: usage: run <command>".into());
    }
    match crate::shell::classify_with(cmd, &[], protected) {
        crate::shell::Tier::Block(why) => Err(format!("blocked: {why}")),
        _ => Ok(Op::Run { cmd: cmd.to_string() }),
    }
}

impl Plan {
    pub fn build(id: u64, texts: &[&str], last: &[PathBuf], protected: &[PathBuf]) -> Result<Plan, String> {
        if texts.len() > 26 {
            return Err("too many steps (max 26)".into());
        }
        let mut steps: Vec<Step> = Vec::new();
        for (i, t) in texts.iter().enumerate() {
            let new_dirs = mkdirs(&steps);
            let new_files = moved_files(&steps);
            let op = step_from_text(t, &Ctx { last, new_dirs: &new_dirs, new_files: &new_files, protected }, protected)
                .map_err(|e| if texts.len() > 1 { format!("step {}: {e}", key(i)) } else { e })?;
            steps.push(Step { op, skipped: false });
        }
        Ok(Plan { id, steps })
    }

    pub fn toggle_skip(&mut self, i: usize) -> Result<bool, String> {
        let s = self.steps.get_mut(i).ok_or_else(|| format!("no step '{}'", key(i)))?;
        s.skipped = !s.skipped;
        Ok(s.skipped)
    }

    /// `change` is a new path (or a new command for run steps). Leading "path" / "to" are ignored.
    pub fn modify(&mut self, i: usize, change: &str, last: &[PathBuf], protected: &[PathBuf]) -> Result<(), String> {
        let mut c = change.trim();
        for prefix in ["path ", "to "] {
            if let Some(rest) = c.strip_prefix(prefix) {
                c = rest.trim();
            }
        }
        if c.is_empty() {
            return Err("mod: what should it change to?".into());
        }
        let new_dirs = mkdirs(&self.steps[..i.min(self.steps.len())]);
        let new_files = moved_files(&self.steps[..i.min(self.steps.len())]);
        let ctx = Ctx { last, new_dirs: &new_dirs, new_files: &new_files, protected };
        let step = self.steps.get(i).ok_or_else(|| format!("no step '{}'", key(i)))?;
        let op = match &step.op {
            Op::Move { from, .. } => ops::plan_move(&format!("{} to {c}", from.display()), &ctx)?,
            Op::Mkdir { .. } => ops::plan_mkdir(c, &ctx)?,
            Op::Trash { .. } => ops::plan_trash(c, &ctx)?,
            Op::Run { .. } => run_op(c, protected)?,
            Op::Extract { archive, .. } => ops::plan_extract(&format!("{} into {c}", archive.display()), &ctx)?,
        };
        // If a new folder was renamed, re-point later steps that used the old folder.
        if let (Op::Mkdir { path: old }, Op::Mkdir { path: new }) = (&self.steps[i].op, &op) {
            let (old, new) = (old.clone(), new.clone());
            for later in self.steps.iter_mut().skip(i + 1) {
                repoint(&mut later.op, &old, &new);
            }
        }
        self.steps[i] = Step { op, skipped: false };
        Ok(())
    }
}

/// Folders that earlier (non-skipped) steps will create.
fn mkdirs(steps: &[Step]) -> Vec<PathBuf> {
    steps
        .iter()
        .filter(|s| !s.skipped)
        .filter_map(|s| match &s.op {
            Op::Mkdir { path } => Some(path.clone()),
            _ => None,
        })
        .collect()
}

fn swap_prefix(p: &mut PathBuf, old: &Path, new: &Path) {
    if let Ok(rest) = p.strip_prefix(old) {
        *p = new.join(rest);
    }
}

fn repoint(op: &mut Op, old: &Path, new: &Path) {
    match op {
        Op::Move { from, to } => {
            swap_prefix(from, old, new);
            swap_prefix(to, old, new);
        }
        Op::Mkdir { path } | Op::Trash { path, .. } => swap_prefix(path, old, new),
        Op::Extract { archive, dir } => {
            swap_prefix(archive, old, new);
            swap_prefix(dir, old, new);
        }
        Op::Run { .. } => {}
    }
}

/// Files that earlier (non-skipped) steps will move into place.
fn moved_files(steps: &[Step]) -> Vec<PathBuf> {
    steps
        .iter()
        .filter(|s| !s.skipped)
        .filter_map(|s| match &s.op {
            Op::Move { to, .. } => Some(to.clone()),
            _ => None,
        })
        .collect()
}

/// Nearest folder that exists (for device / free-space checks on planned paths).
fn existing(p: &Path) -> PathBuf {
    let mut q = p.to_path_buf();
    while !q.exists() {
        if !q.pop() {
            break;
        }
    }
    q
}

fn device(p: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(existing(p)).ok().map(|m| m.dev())
}

impl Plan {
    /// "⚠ Big: …" if the plan touches many files, lots of data, copies between drives, or unpacks a lot.
    pub fn warning(&self) -> Option<String> {
        let (mut files, mut bytes, mut cross, mut unpack) = (0usize, 0u64, 0u64, 0u64);
        for s in self.steps.iter().filter(|s| !s.skipped) {
            match &s.op {
                Op::Move { from, to } => {
                    files += 1;
                    let sz = ops::size_of(from);
                    bytes += sz;
                    if device(from) != device(to.parent().unwrap_or(to)) {
                        cross += sz;
                    }
                }
                Op::Trash { path, .. } => {
                    files += 1;
                    bytes += ops::size_of(path);
                }
                Op::Extract { archive, dir } => {
                    // the archive may only arrive in an earlier step; check what exists now
                    if archive.exists() {
                        if let Ok(n) = ops::check_archive(archive, dir.parent().unwrap_or(dir)) {
                            unpack += n;
                        }
                    }
                }
                _ => {}
            }
        }
        let mut why = Vec::new();
        if files >= 10 {
            why.push(format!("{files} files"));
        }
        if bytes >= 1_000_000_000 {
            why.push(ops::human(bytes));
        }
        if cross >= 200_000_000 {
            why.push(format!("{} copied between drives (slow)", ops::human(cross)));
        }
        if unpack >= 500_000_000 {
            why.push(format!("unpacks to {}", ops::human(unpack)));
        }
        (!why.is_empty()).then(|| format!("⚠ Big: {}. Sure?", why.join(", ")))
    }
}
