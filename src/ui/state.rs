//! O que a janela sabe: config, memoria compartilhada, listas (lidas em outra thread) e historico do medidor.
use super::{fake::Fake, sys};
use crate::{config::Config, platform::{self, Ask, AppInfo, CableInfo, Device}, shared::{getf, Shared, Status}};
use crate::platform::Listener;
use crate::sons::{Board, Disk};
use egui::Context;
use std::{sync::{atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::Relaxed}, mpsc, Arc, Mutex}, time::{Duration, Instant}};

pub const COLS: usize = 59;
/// Uma coluna do medidor a cada 50 ms (20 quadros por segundo no maximo).
const TICK: Duration = Duration::from_millis(50);

/// Espera sem mudancas antes de gravar no disco.
const SETTLE: Duration = Duration::from_millis(300);

#[derive(Clone, Default, PartialEq)]
pub struct Lists {
    pub ready: bool,
    pub mics: Vec<Device>,
    pub apps: Vec<AppInfo>,
    pub cable: Option<CableInfo>,
    pub blocked: bool,
    /// quem esta gravando de um microfone agora
    pub ears: Vec<Listener>,
    pub apps_ready: bool,
    pub autostart: bool,
    /// programas com janela aberta: (arquivo, nome)
    pub open: Vec<(String, String)>,
}
pub enum Cmd { Refresh, EnsureEngine, /** travou: encerra e abre outro */ Revive, Autostart(bool), RenameCable(bool), Quit }

pub struct Live {
    /// (entrada, saida) de 0 a 255, da mais velha para a mais nova
    pub hist: Mutex<[(u8, u8); COLS]>,
    pub lists: Mutex<Arc<Lists>>,
    pub visible: AtomicBool,
    pub stopped: AtomicBool,
    /// sem quadros do motor ha 2,5 s
    pub still: AtomicBool,
    pub hwnd: AtomicIsize,
    /// decimos de % da CPU toda, media de 2 s
    pub cpu: AtomicU32,
    /// motor religado agora: da um prazo antes de dizer que parou
    pub grace: AtomicBool,
    /// o microfone esta aberto mas so entrega zeros (mudo fisico, headset desligado)
    pub mute: AtomicBool,
    /// a voz bateu no maximo do microfone nos ultimos segundos
    pub clip: AtomicBool,
    /// o som falhou varias vezes no ultimo minuto: o PC nao da conta
    pub strain: AtomicBool,
    pub apps_open: AtomicBool,
    /// tela Perfis aberta: lista os programas abertos
    pub profiles: AtomicBool,
    /// aba Transmitir aberta: o andamento dos sons redesenha a janela
    pub watch: AtomicBool,
    /// o Windows recusou o nome novo do cabo
    pub rename_failed: AtomicBool,
    /// sair pela bandeja: a janela tambem fecha
    pub quit: AtomicBool,
    /// como acordar a janela quando so o medidor andou (bem mais barato que um quadro inteiro)
    pub tick: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
}

pub fn level(rms: f32) -> u8 {
    if !(rms > 0.0) { return 0; }
    let db = 20.0 * rms.log10();
    let v = (((db + 60.0) / 50.0).clamp(0.0, 1.0) * 255.0) as u8;
    // ate aqui a barra e o mesmo ponto na tela: um quarto silencioso nao precisa redesenhar nada
    if v < 12 { 0 } else { v }
}

pub struct Model {
    pub sh: &'static Shared,
    pub cfg: Config,
    /// como estava na ultima gravacao: o que difere daqui foi a janela que mudou
    base: Config,
    pub live: Arc<Live>,
    pub cmd: mpsc::Sender<Cmd>,
    dirty: Option<Instant>,
    /// a gravacao falhou: (quando tentar de novo, quantas falhas). O aviso fica na tela ate dar certo.
    unsaved: Option<(Instant, u32)>,
    gen: u32,
    /// clique em "iniciar com o Windows" que o registro ainda nao confirmou
    autostart_want: Option<(bool, Instant)>,
    /// sons e atalhos: so a janela grava, o motor rele quando avisado
    pub board: Board,
    pub board_dirty: Option<Instant>,
    /// falhou ao gravar os sons: tenta de novo nesta hora
    board_retry: Option<Instant>,
    pub fake: bool,
}

