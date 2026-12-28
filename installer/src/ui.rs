//! Janela do instalador: Win32 + Direct2D, sem dependências além do Windows. O trabalho roda em outra thread.
use crate::{app, driver::Outcome, install::{self, Ctx, Failure, Installed, Removed}, Result, VERSION};
use std::cell::RefCell;
use std::sync::{atomic::{AtomicU8, Ordering::Relaxed}, mpsc, Arc};
use std::time::Instant;
use windows::core::{w, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::{Direct2D::{Common::*, *}, DirectWrite::*, Dwm::*, Dxgi::Common::DXGI_FORMAT_UNKNOWN, Gdi::*};
use windows::Win32::System::{LibraryLoader::GetModuleHandleW, Registry::*, Threading::CreateMutexW};
use windows::Win32::UI::{Controls::WM_MOUSELEAVE, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*};
use windows_numerics::Vector2;

#[derive(Clone, Copy, PartialEq)]
pub enum Mode { Install, Uninstall }

const W: f32 = 540.0;
const H: f32 = 392.0;
const M: f32 = 36.0;
const WM_WORK: u32 = WM_APP + 1;
const TIMER: usize = 1;

static THEME: AtomicU8 = AtomicU8::new(0);
/// Só para a simulação e as capturas de tela.
pub fn force_theme(t: Option<&str>) { THEME.store(match t { Some("claro") => 1, Some("escuro") => 2, _ => 0 }, Relaxed); }

pub fn fatal(msg: &str) { unsafe { MessageBoxW(None, &HSTRING::from(msg), w!("RUITANO"), MB_ICONERROR); } }

/// Sem janela, para QuietUninstallString. 0 = certo, 1 = falhou, 3010 = certo, mas pede reinício.
pub fn silent(ctx: &Ctx, mode: Mode) -> i32 {
    match mode {
        Mode::Install => match install::install(ctx, &|_, _| {}) { Ok(Installed { driver: Outcome::Ready { reboot: true }, .. }) => 3010, Ok(_) => 0, Err(_) => 1 },
        Mode::Uninstall => match install::uninstall(ctx, false, &|_, _| {}) { Ok(r) if r.reboot => 3010, Ok(_) => 0, Err(_) => 1 },
    }
}

// ---------------------------------------------------------------- cores (as mesmas da janela do RUITANO)

struct Pal { bg: u32, text: u32, text2: u32, field: u32, line: u32, on: u32, on_fg: u32, on_hover: u32, hover: u32, track: u32, bar: u32, warn_bg: u32, warn_fg: u32, note_bg: u32, note_fg: u32, focus: u32 }
const LIGHT: Pal = Pal { bg: 0xF7F5FA, text: 0x1A1424, text2: 0x5D5668, field: 0xFFFFFF, line: 0x8B8398, on: 0x4C1D95, on_fg: 0xFFFFFF, on_hover: 0x5E2AB0, hover: 0xEEEAF4, track: 0xE1DCE8, bar: 0x4C1D95, warn_bg: 0xFFDFD4, warn_fg: 0x7E230C, note_bg: 0x7430DC, note_fg: 0xFFFFFF, focus: 0x1660C9 };
const DARK: Pal = Pal { bg: 0x141119, text: 0xF0EDF5, text2: 0xA9A2B5, field: 0x1F1A27, line: 0x706880, on: 0xB48CFF, on_fg: 0x1A1424, on_hover: 0xC6A8FF, hover: 0x2B2634, track: 0x2B2634, bar: 0xB48CFF, warn_bg: 0x42190F, warn_fg: 0xFFC1AD, note_bg: 0x2A1A4A, note_fg: 0xD0B5FF, focus: 0x86B7FF };

fn is_dark() -> bool {
    match THEME.load(Relaxed) { 1 => return false, 2 => return true, _ => {} }
    let (mut v, mut n) = (1u32, 4u32);
    unsafe { let _ = RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as _), Some(&mut n)); }
    v == 0
}
fn rgb(c: u32) -> D2D1_COLOR_F { D2D1_COLOR_F { r: (c >> 16 & 255) as f32 / 255.0, g: (c >> 8 & 255) as f32 / 255.0, b: (c & 255) as f32 / 255.0, a: 1.0 } }

