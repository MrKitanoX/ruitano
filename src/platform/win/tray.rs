//! Bandeja, instância única, iniciar com o Windows e abertura da janela.
//!
//! O processo do motor tem uma janela oculta (classe `NitidoBandeja`) com o ícone da bandeja.
//! `WM_CLOSE` nela encerra o motor com tudo limpo: é assim que um instalador deve fechá-lo.
use super::apps::{image_path, OwnedHandle};
use crate::config::Config;
use super::aviso::{Mood, Toast};
use super::sounds::Cmd as Sound;
use crate::dsp::efeitos;
use crate::sons::{Act, Board, Disk, ACTS};
use crate::shared::{self, object_name, Shared, Status};
use std::cell::{Cell, RefCell};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering::*;
use std::time::{Duration, Instant};
use windows::core::{w, BOOL, HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const UI_TITLE: &str = "RUITANO";
pub(super) const MUTEX: &str = "NitidoMotor";
const WM_TRAY: u32 = WM_APP + 1;
const WM_OPEN_UI: u32 = WM_APP + 2;
/// Pedidos da janela, dos atalhos e da linha de comando: `wparam` = `Ask`, `lparam` = número do som ou do efeito.
const WM_ASK: u32 = WM_APP + 3;
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(usize)]
pub enum Ask { Play = 1, Preview, StopOne, StopAll, Mute, Filter, Effect, ToggleEffect, Reload, Seek, /** tecla de um efeito: liga, ou desliga se já é ele */ EffectKey, Profile, /** uma voz montada: liga, ou desliga se já é ela */ Voice, /** um som ao acaso: 0 = de todos, senão a categoria na ordem de `Board::groups` */ Draw }
const HOTKEY: i32 = 0x100;
const TIMER: usize = 1;
/// enquanto a tecla de um efeito está apertada
const TIMER_HOLD: usize = 2;
const CMD_OPEN: usize = 1;
const CMD_FILTER: usize = 2;
const CMD_AUTOSTART: usize = 3;
const CMD_QUIT: usize = 4;
const CMD_MUTE: usize = 5;
const CMD_STOP: usize = 6;
const CMD_EFFECT: usize = 7;
/// daqui para cima: o perfil com este número a mais
const CMD_PROFILE: usize = 1000;

// ---------------------------------------------------------------- instância única

fn class_name() -> HSTRING { HSTRING::from(object_name("NitidoBandeja").replace('\\', ".")) }

/// Mutex do motor. `None` = já existe outro motor vivo. Se o outro morreu, o Windows solta o mutex.
fn acquire_instance(s: &Shared) -> Option<OwnedHandle> {
    unsafe {
        let h = match CreateMutexW(shared::security(), false, &HSTRING::from(object_name(MUTEX))) {
            Ok(h) => OwnedHandle(h),
            Err(_) => return None, // existe, mas de outro nível de privilégio
        };
        // O outro está saindo (Sair e abrir de novo em seguida): espera ele terminar.
        let ms = if s.quit.load(Relaxed) != 0 { 8000 } else { 0 };
        let r = WaitForSingleObject(h.0, ms);
        (r == WAIT_OBJECT_0 || r == WAIT_ABANDONED).then_some(h)
    }
}

/// Entrega um pedido ao motor. Não espera a resposta. `false` = o motor não está aberto.
pub fn send(a: Ask, n: u32) -> bool {
    unsafe { FindWindowW(&class_name(), None).is_ok_and(|h| PostMessageW(Some(h), WM_ASK, WPARAM(a as usize), LPARAM(n as isize)).is_ok()) }
}
/// Pula para `secs` no som que está tocando. O número do som vai embaixo e os milissegundos em cima.
pub fn seek(id: u32, secs: f32) -> bool {
    let n = ((secs.clamp(0., 2e6) * 1000.) as i64) << 32 | id as i64;
    unsafe { FindWindowW(&class_name(), None).is_ok_and(|h| PostMessageW(Some(h), WM_ASK, WPARAM(Ask::Seek as usize), LPARAM(n as isize)).is_ok()) }
}
/// `Ruitano.exe --tocar 3`, para o Stream Deck e outros programas. Devolve `false` se não era um comando destes.
pub fn from_args(args: &[String]) -> bool {
    let Some(v) = parse(args, Board::load) else { return false };
    for (a, n) in v { send(a, n); }
    true
}
/// `None` = nenhum comando destes; lista vazia = era um comando, mas de um som que não existe.
fn parse(args: &[String], board: impl Fn() -> Board) -> Option<Vec<(Ask, u32)>> {
    let next = |i: usize| args.get(i + 1).filter(|a| !a.starts_with("--")).map(String::as_str);
    let (mut any, mut v) = (false, Vec::new());
    for (i, a) in args.iter().enumerate() {
        let (ask, n) = match a.as_str() {
            "--tocar" => match next(i).and_then(|s| board().find(s).map(|p| p.id)) { Some(id) => (Ask::Play, id), None => { any = true; continue } },
            "--perfil" => match next(i).and_then(|s| board().find_profile(s).map(|p| p.id)) { Some(id) => (Ask::Profile, id), None => { any = true; continue } },
            "--voz" => match next(i).and_then(|s| board().find_voice(s).map(|p| p.id)) { Some(id) => (Ask::Voice, id), None => { any = true; continue } },
            "--sortear" => match next(i) { None => (Ask::Draw, 0), Some(g) => match board().find_group(g) { Some(k) => (Ask::Draw, k as u32 + 1), None => { any = true; continue } } },
            "--parar" => (Ask::StopAll, 0),
            "--mudo" => (Ask::Mute, match next(i) { Some("ligar") => 1, Some("desligar") => 2, _ => 0 }),
            "--filtro" => (Ask::Filter, 0),
            "--efeito" => match next(i) { Some(e) => (Ask::Effect, efeitos::index_of(e)), None => (Ask::ToggleEffect, 0) },
            _ => continue,
        };
        any = true;
        v.push((ask, n));
    }
    any.then_some(v)
}

/// Uma voz montada, pela tecla ou pelo Stream Deck: a mesma de novo desliga.
fn pick_voice(c: &mut Config, set: [f32; 5]) {
    let same = c.effect_on && efeitos::index_of(&c.effect) as usize == efeitos::MINE && c.my_voice == set;
    c.effect_on = !same;
    c.effect = efeitos::EFFECTS[efeitos::MINE].0.into();
    c.my_voice = set;
}
/// O perfil que o programa da frente ligou: qual programa, qual perfil e como estava antes.
struct Auto { pid: u32, id: u32, before: crate::config::Settings }
/// O programa da frente: (número do processo, nome do arquivo).
fn in_front() -> Option<(u32, String)> {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)); }
    let p = image_path(pid).filter(|_| pid != 0)?;
    Some((pid, p.rsplit(['\\', '/']).next()?.to_string()))
}
/// Só com a permissão mais fraca: jogos com proteção recusam as outras.
fn alive(pid: u32) -> bool {
    let mut code = 0;
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok().map(OwnedHandle).is_some_and(|h| GetExitCodeProcess(h.0, &mut code).is_ok()) && code == 259 /* ainda aberto */ }
}