/// Junta: campos que a janela mudou valem; o resto vem de `other` (disco, gravado tambem pela bandeja).
fn merge(mine: &Config, base: &Config, other: Config) -> Config {
    macro_rules! m { ($($f:ident),*) => { Config { $($f: if mine.$f != base.$f { mine.$f.clone() } else { other.$f }),* } } }
    m!(voice_volume, auto_volume, push_talk, my_voice, enabled, tone, tone_low, tone_clear, tone_air, mic_id, intensity, echo_cancel, app_audio, app_exe, app_volume, autostart, effect, effect_on, effect_amount, duck, cast_fx, pads_volume, pads_monitor, check_updates, soft_s, effect_hold, toast, auto_profile, theme, accent, zoom, compact, setup_done)
}

impl Model {
    pub fn new(ctx: &Context, sh: &'static Shared, fake: Option<Fake>) -> Self {
        sh.ui_alive.store(std::process::id() + 1, Relaxed);
        let cfg = fake.as_ref().map_or_else(Config::load, |f| f.config());
        let (is_fake, board) = (fake.is_some(), fake.as_ref().map_or_else(Board::load, |f| f.board()));
        if !is_fake { board.sweep(); }
        let board_retry = (board.disk == Disk::Unread).then(|| Instant::now() + Duration::from_secs(2));
        sh.apply(&cfg);
        let live = Arc::new(Live {
            hist: Mutex::new([(0, 0); COLS]), lists: Default::default(), visible: AtomicBool::new(true), stopped: AtomicBool::new(false), still: AtomicBool::new(false),
            hwnd: AtomicIsize::new(0), cpu: AtomicU32::new(0), grace: AtomicBool::new(true), mute: AtomicBool::new(false), clip: AtomicBool::new(false), strain: AtomicBool::new(false), profiles: AtomicBool::new(false), apps_open: AtomicBool::new(false), watch: AtomicBool::new(false), rename_failed: AtomicBool::new(false), quit: AtomicBool::new(false), tick: Default::default(),
        });
        let (cmd, rx) = mpsc::channel();
        let _ = cmd.send(Cmd::EnsureEngine);
        { let (l, c, t, f) = (live.clone(), ctx.clone(), cmd.clone(), fake.clone()); std::thread::spawn(move || worker(l, c, rx, t, sh, f)); }
        { let (l, c, tx) = (live.clone(), ctx.clone(), cmd.clone()); std::thread::spawn(move || pulse(l, c, sh, tx)); }
        if let Some(f) = fake { f.feed(sh); }
        Self { sh, gen: sh.config_gen.load(Relaxed), base: cfg.clone(), cfg, live, cmd, dirty: None, unsaved: None, autostart_want: None, board, board_dirty: None, board_retry, fake: is_fake }
    }