// ---------------------------------------------------------------- estado

enum Screen { Ask, Working, Installed(Installed), Removed(Removed), Failed(Failure) }
enum Msg { Step(f32, String), Installed(std::result::Result<Installed, Failure>), Removed(Result<Removed>) }

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act { Go, Close, Open, Check }

struct State {
    ctx: Arc<Ctx>, mode: Mode, screen: Screen, dark: bool,
    current: Option<String>,        // versão já instalada
    settings: bool,                 // apagar também as configurações
    step: String, target: f32, shown: f32, last: Instant,
    rx: Option<mpsc::Receiver<Msg>>,
    hover: Option<Act>, pressed: Option<Act>, focus: Act, keys: bool,
    gfx: Gfx,
}
struct Gfx { d2d: ID2D1Factory, title: IDWriteTextFormat, body: IDWriteTextFormat, label: IDWriteTextFormat, dw: IDWriteFactory, rt: Option<(ID2D1HwndRenderTarget, ID2D1SolidColorBrush)> }

thread_local! { static STATE: RefCell<Option<State>> = const { RefCell::new(None) }; }

struct Text { title: &'static str, body: String, note: Option<(String, bool)> } // bool = aviso

impl State {
    fn text(&self) -> Text {
        let t = |title, body: &str, note| Text { title, body: body.into(), note };
        match (&self.screen, self.mode) {
            (Screen::Ask, Mode::Install) => {
                let note = (self.ctx.driver.is_empty() && self.current.is_none()).then(|| ("Para a voz filtrada chegar aos apps de chamada, você também precisa do VB-CABLE, da VB-Audio. O RUITANO mostra como instalar.".to_string(), true));
                match &self.current {
                    Some(v) if v == VERSION => t("Reinstalar o RUITANO", "Esta versão já está instalada. Suas configurações continuam as mesmas. Se o RUITANO estiver aberto, ele será fechado.", note),
                    Some(v) => Text { title: "Atualizar o RUITANO", body: format!("A versão {v} dará lugar à {VERSION}. Suas configurações continuam as mesmas. Se o RUITANO estiver aberto, ele será fechado."), note },
                    None => t("Instalar o RUITANO", "Filtra o ruído do seu microfone e deixa a voz limpa e natural em qualquer chamada.", note),
                }
            }
            (Screen::Ask, Mode::Uninstall) => t("Remover o RUITANO?", if self.ctx.driver.is_empty() { "O aplicativo e o atalho saem deste computador. O VB-CABLE, se você o instalou, continua." } else { "O aplicativo, o atalho e o microfone virtual saem deste computador." }, None),
            (Screen::Working, Mode::Install) => t("Instalando", &self.step, None),
            (Screen::Working, Mode::Uninstall) => t("Removendo", &self.step, None),
            (Screen::Installed(i), _) => {
                let title = if i.updated { "RUITANO atualizado" } else { "RUITANO instalado" };
                let missing = "Os apps de chamada ainda não conseguem receber a voz filtrada.";
                match &i.driver {
                    Outcome::Ready { reboot: false } => t(title, "Tudo pronto.", Some(("No Discord, WhatsApp ou Meet, escolha \"Nítido Microfone\" como microfone.".into(), false))),
                    Outcome::Ready { reboot: true } => t(title, "Reinicie o computador para o microfone virtual aparecer. Depois, escolha \"Nítido Microfone\" no app de chamada.", None),
                    Outcome::NotIncluded if i.updated => t(title, "Suas configurações continuam as mesmas.", None),
                    Outcome::NotIncluded => t(title, "O aplicativo está no menu Iniciar.", Some(("Abra o RUITANO: ele mostra o que falta e o nome do microfone para escolher no app de chamada.".to_string(), true))),
                    Outcome::NotSigned(e) | Outcome::Failed(e) => t(title, "O aplicativo está no menu Iniciar.", Some((format!("O microfone virtual ainda não está disponível: {e}. {missing}"), true))),
                }
            }
            (Screen::Removed(r), _) => {
                let note = (!r.left.is_empty()).then(|| (format!("Não foi possível remover: {}", r.left.join("; ")), true));
                t("RUITANO removido", if r.reboot { "Reinicie o computador para terminar de remover o microfone virtual." } else { "Para usar de novo, basta instalar outra vez." }, note)
            }
            (Screen::Failed(f), m) => {
                let title = if m == Mode::Install { "Não foi possível instalar" } else { "Não foi possível remover" };
                let after = if f.left.is_empty() { "Nada mudou no seu computador.".into() } else { format!("Parte da volta falhou: {}", f.left.join("; ")) };
                Text { title, body: after, note: Some((f.reason.clone(), true)) }
            }
        }
    }