/// O efeito depois de um pedido. Desligar guarda qual era, para ligar de novo.
fn pick_effect(c: &mut Config, a: Ask, n: u32) {
    let same = c.effect_on && efeitos::index_of(&c.effect) == n;
    if a == Ask::ToggleEffect { c.effect_on = !c.effect_on && efeitos::index_of(&c.effect) != 0; }
    else if n == 0 || (a == Ask::EffectKey && same) { c.effect_on = false; }
    else if let Some(e) = efeitos::EFFECTS.get(n as usize) { c.effect = e.0.into(); c.effect_on = true; }
}

fn engine_running() -> bool {
    unsafe {
        match OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &HSTRING::from(object_name(MUTEX))) {
            Ok(h) => { drop(OwnedHandle(h)); true }
            Err(e) => e.code() == E_ACCESSDENIED,
        }
    }
}

fn spawn_self(arg: &str) -> std::io::Result<Child> {
    let exe = std::env::current_exe()?;
    let mut c = Command::new(&exe);
    if let Some(d) = exe.parent() { c.current_dir(d); }
    c.arg(arg).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
}

/// Inicia o motor em segundo plano se não houver um. Barata: a janela pode chamar ao abrir e sempre
/// que `engine_beat` parar. Não chamar depois de `Shared::quit` = 1 (o usuário pediu para sair).
pub fn ensure_engine() {
    static LAST: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
    // Uma vez só: cada `open` cria um mapeamento que vive até o fim do processo.
    static SHARED: std::sync::OnceLock<&'static Shared> = std::sync::OnceLock::new();
    if engine_running() && SHARED.get_or_init(shared::open).quit.load(Relaxed) == 0 { return; }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) { return; }
    *last = Some(Instant::now());
    let _ = spawn_self("--hidden");
}

/// O motor está aberto mas travado: encerra à força, para `ensure_engine` abrir outro. O mudo continua valendo.
pub fn end_stuck_engine() {
    unsafe {
        let Ok(h) = FindWindowW(&class_name(), None) else { return };
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let me = std::env::current_exe().ok();
        // Só se for mesmo este programa.
        if pid == 0 || pid == std::process::id() || image_path(pid).map(std::path::PathBuf::from) != me { return; }
        if let Ok(p) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid).map(OwnedHandle) {
            let _ = TerminateProcess(p.0, 1);
            WaitForSingleObject(p.0, 3000);
        }
    }
}

/// Abre no navegador padrão. Só https, para nunca executar outra coisa por engano.
pub fn open_url(u: &str) {
    let ok = u.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://")) && u.len() > 8
        && !u.chars().any(|c| c.is_control() || c.is_whitespace() || c == '"');
    if ok { unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(u), None, None, SW_SHOWNORMAL); } }
}

// ---------------------------------------------------------------- iniciar com o Windows

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const APPROVED: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");

fn run_value() -> HSTRING {
    match std::env::var("NITIDO_INSTANCE") { Ok(v) if !v.is_empty() => format!("Ruitano-{v}").into(), _ => "Ruitano".into() }
}
fn run_command() -> Option<String> { Some(format!("\"{}\" --hidden", std::env::current_exe().ok()?.display())) }

fn write_run() {
    let Some(cmd) = run_command() else { return };
    let v: Vec<u16> = cmd.encode_utf16().chain([0]).collect();
    unsafe { let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN, &run_value(), REG_SZ.0, Some(v.as_ptr() as _), v.len() as u32 * 2); }
}

/// Abre a janela uma vez, na próxima entrada no Windows, para terminar a preparação. O Windows apaga o pedido sozinho.
pub fn open_after_restart() {
    let Ok(exe) = std::env::current_exe() else { return };
    let v: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain([0]).collect();
    unsafe { let _ = RegSetKeyValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\RunOnce"), &run_value(), REG_SZ.0, Some(v.as_ptr() as _), v.len() as u32 * 2); }
}

fn read_run() -> Option<String> {
    let mut buf = [0u16; 1200];
    let mut n = size_of_val(&buf) as u32;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, &run_value(), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as _), Some(&mut n)).ok().ok()?; }
    Some(String::from_utf16_lossy(&buf[..(n as usize / 2).saturating_sub(1)]))
}

/// Liga ou desliga o início com o Windows (só para este usuário). Chamar só por ação do usuário:
/// ligar também desfaz um bloqueio feito no Gerenciador de Tarefas.
pub fn set_autostart(on: bool) {
    unsafe {
        if on { write_run(); } else { let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, &run_value()); }
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED, &run_value());
    }
}

/// Estado real no Windows, incluindo o bloqueio pelo Gerenciador de Tarefas.
pub fn autostart_enabled() -> bool {
    let mut b = [0u8; 12];
    let mut n = b.len() as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, APPROVED, &run_value(), RRF_RT_REG_BINARY, None, Some(b.as_mut_ptr() as _), Some(&mut n)) };
    let blocked = r.is_ok() && b[0] & 1 == 1;
    !blocked && read_run().is_some()
}

/// Se o programa mudou de pasta, conserta o caminho. Não mexe se o caminho gravado ainda existe.
fn repair_autostart() {
    if let Some(old) = read_run() {
        let path = old.trim_start_matches('"').split('"').next().unwrap_or("");
        if !std::path::Path::new(path).exists() { write_run(); }
    }
}

// ---------------------------------------------------------------- janela

/// PID da janela aberta, se o processo ainda existir e for mesmo o RUITANO (PIDs são reciclados).
fn live_ui(s: &Shared) -> Option<u32> {
    let raw = s.ui_alive.load(Acquire);
    let pid = raw.checked_sub(1)?;
    let me = std::env::current_exe().ok()?;
    let same = image_path(pid).is_some_and(|p| std::path::Path::new(&p).file_name().map(|n| n.to_ascii_lowercase()) == me.file_name().map(|n| n.to_ascii_lowercase()));
    let alive = same && unsafe {
        OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok().map(OwnedHandle).is_some_and(|h| WaitForSingleObject(h.0, 0) == WAIT_TIMEOUT)
    };
    if alive { return Some(pid); }
    // Morreu sem avisar: zera para o motor parar de calcular os medidores.
    let _ = s.ui_alive.compare_exchange(raw, 0, AcqRel, Relaxed);
    None
}

fn find_ui_window(pid: u32) -> Option<HWND> {
    struct Find { pid: u32, hwnd: Option<HWND> }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        let f = &mut *(l.0 as *mut Find);
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == f.pid {
            let mut t = [0u16; 64];
            let n = (GetWindowTextW(h, &mut t).max(0) as usize).min(t.len());
            if String::from_utf16_lossy(&t[..n]) == UI_TITLE { f.hwnd = Some(h); return false.into(); }
        }
        true.into()
    }
    let mut f = Find { pid, hwnd: None };
    unsafe { let _ = EnumWindows(Some(each), LPARAM(&mut f as *mut _ as isize)); }
    f.hwnd
}

