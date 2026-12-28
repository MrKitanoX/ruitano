//! O RUITANO em execução: pedir para sair, esperar e abrir de novo.
use crate::{Error, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::{Diagnostics::ToolHelp::*, Memory::*, Threading::*};

// Espelho de src/shared.rs do RUITANO: `magic` é o 1º campo e `quit` o 8º (todos u32).
pub const MAGIC: u32 = 0x4E49_5432;
pub const QUIT_INDEX: usize = 7;
pub const SHARED_NAME: &str = "Local\\NitidoShared3";
pub const EXE: &str = "Ruitano.exe";

struct Shared { view: MEMORY_MAPPED_VIEW_ADDRESS, map: windows::Win32::Foundation::HANDLE }
impl Shared {
    fn open(name: &str) -> Option<Self> {
        unsafe {
            let map = OpenFileMappingW((FILE_MAP_READ | FILE_MAP_WRITE).0, false, &HSTRING::from(name)).ok()?;
            let view = MapViewOfFile(map, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, (QUIT_INDEX + 1) * 4);
            if view.Value.is_null() { let _ = CloseHandle(map); return None; }
            let s = Self { view, map };
            (s.at(0).load(SeqCst) == MAGIC).then_some(s)
        }
    }
    fn at(&self, i: usize) -> &AtomicU32 { unsafe { &*(self.view.Value as *const AtomicU32).add(i) } }
}
impl Drop for Shared { fn drop(&mut self) { unsafe { let _ = UnmapViewOfFile(self.view); let _ = CloseHandle(self.map); } } }

/// Caminhos de todos os Ruitano.exe em execução (vazio = caminho que não deu para ler).
fn running() -> Vec<PathBuf> {
    let mut v = Vec::new();
    unsafe {
        let Ok(s) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return v };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(s, &mut e).is_ok();
        while ok {
            let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(260);
            if String::from_utf16_lossy(&e.szExeFile[..n]).eq_ignore_ascii_case(EXE) {
                let mut path = PathBuf::new();
                if let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID) {
                    let (mut b, mut n) = ([0u16; 1024], 1024);
                    if QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n).is_ok() { path = String::from_utf16_lossy(&b[..n as usize]).into(); }
                    let _ = CloseHandle(p);
                }
                v.push(path);
            }
            ok = Process32NextW(s, &mut e).is_ok();
        }
        let _ = CloseHandle(s);
    }
    v
}

fn same(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.into()).to_string_lossy().to_lowercase();
    n(a) == n(b)
}

/// Pede ao RUITANO para sair (Shared.quit) e espera. Nunca encerra à força: se não sair, devolve erro.
/// Devolve true se ele estava aberto.
pub fn close(shared: &str, exe: &Path, wait: Duration) -> Result<bool> {
    let s = Shared::open(shared);
    let mine = || running().iter().any(|p| same(p, exe));
    let was = mine();
    if let Some(s) = &s { s.at(QUIT_INDEX).store(1, SeqCst); }
    let end = Instant::now() + wait;
    // Um RUITANO aberto de outra pasta também recebe o pedido, mas não impede a instalação.
    while mine() || (s.is_some() && !running().is_empty()) {
        if Instant::now() >= end {
            if !mine() { break; }
            if let Some(s) = &s { s.at(QUIT_INDEX).store(0, SeqCst); }
            return Err(Error("O RUITANO continua aberto. Clique com o botão direito no ícone dele, perto do relógio, escolha Sair e tente de novo.".into()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(was || s.is_some())
}

/// O VB-CABLE continua no PC depois de o RUITANO sair: volta ao nome dele. Só este programa sabe trocar.
pub fn restore_cable_name(exe: &Path) {
    let Ok(mut c) = std::process::Command::new(exe).arg("--nome-original").spawn() else { return };
    let end = Instant::now() + Duration::from_secs(8);
    while Instant::now() < end { if !matches!(c.try_wait(), Ok(None)) { return } std::thread::sleep(Duration::from_millis(50)); }
    let _ = c.kill();
}

/// Abre pelo Explorer, para o RUITANO não herdar os privilégios de administrador do instalador.
pub fn launch(exe: &Path) {
    let explorer = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into()).join("explorer.exe");
    let _ = std::process::Command::new(explorer).arg(exe).spawn();
}