    /// Botões da direita para a esquerda; o primeiro é o principal.
    fn buttons(&self) -> Vec<(Act, &'static str)> {
        let go = match &self.current { None => "Instalar", Some(v) if v == VERSION => "Reinstalar", Some(_) => "Atualizar" };
        match (&self.screen, self.mode) {
            (Screen::Ask, Mode::Install) => vec![(Act::Go, go), (Act::Close, "Cancelar")],
            (Screen::Ask, Mode::Uninstall) => vec![(Act::Go, "Remover"), (Act::Close, "Cancelar")],
            (Screen::Working, _) => vec![],
            (Screen::Installed(_), _) => vec![(Act::Open, "Abrir o RUITANO"), (Act::Close, "Fechar")],
            (Screen::Removed(_), _) => vec![(Act::Close, "Fechar")],
            (Screen::Failed(_), _) => vec![(Act::Go, "Tentar de novo"), (Act::Close, "Fechar")],
        }
    }
    fn has_check(&self) -> bool { matches!(self.screen, Screen::Ask) && self.mode == Mode::Uninstall }

    /// Áreas clicáveis na ordem do Tab.
    fn areas(&self) -> Vec<(Act, &'static str, D2D_RECT_F)> {
        let mut v = Vec::new();
        if self.has_check() { v.push((Act::Check, "Apagar também minhas configurações e meus sons", rect(M - 4.0, 175.0, M + 380.0, 207.0))); }
        let mut x = W - M;
        for (a, s) in self.buttons() {
            let w = (self.gfx.measure(s, &self.gfx.label, 400.0).0 + 40.0).max(104.0).round();
            v.push((a, s, rect(x - w, H - M - 38.0, x, H - M)));
            x -= w + 10.0;
        }
        v
    }
    fn hit(&self, x: f32, y: f32) -> Option<Act> { self.areas().into_iter().find(|(_, _, r)| x >= r.left && x < r.right && y >= r.top && y < r.bottom).map(|a| a.0) }
}

const fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F { D2D_RECT_F { left, top, right, bottom } }
fn rr(r: D2D_RECT_F, radius: f32) -> D2D1_ROUNDED_RECT { D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius } }

// ---------------------------------------------------------------- desenho

