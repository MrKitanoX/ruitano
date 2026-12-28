//! A janela em si: eventos do winit, quadros do egui e o bitmap na tela. Faz o papel do eframe, sem OpenGL.
use super::{fake::Fake, raster::Raster, sys, theme, App, TITLE, WIDTH};
use crate::shared::Shared;
use egui::{Context, ViewportId};
use std::{error::Error, sync::atomic::Ordering::Relaxed, time::{Duration, Instant}};
use winit::{
    application::ApplicationHandler, dpi::{LogicalSize, PhysicalPosition, PhysicalSize}, event::{StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy}, raw_window_handle::{HasWindowHandle, RawWindowHandle}, window::{Window, WindowButtons, WindowId, WindowLevel},
};

/// Altura com que a janela nasce, antes de se ajustar ao conteudo.
const HEIGHT: f32 = 660.0;
/// Um mouse de 1000 Hz nao pode virar 1000 quadros por segundo.
const MIN_FRAME: Duration = Duration::from_millis(6);

/// Alguem (egui, outra thread) quer um quadro ate `when`; `pass` descarta pedidos ja atendidos.
enum Wake { Frame { when: Instant, pass: u64 }, Meter, /** o leitor de tela chamou */ Reader(egui_winit::accesskit_winit::WindowEvent) }
impl From<egui_winit::accesskit_winit::Event> for Wake { fn from(e: egui_winit::accesskit_winit::Event) -> Self { Wake::Reader(e.window_event) } }

struct Host {
    tick: Option<Box<dyn Fn() + Send + Sync>>,
    ctx: Context,
    sh: &'static Shared,
    fake: Option<Fake>,
    open: Option<Open>,
    failed: Option<Box<dyn Error>>,
    /// por onde o leitor de tela fala com a janela
    reader: EventLoopProxy<Wake>,
}
struct Open {
    window: Window,
    input: egui_winit::State,
    app: App,
    raster: Raster,
    /// proximo quadro marcado
    next: Option<Instant>,
    last: Instant,
    /// nos pedimos o proximo WM_PAINT; se nao, foi o Windows que perdeu o conteudo
    asked: bool,
    /// se o WM_PAINT pedido nao chegar ate aqui (acontece com a janela coberta ou recem-movida), desenha sem ele
    by: Instant,
    /// sempre na frente (janela pequena)
    top: bool,
}
/// Quanto esperar pelo WM_PAINT.
const PAINT_LATE: Duration = Duration::from_millis(40);

pub fn run(sh: &'static Shared) -> Result<(), Box<dyn Error>> {
    let el = EventLoop::<Wake>::with_user_event().build()?;
    let ctx = Context::default();
    let tx = std::sync::Mutex::new(el.create_proxy());
    ctx.set_request_repaint_callback(move |i| {
        let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send_event(Wake::Frame { when: Instant::now() + i.delay, pass: i.current_cumulative_pass_nr });
    });
    let meter = std::sync::Mutex::new(el.create_proxy());
    let mut h = Host { tick: Some(Box::new(move || { let _ = meter.lock().unwrap_or_else(|e| e.into_inner()).send_event(Wake::Meter); })), ctx, sh, fake: Fake::from_env(), open: None, failed: None, reader: el.create_proxy() };
    el.run_app(&mut h)?;
    h.failed.map_or(Ok(()), Err)
}

