//! TARS window. Stays running in the background (≈ instant to open), shows the last two
//! answers newest-first under the prompt, older ones behind the H button.

mod core;
mod settings;
mod theme;
mod tray;
mod voice;

use crate::core::Reply;
use crate::theme::UiPrefs;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const APP_ID: &str = "dev.tars.Ui";
const WIDTH: i32 = 475;
const MAX_HEIGHT: i32 = 620;
const SHOWN: usize = 2;

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Idle,
    Busy,
    Done,
    Err,
}

struct Ui {
    win: gtk::ApplicationWindow,
    css: gtk::CssProvider,
    prefs: RefCell<UiPrefs>,
    title: gtk::Label,
    panel: gtk::Box,
    full: gtk::Box,
    compact: gtk::Box,
    status: gtk::Label,
    prompt: gtk::TextView,
    stack: gtk::Stack,
    out: gtk::Box,
    scroller: gtk::ScrolledWindow,
    hist_btn: gtk::Button,
    is_compact: Cell<bool>,
    /// every exchange this session (prompt, reply), oldest first
    log: RefCell<Vec<(String, Reply)>>,
    pending: RefCell<Option<String>>,
    /// commands you typed (text, worked?) oldest first; saved across sessions
    typed: RefCell<Vec<(String, bool)>>,
    typed_pos: Cell<usize>,
    prompt_row: gtk::Box,
    /// live push-to-talk session, and what was in the prompt before you started talking
    listening: RefCell<Option<voice::Session>>,
    before_talk: RefCell<String>,
    /// bumped every time a line is sent; late voice results for an older line are dropped
    voice_gen: Cell<u64>,
}

fn history_file() -> std::path::PathBuf {
    core::persistent().join("history.json")
}