impl Gfx {
    fn new() -> windows::core::Result<Self> {
        unsafe {
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mk = |f: PCWSTR, wt, size: f32, line: f32| -> windows::core::Result<IDWriteTextFormat> {
                let t = dw.CreateTextFormat(f, None, wt, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("pt-BR"))?;
                t.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line, line * 0.78)?;
                Ok(t)
            };
            let title = mk(w!("Segoe UI Variable Display"), DWRITE_FONT_WEIGHT_SEMI_BOLD, 28.0, 36.0)?;
            let body = mk(w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_NORMAL, 14.5, 21.0)?;
            let label = mk(w!("Segoe UI Variable Text"), DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0, 20.0)?;
            Ok(Self { d2d: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?, title, body, label, dw, rt: None })
        }
    }
    fn measure(&self, s: &str, f: &IDWriteTextFormat, width: f32) -> (f32, f32) {
        let u: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let mut m = DWRITE_TEXT_METRICS::default();
            match self.dw.CreateTextLayout(&u, f, width, 1000.0) { Ok(l) if l.GetMetrics(&mut m).is_ok() => (m.widthIncludingTrailingWhitespace, m.height), _ => (0.0, 0.0) }
        }
    }
    fn target(&mut self, hwnd: HWND) -> windows::core::Result<(ID2D1HwndRenderTarget, ID2D1SolidColorBrush)> {
        if let Some(t) = &self.rt { return Ok(t.clone()); }
        unsafe {
            let mut r = RECT::default();
            GetClientRect(hwnd, &mut r)?;
            let dpi = GetDpiForWindow(hwnd) as f32;
            let props = D2D1_RENDER_TARGET_PROPERTIES { dpiX: dpi, dpiY: dpi, pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_UNKNOWN, alphaMode: D2D1_ALPHA_MODE_UNKNOWN }, ..Default::default() };
            let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES { hwnd, pixelSize: D2D_SIZE_U { width: r.right as u32, height: r.bottom as u32 }, presentOptions: D2D1_PRESENT_OPTIONS_NONE };
            let rt = self.d2d.CreateHwndRenderTarget(&props, &hp)?;
            let b = rt.CreateSolidColorBrush(&rgb(0), None)?;
            self.rt = Some((rt.clone(), b.clone()));
            Ok((rt, b))
        }
    }
}

fn paint(s: &mut State, hwnd: HWND) -> windows::core::Result<()> {
    let p = if s.dark { &DARK } else { &LIGHT };
    let (rt, b) = s.gfx.target(hwnd)?;
    let color = |c: u32| unsafe { b.SetColor(&rgb(c)) };
    let text = |t: &str, f: &IDWriteTextFormat, x: f32, y: f32, w: f32, c: u32| {
        color(c);
        let u: Vec<u16> = t.encode_utf16().collect();
        unsafe { rt.DrawText(&u, f, &rect(x, y, x + w, H), &b, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL) };
    };
    unsafe {
        rt.BeginDraw();
        rt.Clear(Some(&rgb(p.bg)));
        // Marca: a mesma forma do ícone (build.rs).
        let (lx, ly, ls) = (M, 32.0, 44.0);
        color(0x7430DC);
        rt.FillRoundedRectangle(&rr(rect(lx, ly, lx + ls, ly + ls), ls * 0.24), &b);
        color(0xFFFFFF);
        for (i, h) in [0.10f32, 0.22, 0.31, 0.18, 0.08].iter().enumerate() {
            let cx = lx + ls * (0.22 + 0.14 * i as f32);
            rt.FillRoundedRectangle(&rr(rect(cx - ls * 0.04, ly + ls * (0.5 - h), cx + ls * 0.04, ly + ls * (0.5 + h)), ls * 0.04), &b);
        }

        let t = s.text();
        let width = W - 2.0 * M;
        text(t.title, &s.gfx.title, M, 92.0, width, p.text);
        text(&t.body, &s.gfx.body, M, 136.0, width, p.text2);
        let mut y = 136.0 + s.gfx.measure(&t.body, &s.gfx.body, width).1 + 18.0;
        if let Some((n, warn)) = &t.note {
            let room = H - M - 38.0 - 16.0 - 24.0 - y;
            let h = s.gfx.measure(n, &s.gfx.body, width - 32.0).1.min(room).max(21.0);
            color(if *warn { p.warn_bg } else { p.note_bg });
            rt.FillRoundedRectangle(&rr(rect(M, y, W - M, y + h + 24.0), 10.0), &b);
            let clip = rect(M, y + 12.0, W - M, y + 12.0 + h);
            rt.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            text(n, &s.gfx.body, M + 16.0, y + 12.0, width - 32.0, if *warn { p.warn_fg } else { p.note_fg });
            rt.PopAxisAlignedClip();
        }
        if matches!(s.screen, Screen::Working) {
            y += 10.0;
            color(p.track);
            rt.FillRoundedRectangle(&rr(rect(M, y, W - M, y + 8.0), 4.0), &b);
            color(p.bar);
            rt.FillRoundedRectangle(&rr(rect(M, y, M + (width * s.shown).max(8.0), y + 8.0), 4.0), &b);
        }

        let primary = s.buttons().first().map(|b| b.0);
        for (a, label, r) in s.areas() {
            let (hot, down) = (s.hover == Some(a), s.pressed == Some(a));
            if a == Act::Check {
                let bx = rect(M, 182.0, M + 18.0, 200.0);
                color(if s.settings { p.on } else if hot { p.hover } else { p.field });
                rt.FillRoundedRectangle(&rr(bx, 4.0), &b);
                if s.settings {
                    color(p.on_fg);
                    let at = |x: f32, y: f32| Vector2 { X: M + x, Y: 182.0 + y };
                    rt.DrawLine(at(4.5, 9.3), at(7.7, 12.5), &b, 2.0, None);
                    rt.DrawLine(at(7.2, 12.5), at(13.6, 5.9), &b, 2.0, None);
                } else {
                    color(p.line);
                    rt.DrawRoundedRectangle(&rr(rect(bx.left + 0.5, bx.top + 0.5, bx.right - 0.5, bx.bottom - 0.5), 4.0), &b, 1.0, None);
                }
                text(label, &s.gfx.body, M + 28.0, 180.5, 350.0, p.text);
            } else {
                let main = primary == Some(a);
                let (bg, fg) = if main { (if hot || down { p.on_hover } else { p.on }, p.on_fg) } else { (if hot || down { p.hover } else { p.bg }, p.text) };
                color(bg);
                rt.FillRoundedRectangle(&rr(r, 9.0), &b);
                if !main { color(p.line); rt.DrawRoundedRectangle(&rr(rect(r.left + 0.5, r.top + 0.5, r.right - 0.5, r.bottom - 0.5), 8.5), &b, 1.0, None); }
                let tw = s.gfx.measure(label, &s.gfx.label, 400.0).0;
                text(label, &s.gfx.label, (r.left + r.right - tw) / 2.0, r.top + 9.0, tw + 2.0, fg);
            }
            if s.keys && s.focus == a {
                color(p.focus);
                rt.DrawRoundedRectangle(&rr(rect(r.left - 3.0, r.top - 3.0, r.right + 3.0, r.bottom + 3.0), 11.0), &b, 2.0, None);
            }
        }
        if let Err(e) = rt.EndDraw(None, None) { s.gfx.rt = None; return Err(e); }
    }
    Ok(())
}