fn focus(h: HWND) {
    unsafe {
        let _ = ShowWindowAsync(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
        let _ = SetForegroundWindow(h);
    }
}

// ---------------------------------------------------------------- bandeja

struct Tray {
    s: &'static Shared,
    hwnd: Cell<HWND>,
    icon: RefCell<Icon>,
    icon_mute: RefCell<Icon>,
    added: Cell<bool>,
    /// o que a bandeja mostra agora: texto e se é o ícone de mudo
    tip: RefCell<(String, bool)>,
    child: RefCell<Option<Child>>,
    fast: Cell<Option<bool>>,
    taskbar_created: u32,
    menu_open: Cell<bool>,
    engine: RefCell<Option<super::engine::Engine>>,
    board: RefCell<Board>,
    keys: RefCell<Vec<Key>>,
    toast: Toast,
    /// o que a bandeja precisa dos ajustes, relido só quando mudam: (`config_gen`, avisar na tela, trocar de perfil sozinho)
    prefs: Cell<(u32, bool, bool)>,
    auto: RefCell<Option<Auto>>,
    /// tecla de efeito apertada agora
    held: Cell<u32>,
    /// último som sorteado
    drawn: Cell<u32>,
}
/// Um atalho: o que faz, e se o Windows o entregou a nós. O número dele é a posição na lista.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Key { ask: Ask, n: u32, code: u32, ok: bool }

/// Efeito ligado agora.
fn effect_name(s: &Shared) -> Option<&'static str> { let i = s.effect.load(Relaxed) as usize; efeitos::EFFECTS.get(i).filter(|_| i != 0).map(|e| e.1) }
fn face(s: &Shared) -> (String, bool) {
    let t = tip_text(s);
    let runs = matches!(Status::from_u32(s.status.load(Relaxed)), Status::Running | Status::Bypass);
    let muted = s.muted.load(Relaxed) != 0;
    let mut t = t.to_string();
    // Mudo, ninguém ouve o efeito.
    if runs && !muted {
        if s.talk().is_some() { t += ", apertar para falar"; }
        if let Some(e) = effect_name(s) { t += &format!(", efeito {e}"); }
    }
    (t, muted)
}
fn tip_text(s: &Shared) -> &'static str {
    match Status::from_u32(s.status.load(Relaxed)) {
        Status::NoCable => "RUITANO: microfone virtual não encontrado",
        Status::NoMic => "RUITANO: nenhum microfone encontrado",
        Status::MicBlocked => "RUITANO: microfone bloqueado pelo Windows",
        Status::MicBusy => "RUITANO: outro programa está usando o microfone",
        Status::Error => "RUITANO: erro no áudio, tentando de novo",
        _ if s.muted.load(Relaxed) != 0 => "RUITANO: microfone mudo",
        _ if s.enabled.load(Relaxed) == 0 => "RUITANO: filtro desligado",
        Status::Bypass => "RUITANO: filtro desligado",
        Status::Starting => "RUITANO: iniciando…",
        _ if s.other_mic.load(Relaxed) != 0 => "RUITANO: usando outro microfone",
        Status::Running => "RUITANO: filtro ligado",
    }
}

