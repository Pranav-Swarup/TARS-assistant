//! The `settings` screen: everything saves to ~/tars/persistent (config.toml via the core, ui.toml here).

use crate::core;
use crate::theme::{UiPrefs, THEMES};
use gtk::prelude::*;
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct CoreConfig {
    pub name: String,
    pub idle_timeout_secs: u64,
    pub work_dir: String,
    pub vpn: String,
    pub protected: Vec<String>,
    pub forbidden: Vec<String>,
    pub commands: BTreeMap<String, String>,
}

fn home_short(p: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    match p.strip_prefix(&home) {
        Some(rest) if !home.is_empty() => format!("~{rest}"),
        _ => p.to_string(),
    }
}

fn heading(t: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(t));
    l.add_css_class("h");
    l.set_xalign(0.0);
    l
}

fn muted(t: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(t));
    l.add_css_class("muted");
    l.set_xalign(0.0);
    l.set_wrap(true);
    l
}

fn row(label: &str, w: &impl IsA<gtk::Widget>) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let l = gtk::Label::new(Some(label));
    l.set_xalign(0.0);
    l.set_width_chars(13);
    b.append(&l);
    w.as_ref().set_hexpand(true);
    b.append(w);
    b
}

/// Folder picker → calls `done` with the chosen path.
fn pick_folder(win: &gtk::Window, done: impl Fn(String) + 'static) {
    let d = gtk::FileDialog::builder().title("Choose a folder").modal(true).build();
    d.select_folder(Some(win), gio::Cancellable::NONE, move |res| {
        if let Ok(f) = res {
            if let Some(p) = f.path() {
                done(home_short(&p.to_string_lossy()));
            }
        }
    });
}

pub struct Settings {
    pub root: gtk::ScrolledWindow,
}