// ---------------------------------------------------------------- trabalho

fn start(s: &mut State, hwnd: HWND) {
    let (tx, rx) = mpsc::channel();
    s.rx = Some(rx);
    (s.screen, s.target, s.shown, s.last) = (Screen::Working, 0.03, 0.0, Instant::now());
    s.step = "Começando".into();
    let (ctx, mode, settings, h) = (s.ctx.clone(), s.mode, s.settings, hwnd.0 as usize);
    unsafe { SetTimer(Some(hwnd), TIMER, 16, None); }
    std::thread::spawn(move || {
        let post = |m: Msg| { let _ = tx.send(m); unsafe { let _ = PostMessageW(Some(HWND(h as _)), WM_WORK, WPARAM(0), LPARAM(0)); } };
        let progress = |f: f32, t: &str| post(Msg::Step(f, t.into()));
        post(match mode {
            Mode::Install => Msg::Installed(install::install(&ctx, &progress)),
            Mode::Uninstall => Msg::Removed(install::uninstall(&ctx, settings, &progress)),
        });
    });
}

fn receive(s: &mut State, hwnd: HWND) {
    let Some(rx) = s.rx.take() else { return };
    let mut done = None;
    while let Ok(m) = rx.try_recv() {
        match m {
            Msg::Step(f, t) => { s.target = s.target.max(f); s.step = t; }
            Msg::Installed(Ok(i)) => done = Some(Screen::Installed(i)),
            Msg::Installed(Err(f)) => done = Some(Screen::Failed(f)),
            Msg::Removed(Ok(r)) => done = Some(Screen::Removed(r)),
            Msg::Removed(Err(e)) => done = Some(Screen::Failed(Failure { reason: e.0, left: vec![] })),
        }
    }
    match done {
        None => s.rx = Some(rx),
        Some(d) => {
            unsafe { let _ = KillTimer(Some(hwnd), TIMER); }
            s.screen = d;
            s.focus = s.buttons()[0].0;
            (s.hover, s.pressed) = (None, None);
        }
    }
}