    /// Traz para a janela o que a bandeja mudou e grava o que a janela mudou.
    pub fn sync(&mut self) {
        if self.board_dirty.is_some_and(|t| t.elapsed() >= SETTLE) || self.board_retry.is_some_and(|t| t <= Instant::now()) { self.board_now(); }
        let g = self.sh.config_gen.load(Relaxed);
        if g != self.gen {
            self.gen = g;
            let disk = Config::load();
            self.cfg = merge(&self.cfg, &self.base, disk.clone());
            self.base = disk;
            self.sh.apply(&self.cfg);
            let _ = self.cmd.send(Cmd::Refresh); // o "iniciar com o Windows" pode ter mudado
        }
        // o valor real do registro manda, menos enquanto um clique ainda esta sendo aplicado
        let l = self.live.lists.lock().unwrap().clone();
        if self.autostart_want.is_some_and(|(w, t)| (l.ready && w == l.autostart) || t.elapsed() > Duration::from_secs(3)) { self.autostart_want = None; }
        if l.ready && self.autostart_want.is_none() && self.dirty.is_none() && self.unsaved.is_none() { self.cfg.autostart = l.autostart; self.base.autostart = l.autostart; }

        if let Some(t) = self.dirty {
            if t.elapsed() >= SETTLE { self.save(); }
        } else {
            // sem escolha pendente aqui, vale a memoria: a bandeja escreve nela antes de gravar
            let on = |a: &AtomicU32| a.load(Relaxed) != 0;
            (self.cfg.enabled, self.cfg.echo_cancel, self.cfg.app_audio) = (on(&self.sh.enabled), on(&self.sh.echo), on(&self.sh.app_on));
            // com gravacao pendente, `base` continua dizendo o que falta gravar
            if self.unsaved.is_none() { (self.base.enabled, self.base.echo_cancel, self.base.app_audio) = (self.cfg.enabled, self.cfg.echo_cancel, self.cfg.app_audio); }
            if self.unsaved.is_some_and(|(t, _)| t <= Instant::now()) { self.save(); }
        }
    }
    /// Pede algo ao motor. Os sons vao pelo disco: grava antes o que mudou neles.
    pub fn send(&mut self, a: Ask, n: u32) {
        if self.fake { if a == Ask::Mute { self.sh.muted.fetch_xor(1, Relaxed); } return; }
        if self.board_dirty.is_some() { self.board_now(); }
        platform::send(a, n);
    }
    pub fn seek(&mut self, id: u32, secs: f32) {
        if self.fake { if let Some(i) = self.sh.playing.iter().position(|p| p.load(Relaxed) == id) { self.sh.playing_at[i].store((secs * 10.0) as u32, Relaxed); } return; }
        platform::seek(id, secs);
    }
    /// Grava os sons agora e avisa o motor.
    pub fn board_now(&mut self) {
        self.board_dirty = None;
        self.board_retry = None;
        if self.fake { return; }
        if self.board.disk == Disk::Unread {
            // a lista de verdade ainda esta presa: gravar agora apagaria os sons dela
            let d = Board::again();
            if d.disk == Disk::Unread { self.board_retry = Some(Instant::now() + Duration::from_secs(2)); return; }
            self.board = d.join(std::mem::take(&mut self.board));
        }
        // a tecla de uma categoria que acabou nao pode ficar presa
        let alive: Vec<String> = self.board.groups().into_iter().map(str::to_string).collect();
        self.board.group_keys.retain(|g, _| alive.contains(g));
        if self.board.save().is_ok() { platform::send(Ask::Reload, 0); } else { self.board_retry = Some(Instant::now() + Duration::from_secs(5)); }
    }
    /// Vale na hora para o motor; o disco vem 300 ms depois da ultima mudanca.
    pub fn changed(&mut self) {
        self.sh.apply(&self.cfg);
        self.dirty = Some(Instant::now());
    }
    /// Quando `sync` precisa rodar de novo para gravar o que falta. Quem tem a janela cuida disso, mesmo minimizada:
    /// o egui junta pedidos de quadro e um atraso maior poderia se perder.
    pub fn due(&self) -> Option<Instant> { self.dirty.map(|t| t + SETTLE).or(self.unsaved.map(|(t, _)| t)).into_iter().chain(self.board_dirty.map(|t| t + SETTLE)).chain(self.board_retry).min() }
    /// So por clique do usuario.
    pub fn set_autostart(&mut self, on: bool) {
        self.autostart_want = Some((on, Instant::now()));
        let _ = self.cmd.send(Cmd::Autostart(on));
    }
    fn save(&mut self) {
        self.dirty = None;
        self.cfg = merge(&self.cfg, &self.base, Config::load());
        self.sh.apply(&self.cfg); // se o motor religou no meio, leu a config antiga do disco
        if self.cfg.save().is_ok() {
            self.base = self.cfg.clone();
            self.gen = self.sh.config_gen.fetch_add(1, Relaxed).wrapping_add(1);
            self.unsaved = None;
        } else {
            let n = self.unsaved.map_or(1, |(_, n)| n.saturating_add(1));
            self.unsaved = Some((Instant::now() + Duration::from_secs(5 * n.min(6) as u64), n));
        }
    }
    pub fn save_failed(&self) -> bool { self.unsaved.is_some() || (self.board_retry.is_some() && self.board.disk != Disk::Unread) }
    pub fn close(&mut self) {
        if self.dirty.is_some() || self.unsaved.is_some() { self.save(); }
        if self.board_dirty.is_some() || self.board_retry.is_some() { self.board_now(); }
        // fechou no meio do teste: nao deixa tocando sozinho
        if (1..=3).contains(&self.sh.test_state.load(Relaxed)) { self.sh.test_stop.fetch_add(1, Relaxed); }
        self.sh.listen.store(0, Relaxed);
        self.sh.ui_alive.store(0, Relaxed);
        let _ = self.cmd.send(Cmd::Quit);
    }
    pub fn status(&self) -> Status { Status::from_u32(self.sh.status.load(Relaxed)) }
    pub fn restart_engine(&self) {
        self.live.stopped.store(false, Relaxed);
        self.live.grace.store(true, Relaxed);
        let _ = self.cmd.send(Cmd::EnsureEngine);
    }
}

