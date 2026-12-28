//! Dados de mentira para desenvolver e fotografar a janela no Linux.
use super::*;
pub fn list_mics() -> Vec<Device> {
    vec![Device { id: "a".into(), name: "Microfone (HyperX QuadCast)".into(), is_default: true, wireless: false }, Device { id: "b".into(), name: "Microfone (Webcam C920)".into(), is_default: false, wireless: false }]
}
pub fn list_apps() -> Vec<AppInfo> {
    [("Spotify.exe", "Spotify", true), ("chrome.exe", "Google Chrome", true), ("vlc.exe", "VLC", false)].iter().enumerate().map(|(i, a)| AppInfo { exe: a.0.into(), title: a.1.into(), pid: i as u32 + 10, playing: a.2 }).collect()
}
pub fn listeners(_cable: &str, _mics: &[Device]) -> Vec<Listener> { Vec::new() }
pub fn cable_info() -> CableInfo {
    CableInfo { mic_id: String::new(), installed: std::env::var_os("NO_CABLE").is_none(), mic_name: "CABLE Output (VB-Audio Virtual Cable)".into(), is_default_output: false, only_comm: false, renamed: Some(false), off: None }
}
pub fn rename_cable(_ours: bool) -> bool { false }
pub fn mic_volume_step(_: Option<&str>, _: f32) -> Option<f32> { None }
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask { Play = 1, Preview, StopOne, StopAll, Mute, Filter, Effect, ToggleEffect, Reload, Seek, EffectKey, Profile, Voice, Draw }
pub mod update {
    #[derive(Clone, Debug, PartialEq)]
    pub struct Release { pub version: String }
    pub const AFTER: &str = "--atualizado";
    pub fn check() -> Result<Option<Release>, String> { Ok(None) }
    pub fn install(_: &Release, _: &dyn Fn(f32)) -> Result<(), String> { Err(String::new()) }
    pub fn example() -> Release { Release { version: "9.9.9".into() } }
    pub fn wait_old() {}
}
pub fn seek(_: u32, _: f32) -> bool { false }
pub fn peaks(_: &std::path::Path, _: usize) -> Option<(Vec<f32>, f32)> { None }
pub fn send(_: Ask, _: u32) -> bool { false }
pub fn from_args(_: &[String]) -> bool { false }
pub fn import(_: &std::path::Path, _: u32) -> Option<(String, f32, f32)> { None }
pub fn store(_: &[f32], _: u32) -> Option<(String, f32, f32)> { None }
pub fn loudness(_: &std::path::Path, _: (f32, f32)) -> Option<f32> { None }
pub fn record(_: Option<&str>, _: u32, _: &std::sync::atomic::AtomicBool, _: &dyn Fn(f32, f32)) -> Option<(String, f32, f32)> { None }
pub fn windows_open() -> Vec<(String, String)> { vec![("jogo.exe".into(), "Jogo de exemplo".into())] }
pub fn photo(_: &std::path::Path) -> Option<Vec<u8>> { None }
pub fn set_autostart(_on: bool) {}
pub fn open_after_restart() {}
pub fn open_url(_url: &str) {}
/// Inicia o motor se nao estiver rodando.
pub fn ensure_engine() {}
pub fn end_stuck_engine() {}
pub fn run_engine(_hidden: bool) { crate::ui::run() }
pub fn is_browser(exe: &str) -> bool { exe.eq_ignore_ascii_case("chrome.exe") }
pub fn autostart_enabled() -> bool { false }
