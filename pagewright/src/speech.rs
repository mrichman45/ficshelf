//! Read aloud with the computer's own voice.
use std::io::Write;
use std::process::{Child, Command, Stdio};

pub struct Voice(Child);

pub fn start(text: &str) -> Result<Voice, String> {
    #[cfg(windows)]
    let mut tries = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-Command", "[Console]::InputEncoding=[Text.Encoding]::UTF8; Add-Type -AssemblyName System.Speech; (New-Object System.Speech.Synthesis.SpeechSynthesizer).Speak([Console]::In.ReadToEnd())"]).creation_flags(0x0800_0000);
        vec![c]
    };
    #[cfg(not(windows))]
    let mut tries = {
        let mut a = Command::new("espeak-ng");
        a.arg("--stdin");
        let mut b = Command::new("spd-say");
        b.args(["-w", "-e"]);
        vec![a, b]
    };
    for c in &mut tries {
        if let Ok(mut p) = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            let (mut i, t) = (p.stdin.take().unwrap(), text.to_string());
            std::thread::spawn(move || i.write_all(t.as_bytes()));
            return Ok(Voice(p));
        }
    }
    Err(if cfg!(windows) { "No voice is available on this computer.".into() } else { "Reading aloud needs a speech program. On CachyOS or Arch: sudo pacman -S espeak-ng".into() })
}
impl Voice {
    pub fn speaking(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }
}
impl Drop for Voice {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        #[cfg(not(windows))]
        let _ = Command::new("spd-say").arg("-S").stderr(Stdio::null()).status();
    }
}
