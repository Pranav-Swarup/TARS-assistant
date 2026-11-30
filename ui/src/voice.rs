//! Push-to-talk: record while the key is held, transcribe with whisper.cpp (offline),
//! update the prompt as you speak, drop fillers. Nothing is saved; the model is unloaded after.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

const RATE: usize = 16_000;
const MAX_SECS: usize = 30;

pub enum VoiceMsg {
    /// text so far (while still holding the key)
    Partial(String),
    Final(String),
    Error(String),
}

pub fn model_path() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("tars/models/ggml-base.en-q5_1.bin")
}

/// Removes um/uh fillers and the bracketed noise tags whisper emits for silence.
pub fn clean(text: &str) -> String {
    const FILLERS: &[&str] = &["um", "umm", "ummm", "uh", "uhh", "uhhh", "uhm", "erm", "er", "hmm", "hm", "mm", "mmm", "ah", "ahh", "eh"];
    let mut out = String::new();
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let words: Vec<&str> = out
        .split_whitespace()
        .filter(|w| {
            let bare: String = w.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
            !bare.is_empty() && !FILLERS.contains(&bare.as_str())
        })
        .collect();
    let mut s = words.join(" ");
    // whisper's usual sign-off on near-silence
    let low = s.to_lowercase();
    if ["thank you.", "thank you", "thanks for watching!", "you", "."].contains(&low.trim()) {
        s.clear();
    }
    s.trim_end_matches(['.', '!']).trim().to_string()
}

fn recorder() -> Result<Child, String> {
    let tries: [(&str, &[&str]); 3] = [
        ("pw-record", &["--rate", "16000", "--channels", "1", "--format", "s16", "-"]),
        ("parecord", &["--raw", "--format=s16le", "--rate=16000", "--channels=1"]),
        ("arecord", &["-q", "-f", "S16_LE", "-r", "16000", "-c", "1", "-t", "raw"]),
    ];
    for (bin, args) in tries {
        if let Ok(c) = Command::new(bin).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
            return Ok(c);
        }
    }
    Err("no recorder found (pw-record / parecord / arecord)".into())
}

pub struct Session {
    child: Child,
    stop: Arc<Mutex<bool>>,
}

impl Session {
    /// Stop recording; the final text arrives on the channel.
    pub fn finish(mut self) {
        *self.stop.lock().unwrap() = true;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn transcribe(ctx: &WhisperContext, pcm: &[i16]) -> Result<String, String> {
    if pcm.len() < RATE / 3 {
        return Ok(String::new()); // under ~0.3 s: nothing said
    }
    let audio: Vec<f32> = pcm.iter().map(|s| *s as f32 / 32768.0).collect();
    let mut state = ctx.create_state().map_err(|e| e.to_string())?;
    let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    p.set_language(Some("en"));
    p.set_n_threads(4);
    p.set_no_context(true);
    p.set_single_segment(true);
    p.set_no_timestamps(true);
    p.set_suppress_blank(true);
    p.set_suppress_nst(true);
    p.set_print_special(false);
    p.set_print_progress(false);
    p.set_print_realtime(false);
    p.set_print_timestamps(false);
    state.full(p, &audio).map_err(|e| e.to_string())?;
    let mut text = String::new();
    for seg in state.as_iter() {
        if let Ok(t) = seg.to_str_lossy() {
            text.push_str(&t);
        }
    }
    Ok(clean(&text))
}

/// Starts listening. Partial text every ~0.8 s, final text after `finish()`.
pub fn start(tx: async_channel::Sender<VoiceMsg>) -> Result<Session, String> {
    let model = model_path();
    if !model.exists() {
        return Err(format!("no speech model yet: it goes in {} (download line is in the setup steps)", model.display()));
    }
    let mut child = recorder()?;
    let mut out = child.stdout.take().ok_or("recorder has no output")?;
    let pcm: Arc<Mutex<Vec<i16>>> = Arc::new(Mutex::new(Vec::with_capacity(RATE * 10)));
    let stop = Arc::new(Mutex::new(false));

    // reader: raw 16-bit mono samples
    {
        let pcm = pcm.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 3200];
            let mut carry: Option<u8> = None;
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut bytes: Vec<u8> = carry.take().into_iter().collect();
                bytes.extend_from_slice(&buf[..n]);
                if bytes.len() % 2 == 1 {
                    carry = bytes.pop();
                }
                let mut p = pcm.lock().unwrap();
                if p.len() < RATE * MAX_SECS {
                    p.extend(bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
                }
            }
        });
    }

    // worker: load model, transcribe as you talk, then once more at the end
    {
        let (pcm, stop) = (pcm.clone(), stop.clone());
        std::thread::spawn(move || {
            whisper_rs::install_logging_hooks(); // keep whisper's logs out of the terminal
            let ctx = match WhisperContext::new_with_params(&model, WhisperContextParameters::default()) {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx.send_blocking(VoiceMsg::Error(format!("speech model failed to load: {e}")));
                    return;
                }
            };
            let mut last_len = 0;
            let mut last_sent = String::new();
            loop {
                let done = *stop.lock().unwrap();
                let snap: Vec<i16> = pcm.lock().unwrap().clone();
                if done {
                    let msg = match transcribe(&ctx, &snap) {
                        Ok(t) => VoiceMsg::Final(t),
                        Err(e) => VoiceMsg::Error(e),
                    };
                    let _ = tx.send_blocking(msg);
                    return; // model dropped here: memory freed
                }
                if snap.len() > last_len + RATE / 2 {
                    last_len = snap.len();
                    let t0 = Instant::now();
                    if let Ok(t) = transcribe(&ctx, &snap) {
                        if t != last_sent {
                            last_sent = t.clone();
                            let _ = tx.send_blocking(VoiceMsg::Partial(t));
                        }
                    }
                    // don't hog the CPU on long dictation
                    std::thread::sleep(Duration::from_millis(800).saturating_sub(t0.elapsed() / 2));
                } else {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
    }
    Ok(Session { child, stop })
}

#[cfg(test)]
mod tests {
    use super::clean;
    #[test]
    fn fillers() {
        assert_eq!(clean(" Um, open the, uh, last download."), "open the, last download");
        assert_eq!(clean("[BLANK_AUDIO]"), "");
        assert_eq!(clean(" Thank you."), "");
        assert_eq!(clean("Move it to Hmm crop umm project"), "Move it to crop project");
        assert_eq!(clean("(keyboard clicking) pull up YouTube"), "pull up YouTube");
    }
}