fn load_history() -> Vec<(String, bool)> {
    std::fs::read_to_string(history_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

impl Ui {
    fn apply_look(&self) {
        self.css.load_from_string(&theme::css(&self.prefs.borrow()));
        self.render();
    }

    fn set_status(&self, s: Status) {
        for c in ["status-idle", "status-busy", "status-done", "status-err"] {
            self.status.remove_css_class(c);
        }
        let (class, glyph) = match s {
            Status::Idle => ("status-idle", "●"),
            Status::Busy => ("status-busy", "◌"),
            Status::Done => ("status-done", "●"),
            Status::Err => ("status-err", "●"),
        };
        self.status.add_css_class(class);
        self.status.set_label(glyph);
    }

    /// Grow to fit new content (never shrinks, so a size you dragged sticks). `clear` shrinks it back.
    fn fit(&self) {
        self.fit_inner(false);
    }

    fn fit_inner(&self, shrink: bool) {
        if self.is_compact.get() {
            return;
        }
        let (win, panel) = (self.win.clone(), self.panel.clone());
        let go = move || {
            let w = win.width().max(WIDTH.min(win.default_size().0.max(1)));
            let (_, nat, _, _) = panel.measure(gtk::Orientation::Vertical, w);
            let want = nat.min(MAX_HEIGHT);
            let cur = win.height();
            if shrink || want > cur {
                win.set_default_size(w, want);
            }
        };
        go();
        glib::timeout_add_local_once(Duration::from_millis(30), go);
    }

    fn label(&self, markup: &str, class: &str) -> gtk::Label {
        let l = gtk::Label::new(None);
        l.set_markup(markup);
        l.add_css_class(class);
        l.set_xalign(0.0);
        l.set_wrap(true);
        l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        // selectable + focusable so you can drag-select and Ctrl+C (right-click → Copy works too)
        l.set_selectable(true);
        l
    }

    fn you_markup(you: &str) -> String {
        format!("❯ {}", glib::markup_escape_text(you))
    }

    /// Newest first: the pending request, then the last two answers. Older → H.
    fn render(&self) {
        while let Some(c) = self.out.first_child() {
            self.out.remove(&c);
        }
        let t = self.prefs.borrow().theme();
        if let Some(p) = self.pending.borrow().as_ref() {
            self.out.append(&self.label(&format!("{}\n  …", Self::you_markup(p)), "entry-you"));
        }
        let log = self.log.borrow();
        for (you, r) in log.iter().rev().take(SHOWN) {
            self.out.append(&self.label(&Self::you_markup(you), "entry-you"));
            self.out.append(&self.label(&core::markup(r, &t), "entry"));
        }
        let older = log.len().saturating_sub(SHOWN);
        if older > 0 {
            self.out.append(&self.label(&format!("{older} older · H to see them"), "older"));
        }
        self.out.set_visible(self.pending.borrow().is_some() || !log.is_empty());
        self.hist_btn.set_visible(!log.is_empty());
        self.scroller.vadjustment().set_value(0.0);
        self.fit();
    }

    fn set_compact(&self, on: bool) {
        self.is_compact.set(on);
        self.full.set_visible(!on);
        self.compact.set_visible(on);
        if on {
            self.win.set_default_size(70, 70);
        } else {
            self.set_status(Status::Idle);
            self.fit_inner(true);
            self.prompt.grab_focus();
        }
    }

    fn talk_start(self: &Rc<Self>) {
        if self.listening.borrow().is_some() {
            return; // key auto-repeat
        }
        let buf = self.prompt.buffer();
        *self.before_talk.borrow_mut() = buf.text(&buf.start_iter(), &buf.end_iter(), false).trim().to_string();
        let (tx, rx) = async_channel::unbounded();
        match voice::start(tx) {
            Ok(sess) => {
                *self.listening.borrow_mut() = Some(sess);
                self.win.add_css_class("listening");
                self.set_status(Status::Busy);
            }
            Err(e) => {
                self.log.borrow_mut().push(("(voice)".into(), Reply::note(false, &e)));
                self.render();
                return;
            }
        }
        let ui = self.clone();
        let line_id = self.voice_gen.get();
        glib::spawn_future_local(async move {
            while let Ok(m) = rx.recv().await {
                if ui.voice_gen.get() != line_id {
                    // you already sent the line: ignore late transcription
                    ui.win.remove_css_class("listening");
                    break;
                }
                let (text, last) = match m {
                    voice::VoiceMsg::Partial(t) => (t, false),
                    voice::VoiceMsg::Final(t) => (t, true),
                    voice::VoiceMsg::Error(e) => {
                        ui.log.borrow_mut().push(("(voice)".into(), Reply::note(false, &e)));
                        ui.render();
                        (String::new(), true)
                    }
                };
                let before = ui.before_talk.borrow().clone();
                let line = match (before.is_empty(), text.is_empty()) {
                    (true, _) => text.clone(),
                    (false, true) => before,
                    (false, false) => format!("{before} {text}"),
                };
                let buf = ui.prompt.buffer();
                buf.set_text(&line);
                buf.place_cursor(&buf.end_iter());
                if last {
                    ui.win.remove_css_class("listening");
                    ui.set_status(Status::Idle);
                    if ui.prefs.borrow().auto_send && !line.trim().is_empty() {
                        buf.set_text("");
                        submit(&ui, line.trim().to_string());
                    }
                    break;
                }
            }
        });
    }

    fn talk_stop(&self) {
        if let Some(s) = self.listening.borrow_mut().take() {
            s.finish();
        }
    }

    fn remember(&self, text: &str, ok: bool) {
        let limit = self.prefs.borrow().history_limit.max(1);
        let mut h = self.typed.borrow_mut();
        h.push((text.to_string(), ok));
        let extra = h.len().saturating_sub(limit);
        h.drain(..extra);
        self.typed_pos.set(h.len());
        if let Ok(j) = serde_json::to_string(&*h) {
            let _ = std::fs::write(history_file(), j);
        }
    }

    fn in_history(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("history")
    }

    /// Past commands, newest = 1. Type a number + Enter to put it back in the prompt.
    fn show_history(&self) {
        if let Some(old) = self.stack.child_by_name("history") {
            self.stack.remove(&old);
        }
        let t = self.prefs.borrow().theme();
        let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
        b.add_css_class("out");
        let h = self.typed.borrow();
        if h.is_empty() {
            b.append(&self.label("no history yet", "hist-hint"));
        }
        for (i, (text, ok)) in h.iter().rev().enumerate() {
            let mark = if *ok { format!("<span foreground='{}'>✓</span>", t.ok) } else { format!("<span foreground='{}'>✗</span>", t.err) };
            let l = self.label(
                &format!("<span foreground='{}'>{:>3}</span> {mark} {}", t.accent, i + 1, glib::markup_escape_text(text)),
                "entry",
            );
            l.set_selectable(false);
            b.append(&l);
        }
        b.append(&self.label("type a number + Enter to reuse it · Esc to go back · `clear` wipes it", "hist-hint"));
        let sc = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(MAX_HEIGHT - 110)
            .child(&b)
            .build();
        self.stack.add_named(&sc, Some("history"));
        self.stack.set_visible_child_name("history");
        if self.is_compact.get() {
            self.set_compact(false);
        }
        self.fit();
        self.prompt.grab_focus();
    }

    fn show_settings(self: &Rc<Self>) {
        let ui = self.clone();
        let on_saved: Rc<dyn Fn(UiPrefs, String)> = Rc::new(move |p, name| {
            *ui.prefs.borrow_mut() = p;
            ui.title.set_label(&name);
            ui.apply_look();
        });
        let ui = self.clone();
        let on_close: Rc<dyn Fn()> = Rc::new(move || ui.show_chat());
        let s = settings::build(&self.win, on_saved, on_close);
        if let Some(old) = self.stack.child_by_name("settings") {
            self.stack.remove(&old);
        }
        self.stack.add_named(&s.root, Some("settings"));
        self.stack.set_visible_child_name("settings");
        self.prompt_row.set_visible(false);
        if self.is_compact.get() {
            self.set_compact(false);
        }
        self.fit();
    }

    fn show_chat(&self) {
        self.prompt_row.set_visible(true);
        self.stack.set_visible_child_name("chat");
        self.fit();
        self.prompt.grab_focus();
    }

    fn in_settings(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("settings")
    }

    /// Bring the window up, ready to type.
    fn summon(&self, token: Option<&str>) {
        if let Some(t) = token {
            self.win.set_startup_id(t);
        } else if self.win.is_visible() && !self.win.is_active() {
            // GNOME won't hand focus to an already-open window from a hotkey (it shows "… is ready");
            // hiding and showing it again counts as a new window, which does get focus
            self.win.set_visible(false);
        }
        self.win.present();
        if !self.is_compact.get() {
            self.prompt.grab_focus();
        }
    }

    fn hide(&self) {
        // hidden, not quit: next open is instant
        self.win.set_visible(false);
    }
}

fn win_button(label: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::with_label(label);
    b.add_css_class("winbtn");
    b.set_tooltip_text(Some(tip));
    b.set_focusable(false);
    b
}

fn build(app: &gtk::Application, start_hidden: bool) -> Rc<Ui> {
    let name = core::assistant_name();
    let prefs = UiPrefs::load();
    let css = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(&gdk::Display::default().expect("no display"), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

    let win = gtk::ApplicationWindow::builder().application(app).title(&name).default_width(WIDTH).resizable(true).build();
    // an empty, hidden titlebar: no system title bar, but the edges can still be dragged to resize
    let no_titlebar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    no_titlebar.set_visible(false);
    win.set_titlebar(Some(&no_titlebar));
    win.add_css_class("tars");
    win.set_hide_on_close(true);

    let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
    panel.add_css_class("panel");
    let full = gtk::Box::new(gtk::Orientation::Vertical, 0);

    // header
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bar.add_css_class("header");
    let dot = gtk::Label::new(Some("●"));
    dot.add_css_class("focus-dot");
    dot.set_tooltip_text(Some("lit = this window has your keyboard"));
    let logo = gtk::Label::new(Some("▮▮▮▮"));
    logo.add_css_class("logo");
    let title = gtk::Label::new(Some(&name));
    title.add_css_class("title");
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    let hist_btn = win_button("H", "full history");
    hist_btn.set_visible(false);
    let min = win_button("—", "minimise (or type: hide)");
    let small = win_button("◻", "shrink to a square (or type: min)");
    let close = win_button("✕", "close (Esc)");
    close.add_css_class("close");
    for w in [dot.upcast_ref::<gtk::Widget>(), logo.upcast_ref(), title.upcast_ref(), spacer.upcast_ref(), hist_btn.upcast_ref(), min.upcast_ref(), small.upcast_ref(), close.upcast_ref()] {
        bar.append(w);
    }
    let handle = gtk::WindowHandle::new();
    handle.set_child(Some(&bar));
    full.append(&handle);

    // prompt
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row.add_css_class("prompt-row");
    let chevron = gtk::Label::new(Some("❯"));
    chevron.add_css_class("chevron");
    chevron.set_valign(gtk::Align::Start);
    let prompt = gtk::TextView::new();
    prompt.add_css_class("prompt");
    prompt.set_wrap_mode(gtk::WrapMode::WordChar);
    prompt.set_accepts_tab(false);
    prompt.set_hexpand(true);
    prompt.set_monospace(true);
    row.append(&chevron);
    row.append(&prompt);

    // prompt stays put; below it the stack switches between answers / history / settings
    full.append(&row);
    let chat = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
    sep.add_css_class("thin");
    chat.append(&sep);
    let out = gtk::Box::new(gtk::Orientation::Vertical, 0);
    out.add_css_class("out");
    out.set_visible(false);
    out.bind_property("visible", &sep, "visible").sync_create().build();
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(MAX_HEIGHT - 110)
        .child(&out)
        .build();
    out.bind_property("visible", &scroller, "visible").sync_create().build();
    chat.append(&scroller);
    let stack = gtk::Stack::new();
    stack.set_vhomogeneous(false);
    stack.set_interpolate_size(true);
    stack.add_named(&chat, Some("chat"));
    full.append(&stack);

    // compact square
    let compact = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let chandle = gtk::WindowHandle::new();
    let cbox = gtk::Box::new(gtk::Orientation::Vertical, 2);
    for m in [8, 8, 8, 8].iter().enumerate() {
        match m.0 {
            0 => cbox.set_margin_top(*m.1),
            1 => cbox.set_margin_bottom(*m.1),
            2 => cbox.set_margin_start(*m.1),
            _ => cbox.set_margin_end(*m.1),
        }
    }
    let big = gtk::Label::new(Some("▮▮▮▮"));
    big.add_css_class("big-logo");
    let status = gtk::Label::new(Some("●"));
    cbox.append(&big);
    cbox.append(&status);
    chandle.set_child(Some(&cbox));
    compact.append(&chandle);
    compact.set_visible(false);
    compact.set_tooltip_text(Some("double-click to open"));

    panel.append(&full);
    panel.append(&compact);
    win.set_child(Some(&panel));

    let ui = Rc::new(Ui {
        win: win.clone(),
        css,
        prefs: RefCell::new(prefs),
        title,
        panel,
        full,
        compact: compact.clone(),
        status,
        prompt: prompt.clone(),
        stack,
        out,
        scroller,
        hist_btn: hist_btn.clone(),
        is_compact: Cell::new(false),
        log: RefCell::new(Vec::new()),
        pending: RefCell::new(None),
        typed: RefCell::new(load_history()),
        typed_pos: Cell::new(0),
        prompt_row: row.clone(),
        listening: RefCell::new(None),
        before_talk: RefCell::new(String::new()),
        voice_gen: Cell::new(0),
    });
    ui.typed_pos.set(ui.typed.borrow().len());
    ui.apply_look();
    ui.set_status(Status::Idle);

    win.connect_is_active_notify(glib::clone!(#[strong] ui, move |w| {
        if w.is_active() {
            w.add_css_class("focused")
        } else {
            w.remove_css_class("focused");
            ui.talk_stop(); // let go of the key outside the window? stop anyway
        }
    }));

    min.connect_clicked(glib::clone!(#[weak] win, move |_| win.minimize()));
    close.connect_clicked(glib::clone!(#[strong] ui, move |_| ui.hide()));
    small.connect_clicked(glib::clone!(#[strong] ui, move |_| ui.set_compact(true)));
    hist_btn.connect_clicked(glib::clone!(#[strong] ui, move |_| if ui.in_history() { ui.show_chat() } else { ui.show_history() }));

    let dbl = gtk::GestureClick::new();
    dbl.set_propagation_phase(gtk::PropagationPhase::Capture);
    dbl.connect_pressed(glib::clone!(#[strong] ui, move |_, n, _, _| if n == 2 { ui.set_compact(false) }));
    compact.add_controller(dbl);

    // Esc: leave settings, otherwise hide
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_released(glib::clone!(#[strong] ui, move |_, key, _, _| {
        let talk = ui.prefs.borrow().talk_key.clone();
        if !talk.is_empty() && key.name().as_deref() == Some(talk.as_str()) {
            ui.talk_stop();
        }
    }));
    keys.connect_key_pressed(glib::clone!(#[strong] ui, move |_, key, _, _| {
        let talk = ui.prefs.borrow().talk_key.clone();
        if !talk.is_empty() && key.name().as_deref() == Some(talk.as_str()) && !ui.in_settings() {
            ui.talk_start();
            return glib::Propagation::Stop;
        }
        if key == gdk::Key::Escape {
            if ui.in_settings() || ui.in_history() { ui.show_chat() } else { ui.hide() }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    }));
    win.add_controller(keys);

    let pkeys = gtk::EventControllerKey::new();
    pkeys.connect_key_pressed(glib::clone!(#[strong] ui, move |_, key, _, mods| {
        let buf = ui.prompt.buffer();
        match key {
            gdk::Key::Return | gdk::Key::KP_Enter if !mods.contains(gdk::ModifierType::SHIFT_MASK) => {
                let text = buf.text(&buf.start_iter(), &buf.end_iter(), false).trim().to_string();
                if text.is_empty() {
                    return glib::Propagation::Stop;
                }
                if ui.in_history() {
                    if let Ok(n) = text.parse::<usize>() {
                        let picked = ui.typed.borrow().iter().rev().nth(n.wrapping_sub(1)).map(|(t, _)| t.clone());
                        if let Some(t) = picked {
                            buf.set_text(&t);
                            ui.show_chat();
                            buf.place_cursor(&buf.end_iter());
                        }
                        return glib::Propagation::Stop;
                    }
                    ui.show_chat();
                }
                buf.set_text("");
                ui.voice_gen.set(ui.voice_gen.get() + 1);
                ui.talk_stop();
                submit(&ui, text);
                glib::Propagation::Stop
            }
            gdk::Key::Up | gdk::Key::Down if buf.line_count() <= 1 => {
                let h = ui.typed.borrow();
                if h.is_empty() {
                    return glib::Propagation::Proceed;
                }
                let p = if key == gdk::Key::Up { ui.typed_pos.get().saturating_sub(1) } else { (ui.typed_pos.get() + 1).min(h.len()) };
                ui.typed_pos.set(p);
                buf.set_text(h.get(p).map(|(t, _)| t.as_str()).unwrap_or(""));
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    }));
    prompt.add_controller(pkeys);
    prompt.buffer().connect_changed(glib::clone!(#[strong] ui, move |_| ui.fit()));

    if !start_hidden {
        ui.summon(None);
    }
    ui
}

/// Words the window handles itself; everything else goes to the core.
fn submit(ui: &Rc<Ui>, text: String) {
    match text.to_lowercase().as_str() {
        "settings" | "setting" | "prefs" => return ui.show_settings(),
        "h" | "history" => return ui.show_history(),
        "clear" | "clr" | "cls" => {
            ui.log.borrow_mut().clear();
            ui.typed.borrow_mut().clear();
            ui.typed_pos.set(0);
            let _ = std::fs::remove_file(history_file());
            ui.show_chat();
            ui.render();
            return ui.fit_inner(true);
        }
        "min" => return ui.set_compact(true),
        "hide" => return ui.win.minimize(),
        "quit" | "exit" => return ui.win.application().unwrap().quit(),
        _ => {}
    }
    ui.set_status(Status::Busy);
    *ui.pending.borrow_mut() = Some(text.clone());
    ui.render();
    let ui = ui.clone();
    glib::spawn_future_local(async move {
        let line = text.clone();
        let r = gio::spawn_blocking(move || core::ask(&line)).await.unwrap_or_default();
        *ui.pending.borrow_mut() = None;
        let ok = r.ok;
        ui.remember(&text, ok);
        ui.log.borrow_mut().push((text, r));
        ui.render();
        ui.set_status(if ok { Status::Done } else { Status::Err });
        if !ui.is_compact.get() {
            glib::timeout_add_local_once(Duration::from_secs(3), glib::clone!(#[strong] ui, move || if !ui.is_compact.get() { ui.set_status(Status::Idle) }));
        }
    });
}

fn main() -> glib::ExitCode {
    // `tars-ui --background` (autostart at login) starts hidden; the hotkey just summons it
    let start_hidden = std::env::args().any(|a| a == "--background");
    let app = gtk::Application::builder().application_id(APP_ID).build();
    let ui: Rc<RefCell<Option<Rc<Ui>>>> = Rc::new(RefCell::new(None));
    let first = Rc::new(Cell::new(true));

    app.connect_activate(glib::clone!(#[strong] ui, #[strong] first, move |app| {
        if let Some(u) = ui.borrow().as_ref() {
            u.summon(None);
            return;
        }
        let hidden = start_hidden && first.get();
        first.set(false);
        let u = build(app, hidden);
        // keep running when the window is hidden
        std::mem::forget(app.hold());
        // top-bar button
        let rx = tray::start();
        let u2 = u.clone();
        let app2 = app.clone();
        glib::spawn_future_local(async move {
            while let Ok(m) = rx.recv().await {
                match m {
                    tray::TrayMsg::Open(t) => u2.summon(t.as_deref()),
                    tray::TrayMsg::Settings(t) => {
                        u2.summon(t.as_deref());
                        u2.show_settings();
                    }
                    tray::TrayMsg::Quit => app2.quit(),
                }
            }
        });
        *ui.borrow_mut() = Some(u);
    }));
    // don't let GTK see our own flag
    app.run_with_args(&[std::env::args().next().unwrap_or_default()])
}
