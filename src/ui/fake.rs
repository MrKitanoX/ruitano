//! Dados de mentira para desenvolver e fotografar a janela: NITIDO_FAKE=<cenario>. Nao toca na config nem no motor.
//! Cenarios: 1, cabo-original, off, app, app-cable, browser, cable, blocked, nomic, mute, stopped, comm, silent, silent-cable, teste1 a teste4 (etapa parada), teste1-cable, sons, sons-toca, sons-tecla (atalho tomado), sons-efeito, call, calls, call-direto, ocupado, mudo, efeito. NITIDO_TAB=0 a 5. NITIDO_THEME=light|dark, NITIDO_ZOOM=1.5.
use super::state::Lists;
use crate::{config::Config, platform::*, shared::{setf, Shared, Status}};
use crate::sons::{Board, Pad, PHOTO};
use std::sync::atomic::Ordering::Relaxed;

#[derive(Clone)]
pub struct Fake(String);
impl Fake {
    pub fn from_env() -> Option<Self> { std::env::var("NITIDO_FAKE").ok().filter(|v| !v.is_empty() && v != "0").map(Self) }
    fn is(&self, s: &str) -> bool { self.0 == s }
    fn no_cable(&self) -> bool { self.0.ends_with("cable") }
    pub fn testing(&self) -> bool { self.0.starts_with("teste") && self.0.len() > 5 }
    pub fn config(&self) -> Config {
        // salvar em modo de mentira vai para uma pasta temporaria
        std::env::set_var("APPDATA", std::env::temp_dir().join("nitido-fake"));
        let br = self.is("browser"); let app = self.0.starts_with("app");
        let var = |n: &str| std::env::var(n).unwrap_or_default();
        Config { setup_done: !self.0.starts_with("inicio"), theme: match var("NITIDO_THEME").as_str() { "light" => "claro", "dark" => "escuro", _ => "auto" }.into(), zoom: var("NITIDO_ZOOM").parse().unwrap_or(1.0), accent: match var("NITIDO_COR") { c if c.is_empty() => "roxo".into(), c => c }, compact: self.is("pequena"), push_talk: self.is("falar"), auto_volume: self.is("auto"), my_voice: if self.is("minha") { [3.5, -2.0, 0.0, 0.25, 0.1] } else { [0.0; 5] }, tone: if self.is("timbre") || self.testing() { "locutor" } else { "natural" }.into(), tone_low: if self.is("timbre") { 7.5 } else if self.testing() { 5.0 } else { 0.0 }, tone_clear: if self.is("timbre") || self.testing() { 3.0 } else { 0.0 }, tone_air: if self.is("timbre") || self.testing() { 4.0 } else { 0.0 }, voice_volume: if app { 2.5 } else { 1.0 }, effect: if self.is("minha") { "minha" } else { "robo" }.into(), effect_on: self.is("efeito") || self.is("minha") || self.is("sons-toca"), enabled: !self.is("off"), app_audio: app || br, app_exe: (app || br).then(|| if br { "chrome.exe" } else { "Spotify.exe" }.into()), ..Default::default() }
    }
    pub fn board(&self) -> Board {
        if !self.0.starts_with("sons") {
            let now = self.config();
            let p = |id, name: &str, key, set| crate::sons::Profile { id, name: name.into(), key, set, ..Default::default() };
            let profiles = if self.is("perfis") { vec![p(1, "Jogo", 0x7A, now.settings()), p(2, "Reunião", 0, Config { auto_volume: true, tone: "clara".into(), intensity: 0.9, echo_cancel: true, ..now }.settings())] } else { vec![] };
            return Board { talk: if self.is("falar") { 0x05 } else { 0 }, profiles, ..Default::default() };
        }
        // uma foto de exemplo: por do sol em degrade
        let px: Vec<u8> = (0..PHOTO * PHOTO).flat_map(|i| { let (x, y) = ((i % PHOTO) as f32 / PHOTO as f32 - 0.5, (i / PHOTO) as f32 / PHOTO as f32); if x * x + (y - 0.55) * (y - 0.55) < 0.05 { [255, 236, 170, 255] } else { [(250.0 - 120.0 * y) as u8, (120.0 - 60.0 * y) as u8, (90.0 + 90.0 * y) as u8, 255] } }).collect();
        let _ = std::fs::create_dir_all(crate::sons::dir());
        let _ = std::fs::write(crate::sons::dir().join("foto-1.rgba"), px);
        let names = [("Buzina", 2.4, 0x7C), ("Risada de fundo", 5.0, 0x2_0070), ("Por do sol, música inteira", 184.0, 0), ("Aplausos", 7.0, 0), ("Tambores", 3.0, 0)];
        Board { next_id: 9, keys: [0x7D, 0, 0x3_0045, 0], effect_keys: [("robo".to_string(), 0x7E), ("monstro".to_string(), 0x7F)].into(), pads: names.into_iter().enumerate().map(|(i, n)| Pad { fav: i == 3, id: i as u32 + 1, name: n.0.into(), secs: n.1, key: n.2, file: "x.wav".into(), start: if i == 2 { 42.0 } else { 0.0 }, end: if i == 2 { 95.0 } else { 0.0 }, photo: (i == 2).then(|| "foto-1.rgba".into()), group: ["Memes", "Memes", "Fundo", "", "Memes"][i].into(), back: i == 2, ..Default::default() }).collect(), ..Default::default() }
    }
    pub fn lists(&self) -> Lists {
        let mics = if self.is("nomic") { vec![] } else { vec![
            Device { id: "a".into(), name: "Microfone (HyperX QuadCast S)".into(), is_default: true, wireless: self.is("semfio") },
            Device { id: "b".into(), name: "Microfone (HD Pro Webcam C920)".into(), is_default: false, wireless: false },
            Device { id: "c".into(), name: "Conjunto de microfones (Tecnologia Intel Smart Sound para microfones digitais)".into(), is_default: false, wireless: false },
        ] };
        let apps = [("Spotify.exe", "Spotify", true), ("chrome.exe", "Google Chrome", true), ("vlc.exe", "VLC media player", false)]
            .iter().enumerate().map(|(i, a)| AppInfo { exe: a.0.into(), title: a.1.into(), pid: i as u32 + 10, playing: a.2 }).collect();
        Lists { open: windows_open(), ready: true, apps_ready: true, autostart: false, mics, apps, blocked: self.is("blocked"),
            ears: match self.0.as_str() { "call" | "inicio-fim" => vec![Listener { title: "Discord".into(), clean: true }], "calls" => ["Discord", "Google Chrome", "OBS Studio"].map(|t| Listener { title: t.into(), clean: true }).into(), "call-direto" => vec![Listener { title: "Discord".into(), clean: false }], _ => vec![] },
            cable: Some(CableInfo { mic_id: String::new(), installed: !self.no_cable(), renamed: Some(!self.is("cabo-original")), mic_name: if self.is("cabo-original") { "CABLE Output (VB-Audio Virtual Cable)" } else { "RUITANO Microfone (VB-Audio Virtual Cable)" }.into(), is_default_output: self.is("mute") || self.is("comm"), only_comm: self.is("comm"), off: self.0.starts_with("offcable").then(|| ("RUITANO Entrada".into(), true)) }) }
    }
    pub fn feed(self, sh: &'static Shared) {
        let st = match self.0.as_str() { _ if self.no_cable() => Status::NoCable, "off" => Status::Bypass, "blocked" => Status::MicBlocked, "nomic" => Status::NoMic, "ocupado" => Status::MicBusy, _ => Status::Running };
        sh.status.store(st as u32, Relaxed);
        setf(&sh.load, 0.5);
        if self.0.starts_with("app") || self.is("browser") { sh.app_state.store(2, Relaxed); }
        if self.is("falar") { sh.talk_key.store(0x05, Relaxed); }
        if self.is("estoura") { std::thread::spawn(move || loop { sh.clipped.fetch_add(2, Relaxed); std::thread::sleep(std::time::Duration::from_millis(50)); }); }
        if self.is("mudo") { sh.muted.store(1, Relaxed); }
        if self.is("sons-tecla") { sh.keys_bad[0].store(0x7D, Relaxed); }
        if self.is("sons-toca") { sh.playing[0].store(3, Relaxed); sh.playing_at[0].store(700, Relaxed); }
        if self.is("stopped") { return; }
        let (silent, ajuste) = (self.0.starts_with("silent"), self.is("ajuste")); // "ajuste": quieto e depois voz baixa
        if self.testing() { // etapa congelada para fotografar
            sh.test_state.store(self.0.as_bytes()[5] as u32 - b'0' as u32, Relaxed);
            setf(&sh.test_progress, 0.6);
        }
        std::thread::spawn(move || for i in 0u32.. {
            let t = i as f32 * 0.05;
            let h = |k: f32| ((i as f32 * k).sin() * 43758.5).fract().abs();
            let frase = ((t * 1.3).sin() + 0.6 * (t * 2.9 + 1.0).sin() + 0.5).clamp(0.0, 1.0);
            let word = frase * (0.12 + 0.88 * (t * 9.0).sin().abs() * h(12.99));
            let noise = 0.005 + 0.012 * h(91.7);
            let (voz, ruido) = if silent { (0.0, 0.0) } else if ajuste { (if i > 115 { 0.03 * word } else { 0.0 }, noise * 0.12) } else { (0.13 * word, noise) };
            setf(&sh.mic_level, voz + ruido);
            setf(&sh.out_level, if sh.enabled.load(Relaxed) != 0 { voz } else { voz + ruido });
            sh.engine_beat.fetch_add(5, Relaxed);
            std::thread::sleep(std::time::Duration::from_millis(50));
        });
    }
}