fn worker(l: Arc<Live>, ctx: Context, rx: mpsc::Receiver<Cmd>, tx: mpsc::Sender<Cmd>, sh: &'static Shared, fake: Option<Fake>) {
    sys::com_init();
    // listar aparelhos custa ~5 ms de CPU: o Windows avisa quando mudam, e so por garantia olhamos a cada minuto
    let warned = fake.is_none() && sys::watch_devices(move || { let _ = tx.send(Cmd::Refresh); });
    let every = Duration::from_secs(if warned { 60 } else { 5 });
    let mut scanned: Option<Instant> = None;
    loop {
        let open = l.apps_open.load(Relaxed);
        let mut full = true;
        match rx.recv_timeout(Duration::from_secs(if open { 2 } else { 3 })) {
            Ok(Cmd::Quit) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
            // quit = o usuario pediu para sair pela bandeja: nao ressuscitar o motor
            Ok(Cmd::EnsureEngine) if fake.is_none() && sh.quit.load(Relaxed) == 0 => platform::ensure_engine(),
            Ok(Cmd::Revive) if fake.is_none() && sh.quit.load(Relaxed) == 0 => { platform::end_stuck_engine(); platform::ensure_engine(); }
            Ok(Cmd::Autostart(on)) if fake.is_none() => platform::set_autostart(on),
            Ok(Cmd::RenameCable(on)) if fake.is_none() => l.rename_failed.store(!platform::rename_cable(on), Relaxed),
            Err(_) if !l.visible.load(Relaxed) => continue,
            Err(_) => full = scanned.is_none_or(|t| t.elapsed() >= every),
            _ => {}
        }
        // plugar um headset gera varios avisos seguidos: junta todos
        if full && scanned.is_some_and(|t| t.elapsed() < Duration::from_millis(300)) { std::thread::sleep(Duration::from_millis(300)); }
        let mut later = Vec::new();
        while let Ok(c) = rx.try_recv() { if !matches!(c, Cmd::Refresh) { later.push(c); } }
        for c in later {
            match c {
                Cmd::Revive if fake.is_none() && sh.quit.load(Relaxed) == 0 => { platform::end_stuck_engine(); platform::ensure_engine(); }
                Cmd::Quit => return,
                Cmd::Autostart(on) if fake.is_none() => platform::set_autostart(on),
                Cmd::RenameCable(on) if fake.is_none() => l.rename_failed.store(!platform::rename_cable(on), Relaxed),
                Cmd::EnsureEngine if fake.is_none() && sh.quit.load(Relaxed) == 0 => platform::ensure_engine(),
                _ => {}
            }
        }
        let old = l.lists.lock().unwrap().clone();
        let new = if let Some(f) = &fake { f.lists() } else {
            // custa ~10 ms: so com a lista de apps aberta
            let apps_now = l.apps_open.load(Relaxed);
            let mut n = Lists { ready: true, blocked: sys::mic_blocked(), autostart: platform::autostart_enabled(), apps_ready: old.apps_ready || apps_now, ..(*old).clone() };
            if apps_now { n.apps = platform::list_apps(); }
            if l.profiles.load(Relaxed) { n.open = platform::windows_open(); }
            if full {
                scanned = Some(Instant::now());
                n.mics = platform::list_mics();
                n.cable = std::panic::catch_unwind(platform::cable_info).ok();
            }
            n.ears = n.cable.as_ref().filter(|c| c.installed).map_or_else(Vec::new, |c| platform::listeners(&c.mic_id, &n.mics));
            n
        };
        if l.rename_failed.load(Relaxed) { ctx.request_repaint(); }
        if new != *old { *l.lists.lock().unwrap() = Arc::new(new); ctx.request_repaint(); }
    }
}

