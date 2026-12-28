//! Aba Transmitir: som de um aplicativo, os sons do usuario e o editor de cada um. Tambem a captura de teclas.
use super::{state::Lists, sys, tabs::GAP, theme::{self, Pal}, view::{hint, label_value, line, text, Hero}, widgets::*, App};
use crate::{dsp::{efeitos::EFFECTS, prontos::SOUNDS}, platform::{self, Ask}, sons::{inside, Pad, MAX_PADS, MIN_CLIP, PHOTO}};
use egui::{epaint::RectShape, pos2, vec2, Align2, Color32, ColorImage, CursorIcon, Id, Rect, Sense, Shape, Stroke, StrokeKind, TextureHandle, Ui};
use std::{collections::HashMap, path::PathBuf, sync::{atomic::{AtomicBool, AtomicU32, Ordering::Relaxed}, Arc, Mutex}, time::{Duration, Instant}};

/// De quem e a tecla que esta sendo definida.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot { Act(usize), Effect(usize), Pad(u32), Profile(u32), Voice(u32), /** sortear um som da categoria, na ordem de `Board::groups` */ Group(usize), /** segurar para falar */ Talk }
pub(super) enum Done { /** acabou de gravar */ Recorded(u32, Option<(String, f32, f32)>), /** volume medido de novo, para este trecho */ Level(u32, (f32, f32), Option<f32>), /** copia de seguranca gravada, e uma lida */ Saved(Result<PathBuf, String>), Back(Result<Box<crate::copia::Restored>, String>), Paths(Vec<PathBuf>), Sound(u32, String, Option<(String, f32, f32)>), Picture(u32, Option<String>), Peaks(u32, Option<(Vec<f32>, f32)>) }

#[derive(Default)]
pub struct Pads {
    /// som aberto no editor
    edit: Option<u32>,
    /// pediu para excluir: falta confirmar
    sure: bool,
    /// desenho do som aberto no editor: (som, barras); vazio = ainda lendo ou ilegivel
    peaks: Option<(u32, Vec<f32>)>,
    photos: HashMap<String, Option<TextureHandle>>,
    inbox: Arc<Mutex<Vec<Done>>>,
    /// sons ou fotos sendo lidos agora
    busy: Arc<AtomicU32>,
    dialog: Arc<AtomicU32>,
    problem: Option<String>,
    /// busca pelo nome
    find: String,
    capture: Option<(Slot, sys::Keys)>,
    refused: Option<(Slot, String)>,
    /// so os sons desta categoria; vazio = todos
    group: String,
    recording: Option<Arc<Recording>>,
    /// (som, trecho) cujo volume ja foi medido
    leveled: Option<(u32, (f32, f32))>,
}
#[derive(Default)]
struct Recording { stop: AtomicBool, secs: AtomicU32, level: AtomicU32 }
impl Pads {
    /// Abre o editor de um som.
    pub fn open(&mut self, id: Option<u32>) { self.edit = id; }
    #[cfg(test)]
    pub fn query(&self) -> &str { &self.find }
    /// Nenhuma tecla sendo definida.
    pub fn idle(&self) -> bool { self.capture.is_none() }
    pub fn leave(&mut self) { self.leveled = None; (self.edit, self.sure, self.capture, self.refused, self.problem) = (None, false, None, None, None); }
    /// Algo sendo lido ou gravado agora.
    pub fn busy(&self) -> bool { self.busy.load(Relaxed) != 0 }
    pub(super) fn spawn(&self, ctx: &egui::Context, f: impl FnOnce(&dyn Fn(Done)) + Send + 'static) {
        let (inbox, busy, ctx) = (self.inbox.clone(), self.busy.clone(), ctx.clone());
        busy.fetch_add(1, Relaxed);
        std::thread::spawn(move || {
            f(&|d| { inbox.lock().unwrap().push(d); ctx.request_repaint(); });
            busy.fetch_sub(1, Relaxed);
            ctx.request_repaint();
        });
    }
    /// Uma caixa de escolha por vez.
    fn ask_files(&self, ctx: &egui::Context, picture: Option<u32>) {
        if self.dialog.swap(1, Relaxed) != 0 { return; }
        let (inbox, dialog, ctx) = (self.inbox.clone(), self.dialog.clone(), ctx.clone());
        std::thread::spawn(move || {
            let v = sys::pick_files(if picture.is_some() { sys::Kind::Picture } else { sys::Kind::Sound });
            dialog.store(0, Relaxed);
            if let (Some(id), Some(f)) = (picture, v.first()) {
                let r = save_photo(id, f);
                inbox.lock().unwrap().push(Done::Picture(id, r));
            } else if !v.is_empty() { inbox.lock().unwrap().push(Done::Paths(v)); }
            ctx.request_repaint();
        });
    }
    fn photo(&mut self, ctx: &egui::Context, name: &str) -> Option<TextureHandle> {
        if let Some(t) = self.photos.get(name) { return t.clone(); }
        let t = inside(name).and_then(|p| std::fs::read(p).ok()).filter(|b| b.len() == PHOTO * PHOTO * 4)
            .map(|b| ctx.load_texture(name, ColorImage::from_rgba_premultiplied([PHOTO, PHOTO], &b), egui::TextureOptions::LINEAR));
        self.photos.insert(name.into(), t.clone());
        t
    }
}
fn is_picture(p: &std::path::Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["png", "jpg", "jpeg", "jfif", "bmp", "gif", "webp", "tif", "tiff", "heic", "avif", "ico"].contains(&e.to_ascii_lowercase().as_str()))
}
/// O nome muda a cada troca: a janela nunca mostra a foto antiga.
fn save_photo(id: u32, from: &std::path::Path) -> Option<String> {
    let px = platform::photo(from)?;
    let name = format!("foto-{id}-{}.rgba", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis());
    std::fs::create_dir_all(crate::sons::dir()).ok()?;
    std::fs::write(inside(&name)?, px).ok()?;
    Some(name)
}
/// Barras no desenho do som.
const BARS: usize = 84;
/// Minutos, segundos e decimos.
fn fine(s: f32) -> String { let d = (s * 10.0).round() as u32; format!("{}:{:02},{}", d / 600, d / 10 % 60, d % 10) }
/// Barra do arquivo inteiro, com o trecho escolhido em destaque. Arrastar so mostra; pula ao soltar.
/// Devolve (segundo mostrado, para onde pular).
fn seek_bar(ui: &mut Ui, p: &Pal, id: Id, r: Rect, at: f32, pad: &Pad, (full, rest): (Color32, Color32)) -> (f32, Option<f32>) {
    let o = ui.interact(r, id, Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
    say(&o, egui::Role::Slider, "Posição do som", None);
    let secs = pad.secs.max(0.01);
    let mouse = o.interact_pointer_pos().map(|m| ((m.x - r.left()) / r.width()).clamp(0.0, 1.0) * secs);
    let held = o.dragged() || o.is_pointer_button_down_on();
    let mut to = if o.clicked() || o.drag_stopped() { mouse } else { None };
    if o.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(o.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        let d = ui.input(|i| i.num_presses(egui::Key::ArrowRight) as f32 - i.num_presses(egui::Key::ArrowLeft) as f32) * 5.0;
        if d != 0.0 { to = Some((at + d).clamp(0.0, secs)); }
    }
    let show = to.or(if held { mouse } else { None }).unwrap_or(at);
    let (y, x_of) = (r.center().y, |t: f32| r.left() + r.width() * (t / secs).clamp(0.0, 1.0));
    let bar = |a: f32, b: f32, h: f32| Rect::from_min_max(pos2(a, y - h / 2.0), pos2(b, y + h / 2.0));
    let (s, e) = pad.clip();
    ui.painter().rect_filled(bar(r.left(), r.right(), 2.0), 1.0, rest);
    ui.painter().rect_filled(bar(x_of(s), x_of(e), 5.0), 2.5, rest);
    let from = if show >= s { s } else { 0.0 };
    ui.painter().rect_filled(bar(x_of(from), x_of(show), 5.0), 2.5, full);
    ui.painter().circle_filled(pos2(x_of(show), y), if o.hovered() || held { 7.0 } else { 5.5 }, full);
    focus_ring(ui, &o, r, 6.0, p.focus);
    (show, to)
}
fn clock(s: f32) -> String { let s = s.round().max(1.0) as u32; format!("{}:{:02}", s / 60, s % 60) }
/// Cor de quem nao tem foto: (fundo, letra).
fn tint(id: u32) -> (Color32, Color32) {
    const T: [(u32, u32); 6] = [(0x7430DC, 0xFFFFFF), (0x1F5F5B, 0xE6F4F1), (0xE8603C, 0x1D0A04), (0x2B4C8C, 0xE8EEFA), (0xB9D66B, 0x1B230A), (0xFFD11A, 0x14171A)];
    let c = |h: u32| Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8);
    let (a, b) = T[id as usize % T.len()];
    (c(a), c(b))
}