impl Open {
    fn new(el: &ActiveEventLoop, ctx: &Context, sh: &'static Shared, fake: Option<Fake>, reader: EventLoopProxy<Wake>) -> Result<Self, Box<dyn Error>> {
        theme::install(ctx);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let cfg = fake.as_ref().map_or_else(crate::config::Config::load, |f| f.config());
        theme::wear(ctx, &cfg);
        let zoom = cfg.zoom;
        // nasce escondida: so aparece com o primeiro quadro pronto e na altura certa
        let mut a = Window::default_attributes().with_title(TITLE).with_visible(false).with_active(fake.is_none()).with_resizable(false)
            .with_enabled_buttons(WindowButtons::CLOSE | WindowButtons::MINIMIZE).with_inner_size(LogicalSize::new(WIDTH * zoom, HEIGHT * zoom));
        if let Some(m) = el.primary_monitor().or_else(|| el.available_monitors().next()) {
            let (k, p, s) = (m.scale_factor() * zoom as f64, m.position(), m.size());
            a = a.with_position(PhysicalPosition::new(p.x + (s.width as f64 - WIDTH as f64 * k) as i32 / 2, p.y + (s.height as f64 - HEIGHT as f64 * k).max(0.0) as i32 / 2));
        }
        #[cfg(windows)]
        {
            use winit::{platform::windows::{IconExtWindows, WindowAttributesExtWindows}, window::Icon};
            let icon = |px| Icon::from_resource(1, Some(PhysicalSize::new(px, px))).ok(); // sem rc.exe na compilacao nao ha icone
            let (small, big) = sys::icon_sizes();
            a = a.with_window_icon(icon(small)).with_taskbar_icon(icon(big)).with_drag_and_drop(true);
        }
        let window = el.create_window(a)?;
        // 2048 de largura: cabe tudo ate 300% de escala e o atlas ocupa 1 MB, nao 4
        let mut input = egui_winit::State::new(ctx.clone(), ViewportId::ROOT, el, Some(window.scale_factor() as f32), window.theme(), Some(2048));
        input.init_accesskit(el, &window, reader); // tem que ser antes de a janela aparecer
        let mut app = App::new(ctx, sh, fake);
        if let Ok(RawWindowHandle::Win32(h)) = window.window_handle().map(|h| h.as_raw()) { app.hwnd = h.hwnd.get(); }
        let now = Instant::now();
        let mut o = Self { window, input, app, raster: Raster::default(), next: None, last: now, asked: false, by: now, top: false };
        // o segundo quadro ja sai na altura final
        for _ in 0..2 { o.frame(ctx); }
        o.window.set_visible(true);
        sys::present(o.app.hwnd, &o.raster, None);
        o.app.m.live.hwnd.store(o.app.hwnd, Relaxed);
        Ok(o)
    }

    fn hidden(&self) -> bool { self.window.is_minimized() == Some(true) }

    fn frame(&mut self, ctx: &Context) {
        self.app.m.sync();
        let size: [u32; 2] = self.window.inner_size().into();
        if size[0] == 0 || size[1] == 0 { return; }
        self.last = Instant::now();
        let raw = self.input.take_egui_input(&self.window);
        let app = &mut self.app;
        let out = ctx.run_ui(raw, |ui| app.ui(ui));
        for c in &out.platform_output.commands { if let egui::OutputCommand::CopyText(t) = c { sys::copy_text(t); } }
        self.input.handle_platform_output(&self.window, out.platform_output);
        let top = self.app.m.cfg.compact;
        if top != std::mem::replace(&mut self.top, top) { self.window.set_window_level(if top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal }); }
        let changed = self.raster.paint(ctx, out.shapes, out.textures_delta, out.pixels_per_point, theme::pal(ctx).bg, size);
        for r in &changed { sys::present(self.app.hwnd, &self.raster, Some(*r)); }
        if let Some(s) = self.app.resize.take() {
            let k = out.pixels_per_point;
            let _ = self.window.request_inner_size(PhysicalSize::new(s.x * k, s.y * k));
        }
    }

    /// So o medidor andou: nenhum outro ponto da janela muda, entao nem passa pelo egui.
    fn meter(&mut self, ctx: &Context) {
        if self.asked || self.hidden() { return; } // vem um quadro inteiro ai
        let Some(m) = self.app.meter else { return };
        let shape = m.shape(&self.app.m.live.hist.lock().unwrap());
        if let Some(b) = self.raster.meter(ctx, shape) { sys::present(self.app.hwnd, &self.raster, Some(b)); }
    }

    /// Marca um quadro. Os que ja venceram viram WM_PAINT, que o Windows entrega depois da entrada acumulada.
    fn ask(&mut self, when: Instant) {
        let when = when.max(self.last + MIN_FRAME);
        if when > Instant::now() + Duration::from_millis(1) { self.next = Some(self.next.map_or(when, |n| n.min(when))); }
        else {
            self.next = None;
            if !self.asked { (self.asked, self.by) = (true, Instant::now() + PAINT_LATE); }
            self.window.request_redraw();
        }
    }
}