/// true = fechar a janela.
fn act(s: &mut State, a: Act, hwnd: HWND) -> bool {
    match a {
        Act::Go => { start(s, hwnd); false }
        Act::Check => { s.settings = !s.settings; false }
        Act::Close => true,
        Act::Open => { if s.ctx.real { app::launch(&s.ctx.exe()); } true }
    }
}

// ---------------------------------------------------------------- janela

pub fn run(ctx: Ctx, mode: Mode) -> i32 {
    match unsafe { run_inner(ctx, mode) } { Ok(c) => c, Err(e) => { fatal(&format!("Não foi possível abrir a janela: {e}")); 1 } }
}

unsafe fn run_inner(ctx: Ctx, mode: Mode) -> windows::core::Result<i32> {
    // Um instalador por vez.
    let _one = CreateMutexW(None, false, &HSTRING::from(format!("{}-Setup", ctx.shared)))?;
    if GetLastError() == ERROR_ALREADY_EXISTS { fatal("O instalador do RUITANO já está aberto."); return Ok(1); }
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

    let inst: HINSTANCE = GetModuleHandleW(None)?.into();
    let icon = |n| LoadImageW(Some(inst), PCWSTR(1 as _), IMAGE_ICON, GetSystemMetrics(n), GetSystemMetrics(n), LR_SHARED).map(|h| HICON(h.0)).unwrap_or_default();
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(wndproc), hInstance: inst, lpszClassName: w!("NitidoSetup"),
        hCursor: LoadCursorW(None, IDC_ARROW)?, hIcon: icon(SM_CXICON), hIconSm: icon(SM_CXSMICON), ..Default::default()
    };
    RegisterClassExW(&wc);
    let dark = is_dark();
    let current = ctx.installed_version();
    let state = State {
        ctx: Arc::new(ctx), mode, screen: Screen::Ask, dark, current, settings: false, step: String::new(), target: 0.0, shown: 0.0, last: Instant::now(), rx: None,
        hover: None, pressed: None, focus: if mode == Mode::Uninstall { Act::Close } else { Act::Go }, keys: false, gfx: Gfx::new()?,
    };
    STATE.with(|s| *s.borrow_mut() = Some(state));

    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
    let name = if mode == Mode::Install { w!("Instalar o RUITANO") } else { w!("Remover o RUITANO") };
    let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), wc.lpszClassName, name, style, CW_USEDEFAULT, CW_USEDEFAULT, 100, 100, None, None, Some(inst), None)?;
    frame_color(hwnd, dark);

    // Centro do monitor onde o Windows abriu a janela, no DPI dele.
    let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetMonitorInfoW(mon, &mut mi);
    let (w, h) = outer(GetDpiForWindow(hwnd), style);
    let a = mi.rcWork;
    SetWindowPos(hwnd, None, (a.left + a.right - w) / 2, (a.top + a.bottom - h) / 2, w, h, SWP_NOZORDER)?;
    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    let mut m = MSG::default();
    while GetMessageW(&mut m, None, 0, 0).as_bool() { let _ = TranslateMessage(&m); DispatchMessageW(&m); }
    let code = STATE.with(|s| s.borrow_mut().take()).map_or(1, |s| match s.screen { Screen::Failed(_) => 1, _ => 0 });
    Ok(code)
}

/// Barra de título na mesma cor da janela.
unsafe fn frame_color(hwnd: HWND, dark: bool) {
    let on = BOOL(dark as i32);
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
    let c = if dark { DARK.bg } else { LIGHT.bg };
    let bgr = (c & 0xFF) << 16 | c & 0xFF00 | c >> 16;
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &bgr as *const _ as _, 4);
}