impl App {
    /// Resultados das outras threads e arquivos soltos na janela. Roda em todo quadro.
    pub(super) fn pads_poll(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        let mut todo = std::mem::take(&mut *self.pads.inbox.lock().unwrap());
        if !dropped.is_empty() {
            let (pics, sounds): (Vec<_>, Vec<_>) = dropped.into_iter().partition(|p| is_picture(p));
            if self.tab != super::tabs::Tab::Cast { self.go(super::tabs::Tab::Cast); }
            match (self.pads.edit, pics.into_iter().next()) {
                (Some(id), Some(f)) => self.pads.spawn(ctx, move |done| done(Done::Picture(id, save_photo(id, &f)))),
                (None, Some(_)) => self.pads.problem = Some("Para usar uma foto, abra o som no lápis e solte a foto lá.".into()),
                _ => {}
            }
            if !sounds.is_empty() { todo.push(Done::Paths(sounds)); }
        }
        for d in todo {
            match d {
                Done::Recorded(id, r) => {
                    self.pads.recording = None;
                    match r {
                        Some((file, secs, level)) => { self.m.board.pads.push(Pad { id, name: format!("Gravação {id}"), file, secs, level, ..Default::default() }); self.m.board_now(); self.pads.leave(); if self.tab == super::tabs::Tab::Cast { self.pads.edit = Some(id); } }
                        None => self.pads.problem = Some("Não ouvi nada para guardar. Veja se o seu microfone não está mudo.".into()),
                    }
                }
                Done::Level(id, clip, r) => if let (Some(g), Some(x)) = (r, self.m.board.pads.iter_mut().find(|x| x.id == id && x.clip() == clip)) { x.level = g; self.m.board_dirty = Some(Instant::now()); },
                Done::Saved(r) => self.backup_saved(r),
                Done::Back(r) => self.backup_back(r),
                Done::Paths(v) => {
                    self.pads.problem = None;
                    let room = MAX_PADS.saturating_sub(self.m.board.pads.len());
                    if v.len() > room { self.pads.problem = Some(format!("Cabem até {MAX_PADS} sons.")); }
                    let jobs: Vec<(u32, PathBuf)> = v.into_iter().take(room).map(|p| { self.m.board.next_id = self.m.board.next_id.max(1) + 1; (self.m.board.next_id - 1, p) }).collect();
                    self.pads.spawn(ctx, move |done| for (id, p) in jobs {
                        let name = p.file_stem().map(|s| s.to_string_lossy().replace('_', " ")).unwrap_or_default();
                        done(Done::Sound(id, name.trim().chars().take(40).collect(), platform::import(&p, id)));
                    });
                }
                Done::Sound(id, name, Some((file, secs, level))) => { self.pads.find.clear(); let ready = SOUNDS.iter().find(|s| s.0 == name && file.ends_with(".wav")); self.m.board.pads.push(Pad { id, group: ready.map_or(String::new(), |s| s.1.into()), back: ready.is_some_and(|s| s.2), name: if name.is_empty() { format!("Som {id}") } else { name }, file, secs, level, ..Default::default() }); self.m.board_now(); }
                Done::Sound(_, name, None) => self.pads.problem = Some(format!("Não consegui abrir “{name}”. O arquivo pode estar protegido, danificado ou sem som.")),
                Done::Peaks(id, r) => if let (Some((bars, secs)), Some(k)) = (r, self.pads.peaks.as_mut().filter(|k| k.0 == id)) {
                    k.1 = bars;
                    // a duracao medida ao adicionar pode ser so uma estimativa
                    if let Some(p) = self.m.board.pads.iter_mut().find(|p| p.id == id && (p.secs - secs).abs() > 0.05) { p.secs = secs; self.m.board_now(); }
                },
                Done::Picture(id, Some(f)) => { if let Some(p) = self.m.board.pads.iter_mut().find(|p| p.id == id) { p.photo = Some(f); self.m.board_now(); } }
                Done::Picture(_, None) => self.pads.problem = Some("Não consegui abrir essa foto.".into()),
            }
        }
        self.relevel(ctx);
        self.capture(ctx);
    }
    /// O trecho mudou e o mouse soltou: um pedaco baixo de um som alto precisa do volume dele, nao do arquivo todo.
    fn relevel(&mut self, ctx: &egui::Context) {
        let Some(pad) = self.pads.edit.and_then(|id| self.m.board.pad(id)) else { return };
        let now = (pad.id, pad.clip());
        if self.pads.leveled.is_none_or(|l| l.0 != now.0) { self.pads.leveled = Some(now); }
        if self.pads.leveled == Some(now) || self.pads.busy() || self.m.fake || ctx.input(|i| i.pointer.any_down()) { return; }
        self.pads.leveled = Some(now);
        if let Some(f) = inside(&pad.file) { self.pads.spawn(ctx, move |done| done(Done::Level(now.0, now.1, platform::loudness(&f, now.1)))); }
    }
    fn next_pad(&mut self) -> Option<u32> {
        if self.m.board.pads.len() >= MAX_PADS { self.pads.problem = Some(format!("Cabem até {MAX_PADS} sons.")); return None; }
        self.m.board.next_id = self.m.board.next_id.max(1) + 1;
        Some(self.m.board.next_id - 1)
    }
    /// Grava o que a call ouve; sem o microfone virtual, o microfone direto.
    fn record(&mut self, ctx: &egui::Context, lists: &Lists) {
        let Some(id) = self.next_pad() else { return };
        self.pads.problem = None;
        let mic = lists.cable.as_ref().filter(|c| c.installed && !c.mic_id.is_empty()).map(|c| c.mic_id.clone()).or(self.m.cfg.mic_id.clone());
        let r = Arc::new(Recording::default());
        self.pads.recording = Some(r.clone());
        self.pads.spawn(ctx, move |done| done(Done::Recorded(id, platform::record(mic.as_deref(), id, &r.stop, &|secs, level| { r.secs.store(secs as u32, Relaxed); r.level.store(level.to_bits(), Relaxed); }))));
    }
    /// Os que ainda faltam na lista.
    fn missing(&self) -> Vec<usize> { SOUNDS.iter().enumerate().filter(|(_, s)| !self.m.board.pads.iter().any(|p| p.name == s.0)).map(|(i, _)| i).collect() }
    fn add_ready(&mut self, ctx: &egui::Context) {
        let jobs: Vec<(usize, u32)> = self.missing().into_iter().map_while(|i| Some((i, self.next_pad()?))).collect();
        self.pads.spawn(ctx, move |done| for (i, id) in jobs { done(Done::Sound(id, SOUNDS[i].0.into(), platform::store(&SOUNDS[i].3(), id))); });
    }