impl Host {
    fn close(&mut self, el: &ActiveEventLoop) {
        if let Some(mut o) = self.open.take() {
            // some na hora; se algo do sistema travar a saida, o processo termina assim mesmo
            o.window.set_visible(false);
            sys::exit_within(Duration::from_secs(3));
            o.app.m.close();
        }
        el.exit();
    }
    fn due(&mut self) {
        let Some(o) = &mut self.open else { return };
        if o.asked && o.by <= Instant::now() {
            o.asked = false;
            if o.hidden() { o.app.m.sync(); } else { o.frame(&self.ctx); }
        }
        if o.app.m.due().is_some_and(|t| t <= Instant::now()) {
            if o.hidden() { o.app.m.sync(); } else { o.frame(&self.ctx); }
        }
        if !o.next.is_some_and(|t| t <= Instant::now()) { return; }
        o.next = None;
        // minimizada nao recebe WM_PAINT: so mantem a config em dia
        if o.hidden() { o.app.m.sync(); } else { o.ask(Instant::now()); }
    }
}

impl ApplicationHandler<Wake> for Host {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.open.is_some() { return; }
        match Open::new(el, &self.ctx, self.sh, self.fake.clone(), self.reader.clone()) {
            Ok(o) => {
                if let Some(t) = self.tick.take() { let _ = o.app.m.live.tick.set(t); }
                self.open = Some(o);
            }
            Err(e) => { self.failed = Some(e); el.exit(); }
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, w: Wake) {
        let Some(o) = &mut self.open else { return };
        if o.app.m.live.quit.load(Relaxed) { return self.close(el); }
        let (when, pass) = match w {
            Wake::Frame { when, pass } => (when, pass),
            Wake::Meter => return o.meter(&self.ctx),
            Wake::Reader(e) => {
                use egui_winit::accesskit_winit::WindowEvent as E;
                match e { E::InitialTreeRequested => self.ctx.enable_accesskit(), E::ActionRequested(r) => o.input.on_accesskit_action_request(r), E::AccessibilityDeactivated => self.ctx.disable_accesskit() }
                return o.ask(Instant::now());
            }
        };
        let now = self.ctx.cumulative_pass_nr();
        if now != pass && now != pass + 1 { return; }
        if o.hidden() { o.next = Some(o.next.map_or(when, |n| n.min(when))); } else { o.ask(when); }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, e: WindowEvent) {
        let Some(o) = &mut self.open else { return };
        match e {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => return self.close(el),
            WindowEvent::RedrawRequested => {
                // nao fomos nos que pedimos: o Windows quer o conteudo de volta
                if !std::mem::take(&mut o.asked) { sys::present(o.app.hwnd, &o.raster, None); }
                o.frame(&self.ctx);
                return;
            }
            _ => {}
        }
        // o egui so conhece a propria area de transferencia: antes de colar, entrega a do Windows
        if let WindowEvent::KeyboardInput { event, .. } = &e {
            use winit::keyboard::{Key, NamedKey};
            let v = matches!(&event.logical_key, Key::Character(c) if c.eq_ignore_ascii_case("v")) && sys::held(0x11);
            let ins = matches!(event.logical_key, Key::Named(NamedKey::Insert | NamedKey::Paste));
            if event.state.is_pressed() && (v || ins) { o.input.set_clipboard_text(sys::paste_text()); }
        }
        let r = o.input.on_window_event(&o.window, &e);
        match e {
            // dentro do proprio evento, senao a area nova aparece vazia por um instante
            WindowEvent::Resized(s) if s.width > 0 && s.height > 0 => o.frame(&self.ctx),
            _ if r.repaint => o.ask(Instant::now()),
            _ => {}
        }
    }

    fn new_events(&mut self, _: &ActiveEventLoop, _: StartCause) { self.due(); }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        self.due();
        el.set_control_flow(self.open.as_ref().and_then(|o| o.next.into_iter().chain(o.asked.then_some(o.by)).chain(o.app.m.due()).min()).map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}