impl Tray {
    /// A tecla de falar, para a thread de áudio ler.
    fn talk(b: &Board) -> u32 { if b.disk == Disk::Unread { shared::NO_KEY } else { b.talk } }
    fn new(s: &'static Shared) -> Self {
        let board = Board::load();
        s.talk_key.store(Self::talk(&board), Relaxed);
        Self {
            s, hwnd: Default::default(), icon: RefCell::new(Icon::load()), icon_mute: RefCell::new(Icon::mute()), added: Cell::new(false), tip: Default::default(), child: RefCell::new(None),
            fast: Cell::new(None), taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }, menu_open: Cell::new(false),
            engine: RefCell::new(None), board: RefCell::new(board), keys: Default::default(),
            toast: Toast::new(), prefs: Cell::new((u32::MAX, true, true)), auto: Default::default(), held: Default::default(), drawn: Default::default(),
        }
    }
    fn prefs(&self) -> (bool, bool) {
        let g = self.s.config_gen.load(Relaxed);
        let p = self.prefs.get();
        if p.0 == g { return (p.1, p.2) }
        let c = Config::load();
        self.prefs.set((g, c.toast, c.auto_profile));
        (c.toast, c.auto_profile)
    }
    /// Com a janela do RUITANO na frente, ela mesma já mostra.
    fn tell(&self, text: &str, mood: Mood) {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)); }
        if self.prefs().0 && !cfg!(test) && self.s.ui_alive.load(Relaxed) != pid.wrapping_add(1) { self.toast.show(text, mood); }
    }
    /// Perfil por programa: liga quando ele vem para a frente e volta ao que era quando ele fecha. Trocar de janela no
    /// meio do jogo não mexe em nada, e uma troca feita à mão vale até o programa fechar.
    fn follow_app(&self) {
        if let Some(a) = self.auto.take() {
            if alive(a.pid) { *self.auto.borrow_mut() = Some(a); } else { return self.leave_app(a) }
        }
        if !self.board.borrow().profiles.iter().any(|p| !p.app.is_empty()) || !self.prefs().1 { return }
        let Some((pid, exe)) = in_front() else { return };
        if self.auto.borrow().as_ref().is_some_and(|a| a.pid == pid) { return }
        let Some(p) = self.board.borrow().profiles.iter().find(|p| p.app.eq_ignore_ascii_case(&exe)).cloned() else { return };
        let old = self.auto.take();
        let before = old.map_or_else(|| Config::load().settings(), |a| a.before);
        *self.auto.borrow_mut() = Some(Auto { pid, id: p.id, before });
        self.wear(&p.set, &p.name, false);
    }
    fn leave_app(&self, a: Auto) {
        let now = Config::load().settings();
        // Mexeu nos ajustes durante o jogo: fica como a pessoa deixou.
        if self.board.borrow().profile(a.id).is_some_and(|p| p.set.same(&now)) && !a.before.same(&now) { self.wear(&a.before, "de antes", true); }
    }
    /// `back`: volta exatamente ao que era, com a voz montada junto.
    fn wear(&self, set: &crate::config::Settings, name: &str, back: bool) {
        let was = self.s.push_talk.load(Relaxed) != 0;
        self.save(|c| { c.wear(set); if back { c.my_voice = set.my_voice; } self.s.apply(c); });
        // O perfil abriu ou fechou o microfone: o mesmo bipe da tecla de mudo avisa.
        if set.push_talk != was && self.s.muted.load(Relaxed) == 0 { self.sound(Sound::Beep(was)); }
        self.tell(&format!("Perfil {name}"), Mood::Info);
        self.update_tip();
    }
    /// Um atalho apertado. Com "só enquanto aperto", o efeito entra agora e sai ao soltar, sem gravar nada.
    fn hot(&self, k: Key) {
        if !matches!(k.ask, Ask::EffectKey | Ask::Voice) || !Config::load().effect_hold { return self.ask(k.ask as usize, k.n) }
        if k.ask == Ask::Voice {
            let Some(set) = self.board.borrow().voice(k.n).map(|v| v.set) else { return };
            for (a, v) in self.s.my_voice.iter().zip(set) { shared::setf(a, v) }
        }
        self.s.effect.store(if k.ask == Ask::Voice { efeitos::MINE as u32 } else { k.n }, Relaxed);
        self.held.set(k.code & 0xFFFF);
        unsafe { SetTimer(Some(self.hwnd.get()), TIMER_HOLD, 25, None); }
    }
    fn hold_tick(&self) {
        if unsafe { GetAsyncKeyState(self.held.get() as i32) } as u16 & 0x8000 != 0 { return }
        unsafe { let _ = KillTimer(Some(self.hwnd.get()), TIMER_HOLD); }
        let c = Config::load();
        for (a, v) in self.s.my_voice.iter().zip(c.my_voice) { shared::setf(a, v) }
        self.s.effect.store(if c.effect_on { efeitos::index_of(&c.effect) } else { 0 }, Relaxed);
    }
    fn data(&self) -> NOTIFYICONDATAW {
        let mut d = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: self.hwnd.get(), uID: 1, ..Default::default() };
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = WM_TRAY;
        let (tip, muted) = &*self.tip.borrow();
        d.hIcon = if *muted { &self.icon_mute } else { &self.icon }.borrow().h;
        for (o, c) in d.szTip[..127].iter_mut().zip(tip.encode_utf16()) { *o = c; }
        d
    }
    /// No logon o Explorer pode não estar pronto: o timer tenta de novo.
    fn add_icon(&self) {
        unsafe {
            self.tip.replace(face(self.s));
            let mut d = self.data();
            let ok = Shell_NotifyIconW(NIM_ADD, &d).as_bool() || Shell_NotifyIconW(NIM_MODIFY, &d).as_bool();
            if ok { d.Anonymous.uVersion = NOTIFYICON_VERSION_4; let _ = Shell_NotifyIconW(NIM_SETVERSION, &d); }
            self.added.set(ok);
        }
    }
    fn remove_icon(&self) {
        if self.added.replace(false) { unsafe { let _ = Shell_NotifyIconW(NIM_DELETE, &self.data()); } }
    }
    fn update_tip(&self) {
        let t = face(self.s);
        if self.added.get() && t != *self.tip.borrow() {
            self.tip.replace(t);
            // Falhou = o Explorer perdeu o ícone; o próximo ciclo recria.
            if !unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.data()) }.as_bool() { self.added.set(false); }
        }
    }
    fn tick(&self) {
        if self.s.quit.load(Relaxed) != 0 { return self.quit(); }
        let mut c = self.child.borrow_mut();
        if c.as_mut().is_some_and(|c| !matches!(c.try_wait(), Ok(None))) { *c = None; }
        let open = live_ui(self.s).is_some() || c.is_some();
        drop(c);
        if !self.added.get() { self.add_icon(); }
        self.update_tip();
        // A lista de sons e teclas estava presa por outro programa quando abrimos.
        if self.board.borrow().disk == Disk::Unread {
            let b = Board::again();
            if b.disk != Disk::Unread { *self.board.borrow_mut() = b; self.bind(); }
        }
        self.retry_keys();
        self.follow_app();
        // Com a janela aberta ela pode pedir para sair; fechada, acorda uma vez a cada 2 s.
        if self.fast.replace(Some(open)) != Some(open) {
            unsafe { SetCoalescableTimer(Some(self.hwnd.get()), TIMER, if open { 500 } else { 2000 }, None, if open { 100 } else { 1000 }); }
        }
    }
    /// Outro usuário assumiu a tela (troca rápida de usuário, área de trabalho remota): solta o microfone.
    /// Dois RUITANOs mandariam a mesma voz duas vezes, fora de compasso, para o mesmo microfone virtual.
    fn session(&self, event: usize) {
        match event {
            WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => drop(self.engine.take()),
            WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT if self.engine.borrow().is_none() && self.s.quit.load(Relaxed) == 0 => {
                *self.engine.borrow_mut() = Some(super::engine::Engine::start(self.s));
            }
            _ => {}
        }
    }
    fn open_ui(&self) {
        let child = self.child.borrow_mut().as_mut().and_then(|c| matches!(c.try_wait(), Ok(None)).then(|| c.id()));
        // Aberta (ou abrindo, sem janela ainda): só traz para a frente.
        if let Some(pid) = live_ui(self.s).or(child) {
            if let Some(h) = find_ui_window(pid) { focus(h); }
            return;
        }
        if let Ok(c) = spawn_self("--ui") {
            unsafe { let _ = AllowSetForegroundWindow(c.id()); }
            *self.child.borrow_mut() = Some(c);
        }
        self.tick();
    }
    fn show_menu(&self, x: i32, y: i32) {
        if self.menu_open.replace(true) { return; }
        unsafe {
            if let Ok(m) = CreatePopupMenu() {
                let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(m, MF_STRING, CMD_OPEN, w!("Abrir o RUITANO"));
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
                let _ = AppendMenuW(m, MF_STRING | check(self.s.enabled.load(Relaxed) != 0), CMD_FILTER, w!("Filtro de ruído"));
                let _ = AppendMenuW(m, MF_STRING | check(self.s.muted.load(Relaxed) != 0), CMD_MUTE, w!("Microfone mudo"));
                if let Some(e) = effect_name(self.s) { let _ = AppendMenuW(m, MF_STRING | MF_CHECKED, CMD_EFFECT, &HSTRING::from(format!("Efeito de voz: {e}"))); }
                if self.s.playing.iter().any(|p| p.load(Relaxed) != 0) { let _ = AppendMenuW(m, MF_STRING, CMD_STOP, w!("Parar os sons")); }
                let b = self.board.borrow();
                if !b.profiles.is_empty() { if let Ok(sub) = CreatePopupMenu() {
                    let now = Config::load().settings();
                    // `WM_COMMAND` só leva 16 bits
                    for p in b.profiles.iter().filter(|p| p.id < 60_000) { let _ = AppendMenuW(sub, MF_STRING | check(p.set.same(&now)), CMD_PROFILE + p.id as usize, &HSTRING::from(p.name.replace('&', "&&"))); }
                    let _ = AppendMenuW(m, MF_POPUP, sub.0 as usize, w!("Perfis"));
                } }
                drop(b);
                let _ = AppendMenuW(m, MF_STRING | check(autostart_enabled()), CMD_AUTOSTART, w!("Iniciar com o Windows"));
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
                let _ = AppendMenuW(m, MF_STRING, CMD_QUIT, w!("Sair"));
                let _ = SetMenuDefaultItem(m, CMD_OPEN as u32, 0);
                let h = self.hwnd.get();
                // Sem isto o menu não fecha ao clicar fora.
                let _ = SetForegroundWindow(h);
                let _ = TrackPopupMenuEx(m, (TPM_RIGHTBUTTON | TPM_BOTTOMALIGN).0 | if GetSystemMetrics(SM_MENUDROPALIGNMENT) != 0 { TPM_RIGHTALIGN.0 } else { 0 }, x, y, h, None);
                let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
                let _ = DestroyMenu(m);
            }
        }
        self.menu_open.set(false);
    }
    fn take_key(&self, i: usize, code: u32) -> bool { unsafe { RegisterHotKey(Some(self.hwnd.get()), HOTKEY + i as i32, HOT_KEY_MODIFIERS(code >> 16) | MOD_NOREPEAT, code & 0xFFFF).is_ok() } }
    /// Teclas globais: valem com qualquer programa ou jogo na frente. As que outro programa já tomou ficam na lista,
    /// para tentar de novo e para a janela avisar.
    fn bind(&self) {
        let (b, mut keys, h) = (self.board.borrow(), self.keys.borrow_mut(), Some(self.hwnd.get()));
        unsafe {
            for i in 0..keys.len() { let _ = UnregisterHotKey(h, HOTKEY + i as i32); }
            keys.clear();
            let acts = b.keys.iter().zip(ACTS).map(|(k, a)| (*k, match a.0 { Act::Mute => Ask::Mute, Act::Stop => Ask::StopAll, Act::Effect => Ask::ToggleEffect, Act::Filter => Ask::Filter }, 0));
            for (k, ask, n) in acts.chain(efeitos::EFFECTS.iter().enumerate().map(|(i, e)| (b.effect_key(e.0), Ask::EffectKey, i as u32))).chain(b.voices.iter().map(|p| (p.key, Ask::Voice, p.id))).chain(b.groups().into_iter().enumerate().map(|(i, g)| (b.group_keys.get(g).copied().unwrap_or(0), Ask::Draw, i as u32 + 1))).chain(b.profiles.iter().map(|p| (p.key, Ask::Profile, p.id))).chain(b.pads.iter().map(|p| (p.key, Ask::Play, p.id))).filter(|k| k.0 != 0) {
                let ok = self.take_key(keys.len(), k);
                keys.push(Key { ask, n, code: k, ok });
            }
            // No jogo, Shift (correr) e Ctrl (agachar) ficam apertados: a tecla sozinha vale com eles também, menos
            // onde a combinação já é de alguém. Ctrl+F4 fecha abas e fica de fora.
            for k in keys.clone().into_iter().filter(|k| k.ok && k.code >> 16 == 0) {
                for m in [4, 2, 6] {
                    let code = m << 16 | k.code;
                    if (k.code == 0x73 && m & 2 != 0) || keys.iter().any(|o| o.code == code) { continue }
                    if self.take_key(keys.len(), code) { keys.push(Key { code, ..k }); }
                }
            }
        }
        self.s.set_keys_bad(keys.iter().filter(|k| !k.ok).map(|k| k.code));
        self.s.talk_key.store(Self::talk(&b), Relaxed);
    }
    /// O outro programa pode ter fechado: tenta as que faltam.
    fn retry_keys(&self) {
        let mut keys = self.keys.borrow_mut();
        let mut got = false;
        for (i, k) in keys.iter_mut().enumerate().filter(|(_, k)| !k.ok) { k.ok = self.take_key(i, k.code); got |= k.ok; }
        if got { self.s.set_keys_bad(keys.iter().filter(|k| !k.ok).map(|k| k.code)); }
    }
    fn sound(&self, c: Sound) { if let Some(e) = &*self.engine.borrow() { e.sound(c) } }
    fn ask(&self, a: usize, n: u32) {
        const A: [Ask; 13] = [Ask::Voice, Ask::Draw, Ask::Profile, Ask::Play, Ask::Preview, Ask::StopOne, Ask::StopAll, Ask::Mute, Ask::Filter, Ask::Effect, Ask::ToggleEffect, Ask::Reload, Ask::EffectKey];
        let Some(a) = A.into_iter().find(|x| *x as usize == a) else { return };
        match a {
            Ask::Play | Ask::Preview => { let p = self.board.borrow().pad(n).cloned(); if let Some(pad) = p { self.sound(Sound::Play { pad, call: a == Ask::Play }) } }
            Ask::StopOne => self.sound(Sound::Stop(Some(n))),
            Ask::StopAll => self.sound(Sound::Stop(None)),
            Ask::Mute => {
                let was = self.s.muted.load(Relaxed) != 0;
                let mute = match n { 1 => true, 2 => false, _ => !was };
                if mute == was { return }
                self.s.muted.store(mute as u32, Relaxed);
                self.sound(Sound::Beep(!mute));
                if mute { self.tell("Microfone mudo", Mood::Off) } else { self.tell("Microfone ligado", Mood::On) }
                self.update_tip();
            }
            Ask::Filter => self.command(CMD_FILTER),
            Ask::Effect | Ask::ToggleEffect | Ask::EffectKey => { self.save(|c| {
                pick_effect(c, a, n);
                self.s.effect.store(if c.effect_on { efeitos::index_of(&c.effect) } else { 0 }, Relaxed);
            }); self.tell(&effect_name(self.s).map_or("Sua voz, sem efeito".into(), |e| format!("Efeito {e}")), Mood::Info) }
            Ask::Voice => {
                let v = self.board.borrow().voice(n).cloned();
                if let Some(v) = v {
                    self.save(|c| { pick_voice(c, v.set); self.s.apply(c); });
                    self.tell(&if self.s.effect.load(Relaxed) != 0 { format!("Voz {}", v.name) } else { "Sua voz, sem efeito".into() }, Mood::Info);
                }
            }
            Ask::Draw => {
                let pad = {
                    let b = self.board.borrow();
                    let g = if n == 0 { Some("") } else { b.groups().get(n as usize - 1).copied() };
                    // o relógio do Windows, embaralhado: basta para um sorteio
                    let r = (unsafe { windows::Win32::System::SystemInformation::GetTickCount64() } as u32).wrapping_mul(0x9E37_79B1) >> 8;
                    g.and_then(|g| b.draw(g, self.drawn.get(), r)).and_then(|id| b.pad(id)).cloned()
                };
                if let Some(pad) = pad { self.drawn.set(pad.id); self.sound(Sound::Play { pad, call: true }) }
            }
            Ask::Profile => {
                let p = self.board.borrow().profile(n).cloned();
                if let Some(p) = p { self.wear(&p.set, &p.name, false); }
            }
            // tem dois números: atendido na mensagem
            Ask::Seek => {}
            Ask::Reload => { *self.board.borrow_mut() = Board::load(); self.bind() }
        }
    }
    fn save(&self, f: impl FnOnce(&mut Config)) {
        let mut c = Config::load();
        f(&mut c);
        if c.save().is_ok() { self.s.config_gen.fetch_add(1, AcqRel); }
    }
    fn command(&self, id: usize) {
        match id {
            CMD_OPEN => self.open_ui(),
            CMD_FILTER => {
                let on = self.s.enabled.load(Relaxed) == 0;
                self.s.enabled.store(on as u32, Relaxed);
                self.save(|c| c.enabled = on);
                self.update_tip();
            }
            CMD_AUTOSTART => {
                set_autostart(!autostart_enabled());
                self.save(|c| c.autostart = autostart_enabled());
            }
            CMD_MUTE => self.ask(Ask::Mute as usize, 0),
            CMD_EFFECT => { self.ask(Ask::ToggleEffect as usize, 0); self.update_tip(); }
            CMD_STOP => self.ask(Ask::StopAll as usize, 0),
            CMD_QUIT => self.quit(),
            _ if id > CMD_PROFILE => self.ask(Ask::Profile as usize, (id - CMD_PROFILE) as u32),
            _ => {}
        }
    }
    /// Encerra tudo: a janela vê `quit` (e recebe WM_CLOSE) e o motor sai do laço de mensagens.
    fn quit(&self) {
        // Fechado com o jogo aberto: na próxima vez, começa com os ajustes de sempre.
        if let Some(a) = self.auto.take() { self.leave_app(a); }
        self.s.quit.store(1, Release);
        unsafe {
            if let Some(h) = live_ui(self.s).and_then(find_ui_window) { let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)); }
            let _ = DestroyWindow(self.hwnd.get());
        }
    }
}