/// Unico relogio da janela: so pede um quadro novo quando algo visivel mudou.
fn pulse(l: Arc<Live>, ctx: Context, sh: &'static Shared, cmd: mpsc::Sender<Cmd>) {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
    let (mut beat, mut beat_at) = (sh.engine_beat.load(Relaxed), Instant::now());
    let (mut sum, mut n, mut last_state) = (0.0f32, 0u32, [0u32; 22]);
    let mut pending = 0;
    let (mut ensured, mut zero_since) = (Instant::now(), Instant::now());
    let (mut vis, mut round, mut calm) = (true, 0u32, 0u32);
    let (mut clips, mut heat, mut clip_at) = (sh.clipped.load(Relaxed), 0f32, None::<Instant>);
    let (mut cuts, mut worn) = (sh.glitches.load(Relaxed), 0f32);
    // tempo sem quadros contado volta a volta: uma suspensao do PC conta como uma volta so
    let (mut stuck, mut last) = (Duration::ZERO, Instant::now());
    loop {
        let h = l.hwnd.load(Relaxed);
        // coberta ou nao: basta ver algumas vezes por segundo
        if round % 4 == 0 || !vis || h == 0 { sys::rescue(h); vis = h == 0 || sys::is_visible(h); }
        round = round.wrapping_add(1);
        let was = l.visible.swap(vis, Relaxed);
        // tudo parado ha 3 s: olha metade das vezes
        std::thread::sleep(if !vis { Duration::from_millis(400) } else if calm > 60 { TICK * 2 } else { TICK });
        if sh.quit.load(Relaxed) != 0 {
            l.quit.store(true, Relaxed);
            if let Some(f) = l.tick.get() { f(); } // o egui pode engolir o pedido com a janela minimizada
            ctx.request_repaint();
            if l.tick.get().is_none() { std::thread::sleep(TICK); continue; } // ainda abrindo
            return;
        }
        let b = sh.engine_beat.load(Relaxed);
        if l.grace.swap(false, Relaxed) { beat_at = Instant::now() + Duration::from_secs(2); }
        if b != beat { beat = b; beat_at = Instant::now(); }
        // o motor conta quadros mesmo sem mic ou sem microfone virtual: parou de contar = parou
        let quieto = Instant::now().saturating_duration_since(beat_at);
        let still = quieto > Duration::from_millis(2500);
        stuck = if still { stuck + last.elapsed().min(Duration::from_secs(1)) } else { Duration::ZERO };
        last = Instant::now();
        if stuck > Duration::from_secs(12) { stuck = Duration::ZERO; ensured = last; let _ = cmd.send(Cmd::Revive); }
        // tenta religar sozinho; so incomoda o usuario se nao adiantar
        if still && ensured.elapsed() > Duration::from_secs(5) { ensured = Instant::now(); let _ = cmd.send(Cmd::EnsureEngine); }
        l.still.store(still, Relaxed);
        l.stopped.store(quieto > Duration::from_secs(8), Relaxed);
        let c = sh.clipped.load(Relaxed);
        let hits = c.wrapping_sub(std::mem::replace(&mut clips, c));
        // falhas do som, contadas uma por volta; metade some a cada ~20 s. Uma troca de aparelho sozinha nao acusa.
        let g = sh.glitches.load(Relaxed);
        worn = worn * 0.9983 + (g != std::mem::replace(&mut cuts, g)) as u32 as f32;
        l.strain.store(worn > if l.strain.load(Relaxed) { 2.0 } else { 6.0 }, Relaxed);
        if !vis { zero_since = Instant::now(); continue; }

        // sem microfone virtual o motor ainda mede o mic enquanto a janela esta aberta
        let mic = getf(&sh.mic_level);
        let col = if still { (0, 0) } else { (level(mic), level(getf(&sh.out_level))) };
        let captures = matches!(Status::from_u32(sh.status.load(Relaxed)), Status::Running | Status::Bypass | Status::NoCable);
        if still || !captures || mic != 0.0 { zero_since = Instant::now(); }
        l.mute.store(zero_since.elapsed() > Duration::from_secs(5), Relaxed);
        // um toque no microfone nao conta: precisa bater no topo em varias leituras dentro de cerca de um segundo
        heat = heat * 0.96 + hits.min(1) as f32;
        if heat >= 4.0 { clip_at = Some(Instant::now()); }
        l.clip.store(clip_at.is_some_and(|t| t.elapsed() < Duration::from_secs(4)), Relaxed);
        let moved = {
            let mut hist = l.hist.lock().unwrap();
            let moved = hist.iter().any(|c| *c != col);
            hist.rotate_left(1);
            hist[COLS - 1] = col;
            moved
        };
        calm = if moved { 0 } else { calm.saturating_add(1) };
        if !still { sum += getf(&sh.load); }
        n += 1;
        if n == 40 {
            let v = if sum.is_finite() { sum / n as f32 * 100.0 / cores } else { 0.0 }; // ms em 10 ms -> decimos de %
            l.cpu.store(v.round() as u32, Relaxed);
            (sum, n) = (0.0, 0);
        }
        let test = sh.test_state.load(Relaxed);
        let state = [sh.status.load(Relaxed), sh.app_state.load(Relaxed), sh.enabled.load(Relaxed), sh.echo.load(Relaxed), sh.app_on.load(Relaxed),
            sh.config_gen.load(Relaxed), l.cpu.load(Relaxed), l.stopped.load(Relaxed) as u32, l.mute.load(Relaxed) as u32,
            still as u32, test, if (1..=3).contains(&test) { (getf(&sh.test_progress) * 120.0) as u32 } else { 0 },
            l.clip.load(Relaxed) as u32 | sh.other_mic.load(Relaxed) << 1 | (l.strain.load(Relaxed) as u32) << 2, sh.talking.load(Relaxed), sh.talk_key.load(Relaxed),
            sh.muted.load(Relaxed), sh.effect.load(Relaxed), sh.listen.load(Relaxed), sh.listen_state.load(Relaxed),
            sh.keys_bad.iter().fold(0, |h, p| h.wrapping_mul(31).wrapping_add(p.load(Relaxed))),
            sh.playing.iter().fold(0, |h, p| h.wrapping_mul(31).wrapping_add(p.load(Relaxed))),
            if l.watch.load(Relaxed) { sh.playing_at.iter().fold(0, |h, p| h.wrapping_mul(31).wrapping_add(p.load(Relaxed))) } else { 0 }];
        // sem foco (jogo em outro monitor), desenha metade das vezes
        pending += moved as u32;
        let due = pending >= if h == 0 || sys::is_foreground(h) { 1 } else { 2 };
        if state != last_state || !was || (due && l.tick.get().is_none()) {
            (last_state, pending) = (state, 0);
            ctx.request_repaint_after(Duration::from_millis(1)); // request_repaint() desenharia dois quadros
        } else if due {
            pending = 0;
            if let Some(f) = l.tick.get() { f(); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bandeja_e_janela_nao_se_atropelam() {
        let base = Config::default();
        let mine = Config { intensity: 0.3, ..base.clone() };
        let disk = Config { enabled: false, autostart: true, ..base.clone() };
        assert_eq!(merge(&mine, &base, disk), Config { intensity: 0.3, enabled: false, autostart: true, ..base });
    }
    #[test]
    fn nivel_do_medidor() {
        assert_eq!(level(0.0), 0);
        assert_eq!(level(f32::NAN), 0);
        assert_eq!(level(0.001), 0);
        assert_eq!(level(1.0), 255);
        assert!(level(0.03) > level(0.01));
    }
}