unsafe fn outer(dpi: u32, style: WINDOW_STYLE) -> (i32, i32) {
    let k = dpi as f32 / 96.0;
    let mut r = RECT { left: 0, top: 0, right: (W * k).round() as i32, bottom: (H * k).round() as i32 };
    let _ = AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), dpi);
    (r.right - r.left, r.bottom - r.top)
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let mut close = false;
    // Mensagens que chegam enquanto o estado está emprestado (reentrada) seguem para o tratamento padrão.
    let handled = STATE.with(|c| c.try_borrow_mut().ok().and_then(|mut g| g.as_mut().and_then(|s| handle(s, hwnd, msg, wp, lp, &mut close))));
    if close { unsafe { let _ = DestroyWindow(hwnd); } }
    if msg == WM_DESTROY { unsafe { PostQuitMessage(0); } return LRESULT(0); }
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wp, lp) })
}

fn handle(s: &mut State, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, close: &mut bool) -> Option<LRESULT> {
    let redraw = || unsafe { let _ = InvalidateRect(Some(hwnd), None, false); };
    let mouse = || { let k = 96.0 / unsafe { GetDpiForWindow(hwnd) } as f32; ((lp.0 as u16 as i16) as f32 * k, ((lp.0 >> 16) as u16 as i16) as f32 * k) };
    let zero = Some(LRESULT(0));
    match msg {
        WM_PAINT => {
            unsafe {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                if paint(s, hwnd).is_err() { redraw(); }
                let _ = EndPaint(hwnd, &ps);
            }
            zero
        }
        WM_ERASEBKGND => Some(LRESULT(1)),
        WM_SIZE => { s.gfx.rt = None; redraw(); zero }
        WM_DPICHANGED => {
            s.gfx.rt = None;
            unsafe { let r = &*(lp.0 as *const RECT); let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE); }
            redraw();
            zero
        }
        WM_WORK => { receive(s, hwnd); redraw(); zero }
        WM_TIMER => {
            let dt = s.last.elapsed().as_secs_f32().min(0.1);
            s.last = Instant::now();
            s.shown += (s.target - s.shown) * (1.0 - (-dt * 9.0).exp());
            redraw();
            zero
        }
        WM_MOUSEMOVE => {
            let (x, y) = mouse();
            let h = s.hit(x, y);
            if h != s.hover {
                s.hover = h;
                unsafe { let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 }); }
                redraw();
            }
            zero
        }
        WM_MOUSELEAVE => { s.hover = None; redraw(); zero }
        WM_LBUTTONDOWN => { let (x, y) = mouse(); s.pressed = s.hit(x, y); s.keys = false; if let Some(a) = s.pressed { s.focus = a; } redraw(); zero }
        WM_LBUTTONUP => {
            let (x, y) = mouse();
            if let Some(a) = s.pressed.take().filter(|&a| s.hit(x, y) == Some(a)) { *close = act(s, a, hwnd); }
            redraw();
            zero
        }
        WM_KEYDOWN if !matches!(s.screen, Screen::Working) => {
            let key = VIRTUAL_KEY(wp.0 as u16);
            let order: Vec<Act> = s.areas().iter().map(|a| a.0).collect();
            match key {
                VK_TAB | VK_LEFT | VK_RIGHT => {
                    let i = order.iter().position(|&a| a == s.focus).unwrap_or(0);
                    let back = if key == VK_TAB { unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 } } else { key == VK_RIGHT }; // os botões vão da direita para a esquerda
                    s.focus = order[(i + if back { order.len() - 1 } else { 1 }) % order.len()];
                    s.keys = true;
                }
                VK_RETURN | VK_SPACE if lp.0 >> 30 & 1 == 0 => { let a = s.focus; *close = act(s, a, hwnd); }
                VK_ESCAPE => *close = true,
                _ => return None,
            }
            redraw();
            zero
        }
        // Fechar no meio deixaria a instalação pela metade: espera terminar.
        WM_CLOSE => { if !matches!(s.screen, Screen::Working) { *close = true; } zero }
        WM_QUERYENDSESSION if matches!(s.screen, Screen::Working) => zero,
        WM_SETTINGCHANGE => { s.dark = is_dark(); unsafe { frame_color(hwnd, s.dark); } redraw(); None }
        _ => None,
    }
}
