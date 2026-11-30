//! Top-bar button (Ubuntu shows app indicators in the top bar).

/// The `String` is GNOME's activation token: handing it to the window stops the "loading" cursor.
pub enum TrayMsg {
    Open(Option<String>),
    Settings(Option<String>),
    Quit,
}

fn token() -> Option<String> {
    ksni::current_xdg_activation_token()
}

struct Tray {
    tx: async_channel::Sender<TrayMsg>,
}

/// ▮▮▮▮ drawn as a grey 26×22 ARGB icon (no image files).
fn icon() -> ksni::Icon {
    let (w, h) = (26, 22);
    let mut data = vec![0u8; (w * h * 4) as usize];
    for x in 0..w {
        for y in 0..h {
            // four 5-px bars with 2-px gaps, starting at x=0
            let on = x < 26 && (x % 7) < 5 && (4..18).contains(&y);
            if on {
                let i = ((y * w + x) * 4) as usize;
                data[i..i + 4].copy_from_slice(&[255, 0xb4, 0xb4, 0xb4]); // ARGB grey
            }
        }
    }
    ksni::Icon { width: w, height: h, data }
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "tars".into()
    }
    fn title(&self) -> String {
        crate::core::assistant_name()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![icon()]
    }
    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.send_blocking(TrayMsg::Open(token()));
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        vec![
            StandardItem { label: "Open".into(), activate: Box::new(|t: &mut Self| { let _ = t.tx.send_blocking(TrayMsg::Open(token())); }), ..Default::default() }.into(),
            StandardItem { label: "Settings".into(), activate: Box::new(|t: &mut Self| { let _ = t.tx.send_blocking(TrayMsg::Settings(token())); }), ..Default::default() }.into(),
            ksni::MenuItem::Separator,
            StandardItem { label: "Quit window".into(), activate: Box::new(|t: &mut Self| { let _ = t.tx.send_blocking(TrayMsg::Quit); }), ..Default::default() }.into(),
        ]
    }
}

/// Starts the top-bar button on its own thread; messages arrive on the returned channel.
pub fn start() -> async_channel::Receiver<TrayMsg> {
    use ksni::blocking::TrayMethods;
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || match (Tray { tx }).spawn() {
        Ok(handle) => {
            // keep the service alive for the life of the app
            std::mem::forget(handle);
        }
        Err(e) => eprintln!("tars-ui: no top-bar button ({e})"),
    });
    rx
}