    fn capture(&mut self, ctx: &egui::Context) {
        let Some((slot, keys)) = &mut self.pads.capture else { return };
        let slot = *slot;
        ctx.request_repaint_after(Duration::from_millis(25));
        let k = match if slot == Slot::Talk { keys.poll_one() } else { keys.poll() } { sys::Pressed::None => return, sys::Pressed::Cancel => { self.pads.capture = None; return } sys::Pressed::Key(k) => k };
        self.pads.capture = None;
        self.set_key(slot, k);
    }
    fn key_of(&self, s: Slot) -> u32 { match s { Slot::Voice(id) => self.m.board.voice(id).map_or(0, |v| v.key), Slot::Group(i) => self.m.board.groups().get(i).and_then(|g| self.m.board.group_keys.get(*g)).copied().unwrap_or(0), Slot::Talk => self.m.board.talk, Slot::Profile(id) => self.m.board.profile(id).map_or(0, |p| p.key), Slot::Act(i) => self.m.board.keys[i], Slot::Effect(i) => self.m.board.effect_key(EFFECTS[i].0), Slot::Pad(id) => self.m.board.pad(id).map_or(0, |p| p.key) } }
    fn set_key(&mut self, s: Slot, k: u32) {
        self.pads.refused = None;
        if k == self.key_of(s) { return; }
        let no = if k == 0 { None }
            else if s != Slot::Talk && !sys::key_ok(k) { Some(format!("{} sozinha atrapalharia a digitação. Junte Ctrl ou Alt, ou use F1 a F24.", sys::key_name(k))) }
            else if let Some(o) = self.m.board.owner(k) { Some(format!("{} já está em “{o}”.", sys::key_name(k))) }
            else if s != Slot::Talk && !sys::key_free(k) { Some(format!("{} já é usada pelo Windows ou por outro programa.", sys::key_name(k))) }
            else { None };
        if let Some(t) = no { self.pads.refused = Some((s, t)); return; }
        match s { Slot::Voice(id) => if let Some(v) = self.m.board.voices.iter_mut().find(|v| v.id == id) { v.key = k; }, Slot::Group(i) => if let Some(g) = self.m.board.groups().get(i).map(|g| g.to_string()) { if k == 0 { self.m.board.group_keys.remove(&g); } else { self.m.board.group_keys.insert(g, k); } }, Slot::Talk => self.m.board.talk = k, Slot::Profile(id) => if let Some(p) = self.m.board.profiles.iter_mut().find(|p| p.id == id) { p.key = k; }, Slot::Act(i) => self.m.board.keys[i] = k, Slot::Effect(i) => { let id = EFFECTS[i].0.to_string(); if k == 0 { self.m.board.effect_keys.remove(&id); } else { self.m.board.effect_keys.insert(id, k); } } Slot::Pad(id) => if let Some(p) = self.m.board.pads.iter_mut().find(|p| p.id == id) { p.key = k } }
        self.m.board_now();
    }
    /// Nome a esquerda; tecla, "Definir" e o X para tirar a direita.
    pub(super) fn key_row(&mut self, ui: &mut Ui, p: &Pal, s: Slot, name: &str) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
        let k = self.key_of(s);
        let on = self.pads.capture.as_ref().is_some_and(|c| c.0 == s);
        let g = galley(ui, name, theme::strong(14.0), p.text, r.width() - PAD * 2.0 - 160.0, 1);
        put(ui.painter(), pos2(r.left() + PAD, r.center().y - g.size().y / 2.0), g);
        let label = if on { "Aperte a tecla…".into() } else if k == 0 { "Definir".into() } else { sys::key_name(k) };
        let bw = (text_width(ui, &label, theme::strong(13.0)) + 28.0).max(84.0);
        let mut x = r.right() - PAD;
        if k != 0 && !on {
            let c = Rect::from_min_size(pos2(x - 30.0, r.center().y - 15.0), vec2(30.0, 30.0));
            if cross(ui, p, Id::unique(("tirar-tecla", s)), c) { self.set_key(s, 0); }
            x -= 34.0;
        }
        let b = Rect::from_min_size(pos2(x - bw, r.center().y - 16.0), vec2(bw, 32.0));
        let (bg, fg, edge) = if on { (p.on, p.on_knob, p.on) } else { (p.field, p.text, p.field_line) };
        if button(ui, Id::unique(("tecla", s)), b, &label, bg, fg, edge, p.focus) {
            self.pads.refused = None;
            self.pads.capture = if on { None } else { Some((s, sys::Keys::new())) };
            // com o foco no botao, Espaco e Enter clicariam nele em vez de virar atalho
            ui.memory_mut(|m| if let Some(f) = m.focused() { m.surrender_focus(f) });
            ui.ctx().request_repaint();
        }
        if on { text(ui, if s == Slot::Talk { "Aperte uma tecla ou um botão lateral do mouse. Esc cancela." } else { "Aperte no teclado ou no Stream Deck. Esc cancela." }, theme::body(12.5), p.text2, 1); ui.add_space(8.0); }
        if let Some((_, t)) = self.pads.refused.as_ref().filter(|r| r.0 == s) { hint(ui, p, t); ui.add_space(8.0); }
        else if !on && self.m.sh.key_bad(k) { hint(ui, p, &format!("{} não está funcionando: outro programa pegou essa tecla. Feche-o ou escolha outra.", sys::key_name(k))); ui.add_space(8.0); }
    }

    pub(super) fn cast_tab(&mut self, ui: &mut Ui, p: &Pal, h: &Hero, lists: &Lists) {
        if let Some(id) = self.pads.edit { if self.m.board.pad(id).is_some() { return self.pad_editor(ui, p, h, id); } self.pads.edit = None; }
        let playing: Vec<u32> = self.m.sh.playing.iter().map(|p| p.load(Relaxed)).filter(|p| *p != 0).collect();
        let back = playing.iter().all(|id| self.m.board.pad(*id).is_some_and(|p| p.back));
        let sub = match playing.len() { 0 => "Sons e aplicativos na sua call.".to_string(), 1 => "Tocando 1 som na call.".into(), n => format!("Tocando {n} sons na call.") };
        if self.head(ui, p, h, "Transmitir", &sub, (!back).then_some("Parar tudo")) { self.m.send(Ask::StopAll, 0); }

        let mut changed = self.app_audio(ui, p, lists);
        changed |= self.cast_effect(ui, p);
        line(ui, p);
        ui.add_space(12.0);
        label_value(ui, p, "Volume dos sons na call", &format!("{}%", (self.m.cfg.pads_volume * 100.0).round()), 14.0);
        changed |= slider(ui, p, "volume-sons", &mut self.m.cfg.pads_volume, Scale::Linear(2.0), true);
        ui.add_space(4.0);
        label_value(ui, p, "Volume dos sons no meu fone", &if self.m.cfg.pads_monitor == 0.0 { "Mudo".to_string() } else { format!("{}%", (self.m.cfg.pads_monitor * 100.0).round()) }, 14.0);
        changed |= slider(ui, p, "volume-fone", &mut self.m.cfg.pads_monitor, Scale::Linear(1.0), true);
        ui.add_space(4.0);
        line(ui, p);

        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::hover());
        ui.painter().text(pos2(r.left() + PAD, r.center().y + 2.0), Align2::LEFT_CENTER, "Seus sons", theme::strong(14.0), p.text);
        let busy = self.pads.busy.load(Relaxed) != 0;
        let b = Rect::from_min_size(pos2(r.right() - PAD - 92.0, r.center().y - 15.0), vec2(92.0, 34.0));
        let rec = self.pads.recording.clone();
        if button(ui, Id::unique("adicionar"), b, if busy && rec.is_none() { "Lendo…" } else { "Adicionar" }, p.on, p.on_knob, p.on, p.focus) && !busy { self.pads.ask_files(ui.ctx(), None); }
        let g = Rect::from_min_size(pos2(b.left() - 84.0, b.top()), vec2(76.0, 34.0));
        if rec.is_none() && busy { button_off(ui, g, "Gravar", p.field, p.off_knob, p.line); }
        else if button(ui, Id::unique("gravar"), g, if rec.is_some() { "Parar" } else { "Gravar" }, p.field, p.text, p.field_line, p.focus) {
            match &rec { Some(r) => r.stop.store(true, Relaxed), None => self.record(ui.ctx(), lists) }
        }
        if let Some(rec) = &rec {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
            let q = Rect::from_min_max(pos2(r.left() + PAD, r.top()), pos2(r.right() - PAD, r.bottom() - 10.0));
            ui.painter().rect_filled(q, 8.0, p.warn_bg);
            ui.painter().circle_filled(pos2(q.left() + 16.0, q.center().y), 5.0, p.warn_fg);
            ui.painter().text(pos2(q.left() + 30.0, q.center().y), Align2::LEFT_CENTER, format!("Gravando sua voz, {}", clock(rec.secs.load(Relaxed) as f32)), theme::strong(13.0), p.warn_fg);
            let f = (f32::from_bits(rec.level.load(Relaxed)) * 6.0).clamp(0.0, 1.0);
            let bar = Rect::from_min_max(pos2(q.right() - 96.0, q.center().y - 3.0), pos2(q.right() - 14.0, q.center().y + 3.0));
            ui.painter().rect_filled(bar, 3.0, p.warn_fg.gamma_multiply(0.25));
            ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * f, 6.0)), 3.0, p.warn_fg);
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        }
        if let Some(t) = &self.pads.problem { hint(ui, p, t); ui.add_space(10.0); }
        if self.m.board.disk == crate::sons::Disk::Unread { hint(ui, p, "Outro programa está segurando a sua lista de sons. Eles continuam guardados e voltam sozinhos."); ui.add_space(10.0); }

        if self.m.board.pads.is_empty() {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 112.0), Sense::hover());
            let q = r.shrink2(vec2(PAD, 0.0));
            ui.painter().rect(q, 10.0, p.field, Stroke::new(1.0, p.line), StrokeKind::Inside);
            let a = galley(ui, "Solte aqui um MP3, um WAV ou um áudio do WhatsApp", theme::strong(13.5), p.text, q.width() - 48.0, 2);
            let c = galley(ui, "Também vale M4A, OGG, FLAC, WMA e o som de vídeos MP4.", theme::body(12.5), p.text2, q.width() - 48.0, 2);
            let y = q.center().y - (a.size().y + c.size().y + 2.0) / 2.0;
            let ah = a.size().y;
            put(ui.painter(), pos2(q.left() + 24.0, y), a);
            put(ui.painter(), pos2(q.left() + 24.0, y + ah + 2.0), c);
        }
        // com poucos sons a busca so ocuparia lugar
        let find = if self.m.board.pads.len() >= FIND_FROM { self.find_ui(ui, p); self.pads.find.clone() } else { String::new() };
        if !self.m.board.pads.is_empty() { self.player(ui, p); }
        let w = (ui.available_width() - PAD * 2.0 - GAP * 2.0) / 3.0;
        let mut ids = self.m.board.shown(&find);
        let groups: Vec<String> = self.m.board.groups().into_iter().map(str::to_string).collect();
        if !groups.contains(&self.pads.group) { self.pads.group.clear(); }
        if !groups.is_empty() && find.is_empty() {
            self.groups_ui(ui, p, &groups);
            if !self.pads.group.is_empty() { ids.retain(|id| self.m.board.pad(*id).is_some_and(|p| p.group == self.pads.group)); }
        }
        if ids.is_empty() && !find.is_empty() { text(ui, &format!("Nenhum som com “{}”.", find.trim()), theme::body(13.0), p.text2, 2); }
        for row in ids.chunks(3) {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), w + 44.0), Sense::hover());
            if !ui.is_rect_visible(r.expand(200.0)) { continue; }
            for (col, id) in row.iter().enumerate() {
                self.pad_card(ui, p, Rect::from_min_size(pos2(r.left() + PAD + col as f32 * (w + GAP), r.top()), vec2(w, w)), *id);
            }
        }
        let left = self.missing().len();
        if left > 0 && !busy && self.m.board.disk != crate::sons::Disk::Unread {
            ui.add_space(6.0);
            let t = if left == SOUNDS.len() { format!("{left} sons prontos") } else { format!("Mais {left} sons prontos") };
            let some = self.missing().iter().take(3).map(|i| SOUNDS[*i].0).collect::<Vec<_>>().join(", ");
            if row_button(ui, p, "sons-prontos", &t, &format!("{some}{}", if left > 3 { " e outros." } else { "." }), "Colocar") { self.add_ready(ui.ctx()); }
        }
        ui.add_space(12.0);
        if changed { self.m.changed(); }
    }
    /// Etiquetas das categorias, o sorteio e a tecla dele.
    fn groups_ui(&mut self, ui: &mut Ui, p: &Pal, groups: &[String]) {
        let (left, right) = (ui.max_rect().left() + PAD, ui.max_rect().right() - PAD);
        let names: Vec<(String, &str)> = std::iter::once((String::new(), "Todos")).chain(groups.iter().map(|g| (g.clone(), g.as_str()))).collect();
        let ws: Vec<f32> = names.iter().map(|n| (text_width(ui, n.1, theme::strong(12.5)) + 24.0).min(right - left)).collect();
        let mut rows = vec![vec![]];
        let mut x = left;
        for (i, w) in ws.iter().enumerate() {
            if x + w > right && x > left { rows.push(vec![]); x = left; }
            if let Some(r) = rows.last_mut() { r.push((i, x)); }
            x += w + 6.0;
        }
        for row in rows {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
            for (i, x) in row {
                let q = Rect::from_min_size(pos2(x, r.top()), vec2(ws[i], 28.0));
                let on = names[i].0 == self.pads.group;
                let o = ui.interact(q, Id::unique(("categoria", &names[i].0)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                say(&o, egui::Role::RadioButton, names[i].1, Some(on));
                let (bg, fg) = if on { (p.on, p.on_knob) } else { (if o.hovered() { p.hover } else { p.field }, p.text) };
                ui.painter().rect(q, 14.0, bg, Stroke::new(1.0, if on { p.on } else { p.field_line }), StrokeKind::Inside);
                let g = galley(ui, names[i].1, theme::strong(12.5), fg, q.width() - 20.0, 1);
                put(ui.painter(), q.center() - g.size() / 2.0, g);
                focus_ring(ui, &o, q, 14.0, p.focus);
                if o.clicked() { self.pads.group = names[i].0.clone(); }
            }
        }
        let at = groups.iter().position(|g| *g == self.pads.group);
        let (t, d) = match at { Some(i) => (format!("Sortear {}", groups[i]), "Toca um som qualquer desta categoria."), None => ("Sortear um som".into(), "Toca um som qualquer da sua lista.") };
        if row_button(ui, p, "sortear", &t, d, "Sortear") { self.m.send(Ask::Draw, at.map_or(0, |i| i as u32 + 1)); }
        if let Some(i) = at { self.key_row(ui, p, Slot::Group(i), "Tecla para sortear"); }
        ui.add_space(6.0);
    }

    /// Campo de busca. Enter toca o primeiro da lista; Esc e o X limpam.
    fn find_ui(&mut self, ui: &mut Ui, p: &Pal) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
        let f = Rect::from_min_size(pos2(r.left() + PAD, r.top()), vec2(r.width() - PAD * 2.0, 36.0));
        ui.painter().rect_filled(f, 8.0, p.field);
        let c = pos2(f.left() + 18.0, f.center().y - 1.5);
        ui.painter().circle_stroke(c, 5.0, Stroke::new(1.6, p.text2));
        ui.painter().line_segment([c + vec2(3.7, 3.7), c + vec2(7.8, 7.8)], Stroke::new(1.8, p.text2));
        let q = Rect::from_min_max(f.min + vec2(34.0, 8.0), f.max - vec2(38.0, 8.0));
        let id = Id::unique("busca-som");
        let esc = ui.memory(|m| m.has_focus(id)) && ui.input(|i| i.key_pressed(egui::Key::Escape));
        let e = ui.new_child(egui::UiBuilder::new().max_rect(q)).add(egui::TextEdit::singleline(&mut self.pads.find).id(id).font(theme::body(14.0)).text_color(p.text).char_limit(40).frame(egui::Frame::NONE).desired_width(q.width()));
        if self.pads.find.is_empty() { ui.painter().text(pos2(q.left(), f.center().y), Align2::LEFT_CENTER, "Buscar som", theme::body(14.0), p.text2); }
        ui.painter().rect_stroke(f, 8.0, Stroke::new(if e.has_focus() { 2.0 } else { 1.0 }, if e.has_focus() { p.focus } else { p.field_line }), StrokeKind::Inside);
        if e.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !self.pads.find.trim().is_empty() {
            if let Some(id) = self.m.board.shown(&self.pads.find).first() { self.m.send(Ask::Play, *id); }
        }
        if esc { self.pads.find.clear(); }
        if !self.pads.find.is_empty() && cross(ui, p, Id::unique("limpar-busca"), Rect::from_center_size(pos2(f.right() - 19.0, f.center().y), vec2(28.0, 28.0))) { self.pads.find.clear(); }
    }

    /// O efeito da voz tambem nos sons e no aplicativo.
    fn cast_effect(&mut self, ui: &mut Ui, p: &Pal) -> bool {
        use crate::dsp::efeitos::{index_of, EFFECTS};
        let k = index_of(&self.m.cfg.effect) as usize;
        let desc = if !self.m.cfg.effect_on || k == 0 { "Usa o efeito da aba Efeitos. Nenhum ligado agora.".to_string() }
            else if self.m.cfg.cast_fx { format!("Sons e aplicativo saem com o efeito {}.", EFFECTS[k].1) }
            else { format!("Sons e aplicativo também saem com o efeito {}.", EFFECTS[k].1) };
        switch_row(ui, p, "efeito-transmitir", "Aplicar efeito no que eu transmito", &desc, &mut self.m.cfg.cast_fx)
    }

    /// Som tocando agora: em que segundo do arquivo esta.
    fn spot(&self, id: u32) -> Option<f32> { self.m.sh.playing.iter().position(|x| x.load(Relaxed) == id).map(|i| self.m.sh.playing_at[i].load(Relaxed) as f32 / 10.0) }

    /// O ultimo som que comecou, com a barra de pular. Lugar fixo: a grade nao desce debaixo do mouse.
    fn player(&mut self, ui: &mut Ui, p: &Pal) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
        let q = Rect::from_min_max(pos2(r.left() + PAD, r.top()), pos2(r.right() - PAD, r.bottom() - 10.0));
        ui.painter().rect(q, 10.0, p.field, Stroke::new(1.0, p.line), StrokeKind::Inside);
        let id = self.m.sh.playing.iter().rev().map(|x| x.load(Relaxed)).find(|x| *x != 0);
        let Some((pad, at)) = id.and_then(|id| Some((self.m.board.pad(id)?.clone(), self.spot(id)?))) else {
            ui.painter().text(q.center(), Align2::CENTER_CENTER, "Nada tocando. Clique em um som.", theme::body(12.5), p.text2);
            return;
        };
        let bar = Rect::from_min_max(pos2(q.left() + 12.0, q.top() + 28.0), pos2(q.right() - 50.0, q.bottom() - 4.0));
        let show = seek_bar(ui, p, Id::unique(("pular", pad.id)), bar, at, &pad, (p.on, p.field_line));
        let t = format!("{} / {}", clock(show.0), clock(pad.secs));
        let tw = text_width(ui, &t, theme::body(12.0));
        ui.painter().text(pos2(bar.right(), q.top() + 9.0), Align2::RIGHT_TOP, t, theme::body(12.0), p.text2);
        let n = galley(ui, &pad.name, theme::strong(13.0), p.text, bar.width() - tw - 10.0, 1);
        put(ui.painter(), pos2(bar.left(), q.top() + 8.0), n);
        let b = Rect::from_center_size(pos2(q.right() - 25.0, q.center().y), vec2(32.0, 32.0));
        if button(ui, Id::unique("parar-este"), b, "", p.field, p.text, p.field_line, p.focus) { self.m.send(Ask::StopOne, pad.id); }
        ui.painter().rect_filled(Rect::from_center_size(b.center(), vec2(11.0, 11.0)), 2.0, p.text);
        if let Some(to) = show.1 { self.m.seek(pad.id, to); }
    }

    /// Desenho do som no editor: o trecho entre as duas alcas e o que toca. Clicar no meio pula para la.
    fn clip_editor(&mut self, ui: &mut Ui, p: &Pal, pad: &mut Pad) {
        let id = pad.id;
        if self.pads.peaks.as_ref().is_none_or(|k| k.0 != id) {
            self.pads.peaks = Some((id, Vec::new()));
            if self.m.fake { self.pads.peaks = Some((id, (0..BARS).map(|i| { let t = i as f32; (0.25 + 0.75 * (t * 0.13).sin().abs()) * (0.5 + 0.5 * (t * 1.7).sin().abs()) }).collect())); }
            else if let Some(f) = inside(&pad.file) { self.pads.spawn(ui.ctx(), move |done| done(Done::Peaks(id, platform::peaks(&f, BARS)))); }
        }
        let secs = pad.secs.max(0.01);
        let at = self.spot(id);
        label_value(ui, p, "Trecho que toca", &{ let (s, e) = pad.clip(); clock(e - s) }, 14.0);
        ui.add_space(6.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::hover());
        let q = r.shrink2(vec2(PAD + 7.0, 0.0));
        let x_of = |t: f32| q.left() + q.width() * (t / secs).clamp(0.0, 1.0);
        let t_of = |x: f32| ((x - q.left()) / q.width()).clamp(0.0, 1.0) * secs;

        // o fundo primeiro: as alcas ficam por cima e ganham o clique
        let o = ui.interact(q, Id::unique(("onda", id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        say(&o, egui::Role::Slider, "Ouvir a partir daqui", None);
        let (mut s, mut e) = pad.clip();
        let grip = |ui: &mut Ui, name: &str, t: f32| {
            let h = Rect::from_center_size(pos2(x_of(t), q.center().y), vec2(16.0, 60.0));
            let g = ui.interact(h, Id::unique((name, id)), Sense::click_and_drag()).on_hover_cursor(CursorIcon::ResizeHorizontal);
            say(&g, egui::Role::Slider, if name == "alca-comeco" { "Começo do trecho" } else { "Fim do trecho" }, None);
            let mut v = t;
            if g.dragged() { if let Some(m) = g.interact_pointer_pos() { v = t_of(m.x); } }
            if g.has_focus() {
                ui.memory_mut(|m| m.set_focus_lock_filter(g.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
                v += ui.input(|i| i.num_presses(egui::Key::ArrowRight) as f32 - i.num_presses(egui::Key::ArrowLeft) as f32) * 0.1;
            }
            (g, v)
        };
        let (gs, ns) = grip(ui, "alca-comeco", s);
        let (ge, ne) = grip(ui, "alca-fim", e);
        if ns != s { s = ns.clamp(0.0, (e - MIN_CLIP).max(0.0)); }
        if ne != e { e = ne.clamp((s + MIN_CLIP).min(secs), secs); }

        let bars = self.pads.peaks.as_ref().map(|k| k.1.clone()).unwrap_or_default();
        let step = q.width() / BARS as f32;
        for i in 0..BARS {
            let t = (i as f32 + 0.5) / BARS as f32 * secs;
            let h = (bars.get(i).copied().unwrap_or(0.0) * 48.0).max(2.5);
            let c = if t < s || t > e { p.line } else if at.is_some_and(|a| t <= a) { p.on } else { p.off_knob };
            ui.painter().rect_filled(Rect::from_center_size(pos2(q.left() + (i as f32 + 0.5) * step, q.center().y), vec2(2.5, h)), 1.2, c);
        }
        for (g, t) in [(&gs, s), (&ge, e)] {
            let x = x_of(t);
            ui.painter().rect_filled(Rect::from_center_size(pos2(x, q.center().y), vec2(3.0, 60.0)), 1.5, p.on);
            let k = Rect::from_center_size(pos2(x, q.center().y), vec2(11.0, 24.0));
            ui.painter().rect(k, 5.5, p.on, Stroke::new(2.0, p.bg), StrokeKind::Outside);
            focus_ring(ui, g, k, 5.5, p.focus);
        }
        if let Some(a) = at { ui.painter().rect_filled(Rect::from_center_size(pos2(x_of(a), q.center().y), vec2(2.0, 60.0)), 1.0, p.focus); }
        if o.clicked() { if let Some(m) = o.interact_pointer_pos() {
            if at.is_none() { self.m.send(Ask::Preview, id); }
            self.m.seek(id, t_of(m.x));
        } }
        ui.add_space(6.0);

        // ajuste fino
        let w = (ui.available_width() - PAD * 2.0 - 16.0) / 2.0;
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::hover());
        for (k, name, side) in [(0, "Começa em", "comeco"), (1, "Termina em", "fim")] {
            let c = Rect::from_min_size(pos2(r.left() + PAD + k as f32 * (w + 16.0), r.top()), vec2(w, 72.0));
            ui.painter().text(pos2(c.left(), c.top() + 7.0), Align2::LEFT_TOP, name, theme::body(12.0), p.text2);
            ui.painter().text(pos2(c.left() + 66.0, c.top() + 5.0), Align2::LEFT_TOP, fine(if k == 0 { s } else { e }), theme::strong(13.5), p.text);
            let mut v = if k == 0 { s } else { e };
            let old = v;
            let y = c.top() + 30.0;
            for (j, sign, d) in [(0, "-", -0.1), (1, "+", 0.1)] {
                if button(ui, Id::unique((side, j)), Rect::from_min_size(pos2(c.left() + j as f32 * 36.0, y), vec2(32.0, 30.0)), sign, p.field, p.text, p.field_line, p.focus) { v += d; }
            }
            let here = Rect::from_min_max(pos2(c.left() + 74.0, y), pos2(c.right(), y + 30.0));
            match at { Some(a) => if button(ui, Id::unique((side, "aqui")), here, "Marcar aqui", p.field, p.text, p.field_line, p.focus) { v = a; }, None => button_off(ui, here, "Marcar aqui", p.field, p.off_knob, p.line) }
            if v != old { if k == 0 { s = v.clamp(0.0, (e - MIN_CLIP).max(0.0)) } else { e = v.clamp((s + MIN_CLIP).min(secs), secs) } }
        }
        text(ui, "Arraste as alças para cortar. Clique no desenho para ouvir dali.", theme::body(12.5), p.text2, 1);
        let new_end = if e >= secs - 0.05 { 0.0 } else { e };
        if (s, e) != pad.clip() { (pad.start, pad.end) = (if s < 0.05 { 0.0 } else { s }, new_end); }
    }

    /// Foto ou letra colorida, com os cantos arredondados.
    fn cover(&mut self, ui: &Ui, q: Rect, pad: &Pad) {
        if let Some(t) = pad.photo.as_deref().and_then(|f| self.pads.photo(ui.ctx(), f)) {
            ui.painter().add(Shape::Rect(RectShape::filled(q, 10.0, Color32::WHITE).with_texture(t.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)))));
        } else {
            let (bg, fg) = tint(pad.id);
            ui.painter().rect_filled(q, 10.0, bg);
            let c: String = pad.name.chars().find(|c| c.is_alphanumeric()).unwrap_or('♪').to_uppercase().collect();
            ui.painter().text(q.center(), Align2::CENTER_CENTER, c, theme::title(q.width() * 0.4), fg);
        }
    }

    fn pad_card(&mut self, ui: &mut Ui, p: &Pal, q: Rect, id: u32) {
        let Some(pad) = self.m.board.pad(id).cloned() else { return };
        let o = ui.interact(q, Id::unique(("som", id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        say(&o, egui::Role::Button, &pad.name, None);
        let at = self.spot(id);
        self.cover(ui, q, &pad);
        if let Some(t) = at {
            ui.painter().rect_filled(q, 10.0, Color32::from_black_alpha(120));
            ui.painter().rect_filled(Rect::from_center_size(q.center(), vec2(26.0, 26.0)), 4.0, Color32::WHITE);
            let f = if pad.secs > 0.0 { (t / pad.secs).clamp(0.0, 1.0) } else { 0.0 };
            let bar = Rect::from_min_max(pos2(q.left() + 10.0, q.bottom() - 14.0), pos2(q.right() - 10.0, q.bottom() - 9.0));
            ui.painter().rect_filled(bar, 2.5, Color32::from_white_alpha(90));
            ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * f, 5.0)), 2.5, Color32::WHITE);
        } else if o.hovered() {
            ui.painter().rect_filled(q, 10.0, Color32::from_black_alpha(70));
            let c = q.center();
            ui.painter().add(Shape::convex_polygon(vec![c + vec2(-9.0, -13.0), c + vec2(14.0, 0.0), c + vec2(-9.0, 13.0)], Color32::WHITE, Stroke::NONE));
        }
        focus_ring(ui, &o, q, 10.0, p.focus);
        if o.clicked() { self.m.send(Ask::Play, id); }

        let e = Rect::from_min_size(pos2(q.right() - 33.0, q.top() + 5.0), vec2(28.0, 28.0));
        let eo = ui.interact(e, Id::unique(("editar", id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        say(&eo, egui::Role::Button, &format!("Editar {}", pad.name), None);
        ui.painter().circle_filled(e.center(), 13.0, Color32::from_black_alpha(if eo.hovered() { 235 } else { 165 }));
        let c = e.center();
        let s = Stroke::new(2.6, Color32::WHITE);
        ui.painter().line_segment([c + vec2(-3.0, 3.0), c + vec2(3.6, -3.6)], s);
        ui.painter().line_segment([c + vec2(-5.2, 5.2), c + vec2(-3.9, 3.9)], Stroke::new(1.6, Color32::WHITE));
        focus_ring(ui, &eo, e, 14.0, p.focus);
        if eo.clicked() { self.pads.leave(); self.pads.edit = Some(id); }

        let f = Rect::from_min_size(q.min + vec2(5.0, 5.0), vec2(28.0, 28.0));
        let fo = ui.interact(f, Id::unique(("favorito", id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        say(&fo, egui::Role::Button, &format!("Favorito {}", pad.name), Some(pad.fav));
        if pad.fav || fo.has_focus() || ui.rect_contains_pointer(q) {
            ui.painter().circle_filled(f.center(), 13.0, Color32::from_black_alpha(if fo.hovered() { 235 } else { 165 }));
            star(ui, f.center(), 8.0, pad.fav);
            focus_ring(ui, &fo, f, 14.0, p.focus);
        }
        if fo.clicked() {
            if let Some(x) = self.m.board.pads.iter_mut().find(|x| x.id == id) { x.fav = !x.fav; }
            self.m.board_dirty = Some(Instant::now());
        }

        let n = galley(ui, &pad.name, theme::strong(13.0), p.text, q.width(), 1);
        put(ui.painter(), pos2(q.left(), q.bottom() + 4.0), n);
        let d = if pad.key != 0 { sys::key_name(pad.key) } else if pad.back { "Fundo".into() } else { let (s, e) = pad.clip(); clock(e - s) };
        let d = galley(ui, &d, theme::body(12.0), p.text2, q.width(), 1);
        put(ui.painter(), pos2(q.left(), q.bottom() + 21.0), d);
    }

    fn pad_editor(&mut self, ui: &mut Ui, p: &Pal, h: &Hero, id: u32) {
        let Some(i) = self.m.board.pads.iter().position(|x| x.id == id) else { return };
        let mut pad = self.m.board.pads[i].clone();
        let old = pad.clone();
        if self.head(ui, p, h, "Editar som", &format!("Dura {}.", clock(pad.secs)), Some("Pronto")) || (self.pads.capture.is_none() && ui.input(|i| i.key_pressed(egui::Key::Escape))) { return self.pads.leave(); }
        ui.add_space(16.0);
        if let Some(t) = &self.pads.problem { hint(ui, p, t); ui.add_space(12.0); }

        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 104.0), Sense::hover());
        let q = Rect::from_min_size(pos2(r.left() + PAD, r.top()), vec2(104.0, 104.0));
        self.cover(ui, q, &pad);
        let x = q.right() + 16.0;
        let wide = r.right() - PAD - x;
        ui.painter().text(pos2(x, r.top()), Align2::LEFT_TOP, "Nome", theme::strong(13.0), p.text);
        let f = Rect::from_min_size(pos2(x, r.top() + 21.0), vec2(wide, 36.0));
        ui.painter().rect_filled(f, 8.0, p.field);
        let mut name = pad.name.clone();
        let e = ui.new_child(egui::UiBuilder::new().max_rect(f.shrink2(vec2(10.0, 8.0)))).add(egui::TextEdit::singleline(&mut name).id(Id::unique("nome-som")).font(theme::body(14.0)).text_color(p.text).char_limit(40).frame(egui::Frame::NONE).desired_width(wide - 20.0));
        ui.painter().rect_stroke(f, 8.0, Stroke::new(if e.has_focus() { 2.0 } else { 1.0 }, if e.has_focus() { p.focus } else { p.field_line }), StrokeKind::Inside);
        if e.changed() { pad.name = name; }
        if e.lost_focus() && pad.name.trim().is_empty() { pad.name = format!("Som {id}"); }
        let half = if pad.photo.is_some() { (wide - 8.0) / 2.0 } else { wide };
        let b = Rect::from_min_size(pos2(x, r.bottom() - 34.0), vec2(half, 34.0));
        if button(ui, Id::unique("trocar-foto"), b, if pad.photo.is_some() { "Trocar foto" } else { "Escolher foto" }, p.field, p.text, p.field_line, p.focus) { self.pads.problem = None; self.pads.ask_files(ui.ctx(), Some(id)); }
        if pad.photo.is_some() && button(ui, Id::unique("tirar-foto"), b.translate(vec2(half + 8.0, 0.0)), "Tirar foto", p.field, p.text, p.field_line, p.focus) { pad.photo = None; }

        ui.add_space(16.0);
        label_value(ui, p, "Volume deste som", &format!("{}%", (pad.volume * 100.0).round()), 14.0);
        slider(ui, p, "volume-som", &mut pad.volume, Scale::Linear(2.0), true);
        ui.add_space(4.0);
        line(ui, p);
        ui.add_space(12.0);
        self.clip_editor(ui, p, &mut pad);
        ui.add_space(12.0);
        line(ui, p);
        self.key_row(ui, p, Slot::Pad(id), "Tecla de atalho");
        self.copy_row(ui, p, "Comando para o Stream Deck", &format!("--tocar {id}"));
        ui.add_space(4.0);
        line(ui, p);
        switch_row(ui, p, "favorito", "Favorito", "Fica no começo da lista.", &mut pad.fav);
        switch_row(ui, p, "fundo", "Som de fundo", "Fica repetindo por baixo da sua voz. “Parar tudo” não o tira.", &mut pad.back);
        if !pad.back { switch_row(ui, p, "repetir", "Repetir sem parar", "", &mut pad.repeat); }
        switch_row(ui, p, "recomecar", "Apertar de novo recomeça", if pad.restart { "" } else { "Agora, apertar de novo para o som." }, &mut pad.restart);
        line(ui, p);
        ui.add_space(12.0);
        text(ui, "Categoria", theme::strong(14.0), p.text, 1);
        ui.add_space(6.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
        field(ui, p, Rect::from_min_size(pos2(r.left() + PAD, r.top()), vec2(r.width() - PAD * 2.0, 36.0)), Id::unique("categoria-som"), &mut pad.group, 20, "Memes, Jogo, Música…");
        let others: Vec<String> = self.m.board.groups().into_iter().filter(|g| *g != pad.group && !pad.group.contains(g)).take(3).map(str::to_string).collect();
        if !others.is_empty() {
            ui.add_space(8.0);
            let names: Vec<&str> = others.iter().map(String::as_str).collect();
            if let Some(i) = choose(ui, p, "categorias", &names, usize::MAX) { pad.group = others[i].clone(); }
        }
        ui.add_space(12.0);
        line(ui, p);

        ui.add_space(14.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        let on = self.m.sh.playing.iter().any(|x| x.load(Relaxed) == id);
        let w = (r.width() - PAD * 2.0 - 16.0) / 3.0;
        let cell = |k: usize| Rect::from_min_size(pos2(r.left() + PAD + k as f32 * (w + 8.0), r.top()), vec2(w, 34.0));
        if button(ui, Id::unique("ouvir"), cell(0), if on { "Parar" } else { "Ouvir só eu" }, p.on, p.on_knob, p.on, p.focus) { self.m.send(if on { Ask::StopOne } else { Ask::Preview }, id); }
        let mut go = None;
        for (k, name, to) in [(1, "Mover antes", self.m.board.beside(i, false)), (2, "Mover depois", self.m.board.beside(i, true))] {
            if to.is_none() { button_off(ui, cell(k), name, p.field, p.off_knob, p.line) } else if button(ui, Id::unique(name), cell(k), name, p.field, p.text, p.field_line, p.focus) { go = to; }
        }
        ui.add_space(8.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        let bw = text_width(ui, "Excluir mesmo", theme::strong(13.0)) + 28.0;
        let b = Rect::from_min_size(pos2(r.left() + PAD, r.top()), vec2(bw, 34.0));
        if !self.pads.sure { if button(ui, Id::unique("excluir"), b, "Excluir som", p.bg, p.warn_fg, p.field_line, p.focus) { self.pads.sure = true; } }
        else {
            if button(ui, Id::unique("excluir-mesmo"), b, "Excluir mesmo", p.warn_fg, p.warn_bg, p.warn_fg, p.focus) {
                self.m.send(Ask::StopOne, id);
                self.m.board.pads.remove(i);
                self.m.board_now();
                return self.pads.leave();
            }
            if button(ui, Id::unique("nao-excluir"), b.translate(vec2(bw + 8.0, 0.0)), "Cancelar", p.field, p.text, p.field_line, p.focus) { self.pads.sure = false; }
        }
        ui.add_space(16.0);
        // a tecla pode ter mudado agora mesmo, direto na lista
        pad.key = self.m.board.pads[i].key;
        if pad != old {
            if pad.photo != old.photo { if let Some(f) = &old.photo { self.pads.photos.remove(f); } }
            self.m.board.pads[i] = pad;
            self.m.board_dirty = Some(Instant::now());
        }
        if let Some(k) = go { self.m.board.pads.swap(i, k); self.m.board_now(); }
    }
}
/// Quantos sons fazem a busca aparecer: mais de uma fileira.
const FIND_FROM: usize = 4;
/// Estrela cheia (favorito) ou so o contorno. A cheia e feita de partes convexas que se cobrem.
fn star(ui: &Ui, c: egui::Pos2, r: f32, full: bool) {
    let at = |k: usize| { let (s, co) = (k as f32 * std::f32::consts::PI / 5.0).sin_cos(); c + vec2(s, -co) * if k % 2 == 0 { r } else { r * 0.45 } };
    if !full { ui.painter().add(Shape::closed_line((0..10).map(at).collect(), Stroke::new(1.4, Color32::WHITE))); return; }
    let y = Color32::from_rgb(0xFF, 0xD1, 0x1A);
    for k in [0, 2, 4, 6, 8] { ui.painter().add(Shape::convex_polygon(vec![at(k), at(k + 1), c, at(k + 9)], y, Stroke::NONE)); }
    ui.painter().add(Shape::convex_polygon([1, 3, 5, 7, 9].map(at).to_vec(), y, Stroke::NONE));
}
fn cross(ui: &mut Ui, p: &Pal, id: Id, r: Rect) -> bool {
    let o = ui.interact(r, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    say(&o, egui::Role::Button, "Tirar", None);
    if o.hovered() { ui.painter().rect_filled(r, 8.0, p.hover); }
    let (c, s) = (r.center(), Stroke::new(1.6, p.text2));
    ui.painter().line_segment([c + vec2(-4.5, -4.5), c + vec2(4.5, 4.5)], s);
    ui.painter().line_segment([c + vec2(-4.5, 4.5), c + vec2(4.5, -4.5)], s);
    focus_ring(ui, &o, r, 8.0, p.focus);
    o.clicked()
}