/// `on_saved(prefs)` re-applies the look; `on_close` goes back to the prompt.
pub fn build(win: &gtk::ApplicationWindow, on_saved: Rc<dyn Fn(UiPrefs, String)>, on_close: Rc<dyn Fn()>) -> Settings {
    let cfg: CoreConfig = {
        let r = core::ask("config-get");
        serde_json::from_str(&r.output).unwrap_or_default()
    };
    let prefs = UiPrefs::load();
    let cfg = Rc::new(RefCell::new(cfg));

    let b = gtk::Box::new(gtk::Orientation::Vertical, 6);
    b.add_css_class("settings");

    // --- look
    b.append(&heading("look"));
    let name = gtk::Entry::builder().text(cfg.borrow().name.as_str()).build();
    b.append(&row("name", &name));
    let names: Vec<&str> = THEMES.iter().map(|t| t.name).collect();
    let theme = gtk::DropDown::from_strings(&names);
    theme.set_selected(THEMES.iter().position(|t| t.name == prefs.theme).unwrap_or(0) as u32);
    b.append(&row("colours", &theme));
    let opacity = gtk::Scale::with_range(gtk::Orientation::Horizontal, 50.0, 100.0, 1.0);
    opacity.set_value(prefs.opacity * 100.0);
    opacity.set_draw_value(true);
    b.append(&row("opacity %", &opacity));
    let font = gtk::SpinButton::with_range(8.0, 24.0, 1.0);
    font.set_value(prefs.font_size);
    b.append(&row("font size", &font));
    let hist = gtk::SpinButton::with_range(5.0, 500.0, 5.0);
    hist.set_value(prefs.history_limit as f64);
    b.append(&row("history size", &hist));

    // --- voice
    b.append(&heading("voice"));
    b.append(&muted("Hold the key while this window is focused, talk, let go. Offline; nothing is recorded to disk."));
    let keys = ["Super_L", "Control_R", "Alt_R", "Insert", "off"];
    let key_labels = ["Super (left)", "Right Ctrl", "Right Alt", "Insert", "off"];
    let talk = gtk::DropDown::from_strings(&key_labels);
    let cur = if prefs.talk_key.is_empty() { "off" } else { prefs.talk_key.as_str() };
    talk.set_selected(keys.iter().position(|k| *k == cur).unwrap_or(0) as u32);
    b.append(&row("talk key", &talk));
    let auto = gtk::Switch::new();
    auto.set_active(prefs.auto_send);
    auto.set_halign(gtk::Align::Start);
    b.append(&row("send on release", &auto));

    // --- behaviour
    b.append(&heading("behaviour"));
    let work = gtk::Entry::builder().text(cfg.borrow().work_dir.as_str()).build();
    let work_btn = gtk::Button::with_label("browse");
    let work_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    work.set_hexpand(true);
    work_row.append(&work);
    work_row.append(&work_btn);
    b.append(&row("work folder", &work_row));
    let vpn = gtk::Entry::builder().text(cfg.borrow().vpn.as_str()).placeholder_text("empty = your only VPN").build();
    b.append(&row("vpn", &vpn));
    let idle = gtk::SpinButton::with_range(5.0, 3600.0, 5.0);
    idle.set_value(cfg.borrow().idle_timeout_secs as f64);
    b.append(&row("idle exit (s)", &idle));

    // --- protected folders
    b.append(&heading("protected folders"));
    b.append(&muted("Nothing is moved, trashed, unzipped or created in or out of these."));
    let prot_list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.append(&prot_list);
    let prot_add = gtk::Button::with_label("+ add folder");
    prot_add.set_halign(gtk::Align::Start);
    b.append(&prot_add);

    // --- forbidden
    b.append(&heading("forbidden commands"));
    b.append(&muted("Extra words/programs `run` must never execute (space separated). The built-in blocklist always applies."));
    let forbidden = gtk::Entry::builder().text(cfg.borrow().forbidden.join(" ")).build();
    b.append(&forbidden);

    // --- custom commands
    b.append(&heading("custom commands"));
    b.append(&muted("Type the name in the prompt to run the exact command."));
    let cmd_list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    b.append(&cmd_list);
    let cmd_add = gtk::Button::with_label("+ add command");
    cmd_add.set_halign(gtk::Align::Start);
    b.append(&cmd_add);

    // --- save / back
    let status = muted("");
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bar.set_margin_top(14);
    let save = gtk::Button::with_label("save");
    save.add_css_class("primary");
    let back = gtk::Button::with_label("back (Esc)");
    bar.append(&save);
    bar.append(&back);
    bar.append(&status);
    b.append(&bar);

    // protected rows
    let prot: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(cfg.borrow().protected.clone()));
    let redraw_prot: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    {
        let (prot, list, redraw) = (prot.clone(), prot_list.clone(), redraw_prot.clone());
        *redraw_prot.borrow_mut() = Some(Box::new(move || {
            while let Some(c) = list.first_child() {
                list.remove(&c);
            }
            for (i, p) in prot.borrow().iter().enumerate() {
                let r = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let l = gtk::Label::new(Some(&format!("🔒 {p}")));
                l.set_xalign(0.0);
                l.set_hexpand(true);
                let x = gtk::Button::with_label("✕");
                let (prot, redraw) = (prot.clone(), redraw.clone());
                x.connect_clicked(move |_| {
                    prot.borrow_mut().remove(i);
                    if let Some(f) = redraw.borrow().as_ref() {
                        f();
                    }
                });
                r.append(&l);
                r.append(&x);
                list.append(&r);
            }
        }));
    }
    (redraw_prot.borrow().as_ref().unwrap())();
    {
        let (prot, redraw, w) = (prot.clone(), redraw_prot.clone(), win.clone());
        prot_add.connect_clicked(move |_| {
            let (prot, redraw) = (prot.clone(), redraw.clone());
            pick_folder(w.upcast_ref(), move |p| {
                if !prot.borrow().contains(&p) {
                    prot.borrow_mut().push(p);
                }
                if let Some(f) = redraw.borrow().as_ref() {
                    f();
                }
            });
        });
    }
    {
        let (w, work) = (win.clone(), work.clone());
        work_btn.connect_clicked(move |_| {
            let work = work.clone();
            pick_folder(w.upcast_ref(), move |p| work.set_text(&p));
        });
    }

    // custom command rows: (name entry, command entry)
    let cmd_rows: Rc<RefCell<Vec<(gtk::Entry, gtk::Entry, gtk::Box)>>> = Rc::new(RefCell::new(Vec::new()));
    let add_cmd_row = {
        let (rows, list) = (cmd_rows.clone(), cmd_list.clone());
        Rc::new(move |n: &str, c: &str| {
            let r = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let ne = gtk::Entry::builder().text(n).placeholder_text("name").width_chars(10).build();
            let ce = gtk::Entry::builder().text(c).placeholder_text("bash ~/scripts/thing.sh").hexpand(true).build();
            let x = gtk::Button::with_label("✕");
            r.append(&ne);
            r.append(&ce);
            r.append(&x);
            list.append(&r);
            let (rows2, list2, r2) = (rows.clone(), list.clone(), r.clone());
            x.connect_clicked(move |_| {
                list2.remove(&r2);
                rows2.borrow_mut().retain(|(_, _, b)| b != &r2);
            });
            rows.borrow_mut().push((ne, ce, r));
        })
    };
    for (n, c) in cfg.borrow().commands.iter() {
        add_cmd_row(n, c);
    }
    {
        let add = add_cmd_row.clone();
        cmd_add.connect_clicked(move |_| add("", ""));
    }

    // save
    {
        let (cfg, prot, rows, status, on_saved) = (cfg.clone(), prot.clone(), cmd_rows.clone(), status.clone(), on_saved.clone());
        let (name, theme, opacity, font, work, vpn, idle, forbidden) =
            (name.clone(), theme.clone(), opacity.clone(), font.clone(), work.clone(), vpn.clone(), idle.clone(), forbidden.clone());
        let hist = hist.clone();
        let (talk, auto) = (talk.clone(), auto.clone());
        save.connect_clicked(move |_| {
            let mut c = cfg.borrow().clone();
            c.name = name.text().trim().to_string();
            c.work_dir = work.text().trim().to_string();
            c.vpn = vpn.text().trim().to_string();
            c.idle_timeout_secs = idle.value() as u64;
            c.protected = prot.borrow().clone();
            c.forbidden = forbidden.text().split_whitespace().map(String::from).collect();
            c.commands = rows
                .borrow()
                .iter()
                .map(|(n, cmd, _)| (n.text().trim().to_lowercase(), cmd.text().trim().to_string()))
                .filter(|(n, cmd)| !n.is_empty() && !cmd.is_empty())
                .collect();
            let json = serde_json::to_string(&c).unwrap_or_default();
            let r = core::ask(&format!("config-set {json}"));
            let prefs = UiPrefs {
                theme: THEMES[theme.selected() as usize].name.to_string(),
                opacity: opacity.value() / 100.0,
                font_size: font.value(),
                history_limit: hist.value() as usize,
                talk_key: match ["Super_L", "Control_R", "Alt_R", "Insert", ""][talk.selected() as usize] {
                    k => k.to_string(),
                },
                auto_send: auto.is_active(),
            };
            let ui_res = prefs.save();
            if r.ok {
                *cfg.borrow_mut() = c.clone();
            }
            let msg = match (r.ok, ui_res) {
                (true, Ok(())) => r.msg.clone(),
                (false, _) => format!("✗ {}", r.msg),
                (true, Err(e)) => format!("✗ look not saved: {e}"),
            };
            status.set_text(&msg);
            on_saved(prefs, c.name.to_lowercase());
        });
    }
    {
        let on_close = on_close.clone();
        back.connect_clicked(move |_| on_close());
    }

    let root = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(560)
        .child(&b)
        .build();
    let _ = glib::MainContext::default();
    Settings { root }
}