/// Ícone do programa (recurso 1) no tamanho da bandeja; sem ele, o genérico do Windows.
/// Não usar `LoadIconMetric`: só existe na comctl32 v6 e, sem manifesto, o .exe nem abriria.
struct Icon { h: HICON, own: bool }
impl Icon {
    fn size() -> i32 { unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) } }
    /// O mesmo desenho em vermelho, com um risco: dá para ver que está mudo sem abrir a janela, e sem depender só da cor.
    fn mute() -> Self {
        let px = Self::size().clamp(16, 256);
        match unsafe { CreateIconFromResourceEx(&mute_image(px as u32), true, 0x0003_0000, px, px, LR_DEFAULTCOLOR) } { Ok(h) => Self { h, own: true }, Err(_) => Self::load() }
    }
    fn load() -> Self {
        unsafe {
            let px = Self::size();
            let m = GetModuleHandleW(None).unwrap_or_default();
            match LoadImageW(Some(m.into()), PCWSTR(1 as _), IMAGE_ICON, px, px, LR_DEFAULTCOLOR) {
                Ok(h) => Self { h: HICON(h.0), own: true },
                Err(_) => Self { h: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(), own: false },
            }
        }
    }
}
impl Drop for Icon {
    fn drop(&mut self) { if self.own { unsafe { let _ = DestroyIcon(self.h); } } }
}

/// Imagem de ícone (cabeçalho, BGRA de baixo para cima e máscara vazia). As medidas são as de `assets/gerar_icone.py`.
fn mute_image(size: u32) -> Vec<u8> {
    const K: usize = 6;
    let n = size as usize;
    let mut b = Vec::with_capacity(40 + n * n * 5);
    for v in [40u32, size, size * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] { b.extend(v.to_le_bytes()); }
    // distância até um traço de ponta redonda
    let far = |x: f32, y: f32, (ax, ay): (f32, f32), (bx, by): (f32, f32)| {
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
        (x - ax - t * dx).hypot(y - ay - t * dy)
    };
    for y in (0..n).rev() { for x in 0..n {
        let (mut cov, mut ink) = (0, 0);
        for k in 0..K * K {
            let at = |p: usize, s: usize| (p as f32 + (s as f32 + 0.5) / K as f32) / size as f32;
            let (u, v) = (at(x, k % K), at(y, k / K));
            if ((u - 0.5).abs() - 0.27).max(0.).hypot(((v - 0.5).abs() - 0.27).max(0.)) > 0.23 { continue }
            cov += 1;
            let cut = far(u, v, (0.2, 0.2), (0.8, 0.8));
            let glyph = [((0.5, 0.48), (0.5, 0.74)), ((0.26, 0.56), (0.26, 0.66)), ((0.74, 0.56), (0.74, 0.66)), ((0.49, 0.315), (0.625, 0.19))].iter().any(|(a, c)| far(u, v, *a, *c) < 0.0625);
            if cut < 0.06 || (glyph && cut > 0.13) { ink += 1 }
        }
        let mix = |bg: f32| if cov == 0 { 0 } else { (bg + (255. - bg) * ink as f32 / cov as f32).round() as u8 };
        b.extend([mix(38.), mix(38.), mix(214.), (cov * 255 / (K * K)) as u8]);
    } }
    b.extend(vec![0u8; n.div_ceil(32) * 4 * n]);
    b
}

/// Menu escuro quando o Windows está no tema escuro. Funções sem nome público do uxtheme (as mesmas
/// que os navegadores usam); se sumirem, o menu só fica claro.
fn follow_dark_theme(first: bool) {
    unsafe {
        let Ok(m) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        if first {
            if let Some(f) = GetProcAddress(m, PCSTR(135 as _)) {
                std::mem::transmute::<_, unsafe extern "system" fn(i32) -> i32>(f)(1); // SetPreferredAppMode(AllowDark)
            }
        }
        if let Some(f) = GetProcAddress(m, PCSTR(136 as _)) {
            std::mem::transmute::<_, unsafe extern "system" fn()>(f)(); // FlushMenuThemes
        }
        let _ = FreeLibrary(m);
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let t = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Tray;
    if t.is_null() { return DefWindowProcW(h, msg, wp, lp); }
    let t = &*t;
    match msg {
        WM_TRAY => match lp.0 as u32 & 0xFFFF {
            NIN_SELECT | NIN_KEYSELECT => t.open_ui(),
            WM_CONTEXTMENU => t.show_menu(wp.0 as u16 as i16 as i32, (wp.0 >> 16) as u16 as i16 as i32),
            _ => {}
        },
        WM_OPEN_UI => t.open_ui(),
        WM_ASK if wp.0 == Ask::Seek as usize => t.sound(Sound::Seek(lp.0 as u32, (lp.0 as i64 >> 32) as f32 / 1000.)),
        WM_ASK => t.ask(wp.0, lp.0 as u32),
        WM_HOTKEY => { let k = t.keys.borrow().get((wp.0 as i32 - HOTKEY) as usize).copied(); if let Some(k) = k { t.hot(k) } }
        WM_COMMAND => t.command(wp.0 & 0xFFFF),
        WM_TIMER if wp.0 == TIMER_HOLD => t.hold_tick(),
        WM_TIMER => t.tick(),
        WM_CLOSE => t.quit(),
        WM_QUERYENDSESSION => return LRESULT(1),
        WM_ENDSESSION => { if wp.0 != 0 { t.quit(); } }
        WM_WTSSESSION_CHANGE => t.session(wp.0),
        WM_SETTINGCHANGE => follow_dark_theme(false),
        WM_DPICHANGED | WM_DISPLAYCHANGE => {
            let old = (t.icon.replace(Icon::load()), t.icon_mute.replace(Icon::mute()));
            if t.added.get() { let _ = Shell_NotifyIconW(NIM_MODIFY, &t.data()); }
            drop(old); // só depois de a bandeja trocar
        }
        WM_DESTROY => { t.remove_icon(); PostQuitMessage(0); }
        m if m == t.taskbar_created => { t.added.set(false); t.add_icon(); } // o Explorer reiniciou
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    LRESULT(0)
}

// WM_WTSSESSION_CHANGE: conectar e desconectar a tela. Bloquear a tela (7) não para nada: a call continua.
const WTS_CONSOLE_CONNECT: usize = 1;
const WTS_CONSOLE_DISCONNECT: usize = 2;
const WTS_REMOTE_CONNECT: usize = 3;
const WTS_REMOTE_DISCONNECT: usize = 4;
windows_core::link!("wtsapi32.dll" "system" fn WTSRegisterSessionNotification(h: HWND, flags: u32) -> i32);

const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

/// Segunda abertura: pede ao motor vivo que abra a janela, para nunca haver duas.
fn ask_open_ui(s: &Shared) {
    unsafe {
        for _ in 0..50 {
            if let Ok(h) = FindWindowW(&class_name(), None) {
                let mut pid = 0;
                GetWindowThreadProcessId(h, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                if PostMessageW(Some(h), WM_OPEN_UI, WPARAM(0), LPARAM(0)).is_ok() { return; }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    if live_ui(s).is_none() { let _ = spawn_self("--ui"); }
}

/// O motor anterior caiu? Ele já contou quadros e ninguém pediu para sair. Quem estava mudo tem que continuar mudo:
/// o microfone não pode abrir sozinho no meio da call. (Sem a janela aberta a memória some com ele, e volta zerada.)
fn fell(s: &Shared) -> bool { s.quit.load(Acquire) == 0 && s.engine_beat.load(Relaxed) != 0 }

/// Processo do motor: áudio + bandeja. Volta quando o usuário sai (ou já havia outro motor).
pub fn run_engine(hidden: bool) {
    let s = shared::open();
    let Some(_instance) = acquire_instance(s) else {
        if !hidden { ask_open_ui(s); }
        return;
    };
    let back = fell(s);
    s.quit.store(0, Release);
    super::update::clean();
    s.status.store(Status::Starting as u32, Relaxed);
    // Sem saber as escolhas (apertar para falar, por exemplo), o microfone começa fechado e o ícone mostra.
    if Config::lost() { s.muted.store(1, Relaxed); } else if !back { s.muted.store(0, Relaxed); }
    repair_autostart();
    crate::copia::before_update();
    let mut cfg = Config::load();
    if cfg.autostart != autostart_enabled() { cfg.autostart = !cfg.autostart; if !Config::lost() { let _ = cfg.save(); } }
    s.apply(&cfg);
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        follow_dark_theme(true);
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let class = class_name();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst, lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() });
        let tray = Box::new(Tray::new(s));
        // Janela comum (oculta), não message-only: essas não recebem o aviso TaskbarCreated.
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, &class, None, WS_POPUP, 0, 0, 0, 0, None, None, Some(hinst), None);
        *tray.engine.borrow_mut() = Some(super::engine::Engine::start(s));
        if let Ok(hwnd) = hwnd {
            tray.hwnd.set(hwnd);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, &*tray as *const Tray as isize);
            // Rodando como administrador, o Explorer comum ainda precisa conseguir avisar.
            for m in [tray.taskbar_created, WM_TRAY, WM_OPEN_UI, WM_ASK] { let _ = ChangeWindowMessageFilterEx(hwnd, m, MSGFLT_ALLOW, None); }
            WTSRegisterSessionNotification(hwnd, 0 /* só esta sessão */);
            tray.bind();
            tray.tick();
            if !hidden { tray.open_ui(); }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 { DispatchMessageW(&msg); }
        } else {
            // Sem bandeja (não deveria acontecer): o áudio continua e a janela controla.
            if !hidden { let _ = spawn_self("--ui"); }
            while s.quit.load(Relaxed) == 0 { std::thread::sleep(Duration::from_secs(1)); }
        }
        // Um driver travado não pode deixar um processo fantasma segurando o microfone.
        std::thread::spawn(|| { std::thread::sleep(Duration::from_secs(5)); std::process::exit(0) });
        drop(tray.engine.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn autostart_ida_e_volta() {
        // Só com valor próprio de teste: nunca toca no "Ruitano" real.
        if std::env::var("NITIDO_INSTANCE").unwrap_or_default().is_empty() { return; }
        set_autostart(true);
        let (on, v) = (autostart_enabled(), read_run());
        set_autostart(false);
        assert!(on && !autostart_enabled());
        assert_eq!(v, run_command());
        assert!(v.unwrap().starts_with('"'));
    }
    #[test]
    fn bandeja_mostra_mudo_e_efeito() {
        let s: Box<Shared> = Box::new(unsafe { std::mem::zeroed() });
        s.enabled.store(1, Relaxed);
        s.status.store(Status::Running as u32, Relaxed);
        assert_eq!(face(&s), ("RUITANO: filtro ligado".into(), false));
        s.effect.store(5, Relaxed);
        assert_eq!(face(&s), ("RUITANO: filtro ligado, efeito Robô".into(), false));
        s.push_talk.store(1, Relaxed);
        s.talk_key.store(0x56, Relaxed);
        assert_eq!(face(&s).0, "RUITANO: filtro ligado, apertar para falar, efeito Robô");
        s.muted.store(1, Relaxed);
        assert_eq!(face(&s), ("RUITANO: microfone mudo".into(), true));
        for px in [16u32, 20, 24, 32, 48] {
            let b = mute_image(px);
            let at = |x: u32, y: u32| { let i = 40 + ((px - 1 - y) * px + x) as usize * 4; [b[i + 2], b[i + 1], b[i], b[i + 3]] };
            assert_eq!(at(0, 0)[3], 0, "canto transparente");
            assert_eq!(at(px / 2, 1)[3], 255);
            assert!(at(px / 2, 1)[0] > 200 && at(px / 2, 1)[1] < 60, "fundo vermelho");
            assert!(at(px / 4, px / 4)[1] > 150, "risco branco");
        }
        let i = Icon::mute();
        assert!(i.own && !i.h.is_invalid(), "o Windows aceitou o desenho");
    }
    #[test]
    fn mudo_so_se_mantem_depois_de_queda() {
        let s: Box<Shared> = Box::new(unsafe { std::mem::zeroed() });
        assert!(!fell(&s), "primeira abertura");
        s.engine_beat.store(9, Relaxed);
        assert!(fell(&s), "caiu com a janela aberta");
        s.quit.store(1, Relaxed);
        assert!(!fell(&s), "saiu porque pediram");
    }
    /// Tecla tomada por outro programa: a janela fica sabendo, e ela volta quando o outro solta.
    #[test]
    fn tecla_tomada_avisa_e_volta() {
        let s: &'static Shared = Box::leak(Box::new(unsafe { std::mem::zeroed() }));
        let t = Tray::new(s);
        // Ctrl+Alt+Shift+F23 e F24: ninguém usa. "O outro programa" é um registro com número diferente.
        let (a, b) = (0x7_0086u32, 0x7_0087u32);
        let other = |k: u32| unsafe { RegisterHotKey(None, 1, HOT_KEY_MODIFIERS(k >> 16) | MOD_NOREPEAT, k & 0xFFFF) };
        other(a).unwrap();
        *t.board.borrow_mut() = Board { keys: [a, b, 0, 0], ..Default::default() };
        t.bind();
        assert!(s.key_bad(a) && !s.key_bad(b) && !s.key_bad(0));
        assert!(t.keys.borrow()[1].ok && t.keys.borrow()[1].ask == Ask::StopAll, "a que falhou não troca a ordem das outras");
        t.retry_keys();
        assert!(s.key_bad(a));
        unsafe { UnregisterHotKey(None, 1).unwrap(); }
        t.retry_keys();
        assert!(!s.key_bad(a) && t.keys.borrow()[0].ok);
        t.board.borrow_mut().keys = [0; 4];
        t.bind();
        assert!(t.keys.borrow().is_empty());
    }
    #[test]
    fn tecla_de_cada_efeito() {
        let mut c = Config::default();
        let mut go = |a, n| { pick_effect(&mut c, a, n); if c.effect_on { efeitos::index_of(&c.effect) } else { 0 } };
        assert_eq!((go(Ask::EffectKey, 5), go(Ask::EffectKey, 2), go(Ask::EffectKey, 2), go(Ask::EffectKey, 2)), (5, 2, 0, 2), "liga, troca, desliga, liga");
        assert_eq!((go(Ask::Effect, 2), go(Ask::ToggleEffect, 0), go(Ask::ToggleEffect, 0), go(Ask::Effect, 0), go(Ask::Effect, 99)), (2, 0, 2, 0, 0));
    }
    #[test]
    fn tecla_de_uma_voz() {
        let mut c = Config { effect: "robo".into(), effect_on: true, ..Default::default() };
        let (a, b) = ([1., 0., 0., 0., 0.], [2., 0., 0., 0., 0.]);
        let mut go = |v| { pick_voice(&mut c, v); (c.effect_on, c.effect == "minha", c.my_voice[0]) };
        assert_eq!((go(a), go(b), go(b), go(b)), ((true, true, 1.), (true, true, 2.), (false, true, 2.), (true, true, 2.)));
    }
    #[test]
    fn comandos_do_stream_deck() {
        let b = || Board { voices: vec![crate::sons::Voice { id: 3, name: "Vovó".into(), ..Default::default() }], pads: vec![crate::sons::Pad { id: 7, name: "Minha Buzina".into(), group: "Memes".into(), ..Default::default() }], ..Default::default() };
        let p = |a: &[&str]| parse(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), b);
        assert_eq!((p(&["--ui"]), p(&["--hidden"]), p(&[])), (None, None, None));
        assert_eq!(p(&["--tocar", "7"]), Some(vec![(Ask::Play, 7)]));
        assert_eq!(p(&["--tocar", "minha buzina"]), Some(vec![(Ask::Play, 7)]));
        assert_eq!((p(&["--tocar", "outra"]), p(&["--tocar"])), (Some(vec![]), Some(vec![])));
        assert_eq!(p(&["--mudo", "--parar"]), Some(vec![(Ask::Mute, 0), (Ask::StopAll, 0)]));
        assert_eq!((p(&["--mudo", "ligar"]), p(&["--mudo", "desligar"]), p(&["--voz", "vovo"]), p(&["--voz"])), (Some(vec![(Ask::Mute, 1)]), Some(vec![(Ask::Mute, 2)]), Some(vec![(Ask::Voice, 3)]), Some(vec![])));
        assert_eq!((p(&["--sortear"]), p(&["--sortear", "memes"]), p(&["--sortear", "outra"])), (Some(vec![(Ask::Draw, 0)]), Some(vec![(Ask::Draw, 1)]), Some(vec![])));
        assert_eq!((p(&["--efeito", "robo"]), p(&["--efeito"]), p(&["--filtro"])), (Some(vec![(Ask::Effect, 5)]), Some(vec![(Ask::ToggleEffect, 0)]), Some(vec![(Ask::Filter, 0)])));
        for (_, _, c) in ACTS { assert_eq!(p(&[c]).unwrap().len(), 1, "{c}"); }
    }
    /// Linha de comando, atalho global e recarga, pela janela de mensagens de verdade. Sem motor de áudio.
    #[test]
    #[ignore = "registra uma tecla global de verdade"]
    fn comandos_e_atalhos() {
        if std::env::var("NITIDO_INSTANCE").unwrap_or_default().is_empty() { return; }
        let s = shared::open();
        let k = 0x7_0086; // Ctrl + Alt + Shift + F23
        let jogo = Config { effect: "minha".into(), effect_on: true, my_voice: [3., 0., 0., 0., 0.5], push_talk: true, ..Default::default() }.settings();
        Board { keys: [k, 0, 0, 0], talk: 0xE8, profiles: vec![crate::sons::Profile { id: 4, name: "Jogo".into(), set: jogo.clone(), ..Default::default() }], ..Default::default() }.save().unwrap();
        unsafe {
            let class = class_name();
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() });
            let t = Box::new(Tray::new(s));
            let h = CreateWindowExW(WS_EX_TOOLWINDOW, &class, None, WS_POPUP, 0, 0, 0, 0, None, None, None, None).unwrap();
            t.hwnd.set(h);
            SetWindowLongPtrW(h, GWLP_USERDATA, &*t as *const Tray as isize);
            t.bind();
            assert_eq!(t.keys.borrow().iter().map(|k| (k.ask, k.n)).collect::<Vec<_>>(), [(Ask::Mute, 0)]);
            assert!(RegisterHotKey(None, 1, HOT_KEY_MODIFIERS(k >> 16), k & 0xFFFF).is_err(), "a tecla e nossa");
            let pump = || { let mut m = MSG::default(); while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&m); } };
            let run = |a: &[&str]| { let r = from_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>()); pump(); r };
            let v = |a: &std::sync::atomic::AtomicU32| a.load(Relaxed);
            assert!(!run(&["--ui"]) && !run(&["--hidden"]));
            assert!(run(&["--mudo"]) && v(&s.muted) == 1);
            PostMessageW(Some(h), WM_HOTKEY, WPARAM(HOTKEY as usize), LPARAM(0)).unwrap();
            pump();
            assert_eq!(v(&s.muted), 0, "atalho");
            assert!(run(&["--efeito", "robo"]) && v(&s.effect) == 5 && Config::load().effect_on);
            run(&["--efeito"]);
            assert_eq!((v(&s.effect), Config::load().effect), (0, "robo".to_string()));
            run(&["--efeito"]);
            assert_eq!(v(&s.effect), 5, "liga de novo o mesmo");
            run(&["--efeito", "nenhum"]);
            assert_eq!(v(&s.effect), 0);
            let r = |n| { send(Ask::EffectKey, n); pump(); v(&s.effect) };
            assert_eq!((r(5), r(2), r(2), r(2)), (5, 2, 0, 2), "a tecla liga, troca e desliga");
            let on = v(&s.enabled);
            run(&["--filtro"]);
            assert_ne!(v(&s.enabled), on);
            assert_eq!((v(&s.talk_key), s.talk()), (0xE8, None));
            Config { mic_id: Some("meu".into()), ..Config::load() }.save().unwrap();
            assert!(run(&["--perfil", "jogo"]) && run(&["--perfil", "nenhum desses"]));
            let c = Config::load();
            assert_eq!((c.settings() == jogo, c.mic_id.as_deref(), v(&s.effect), s.mine()[0], s.talk()), (true, Some("meu"), 18, 3., Some(0xE8)), "perfil");
            t.command(CMD_PROFILE + 4);
            assert!(run(&["--mudo", "ligar"]) && v(&s.muted) == 1 && run(&["--mudo", "ligar"]) && v(&s.muted) == 1);
            assert!(run(&["--mudo", "desligar"]) && v(&s.muted) == 0);
            // perfil do programa da frente (este teste faz de conta que ja o viu) volta ao que era quando ele fecha
            let before = Config { intensity: 0.33, ..Default::default() }.settings();
            t.auto.replace(Some(Auto { pid: u32::MAX, id: 4, before: before.clone() }));
            t.follow_app();
            assert!(t.auto.borrow().is_none() && Config::load().settings() == before);
            assert!(run(&["--tocar", "nao existe"]) && run(&["--parar"]));
            Board::default().save().unwrap();
            send(Ask::Reload, 0);
            pump();
            assert!(t.keys.borrow().is_empty() && RegisterHotKey(None, 1, HOT_KEY_MODIFIERS(k >> 16), k & 0xFFFF).is_ok(), "solta a tecla");
            let _ = UnregisterHotKey(None, 1);
            SetWindowLongPtrW(h, GWLP_USERDATA, 0);
            let _ = DestroyWindow(h);
            t.child.take();
        }
    }
    #[test]
    fn dica_cabe_no_limite() {
        for st in 0..8 {
            let s: Shared = unsafe { std::mem::zeroed() };
            s.status.store(st, Relaxed);
            assert!(tip_text(&s).encode_utf16().count() < 128);
        }
    }
}
