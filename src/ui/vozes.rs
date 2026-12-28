//! As vozes que a pessoa monta, na aba Efeitos: varias, com nome, tecla e um codigo para mandar a um amigo.
use super::{pads::Slot, sys, tabs::{wave, GAP}, theme::{self, Pal}, view::{hint, label_value, text}, widgets::*, App};
use crate::{dsp::efeitos::{EFFECTS, MINE}, sons::{voice_code, voice_from_code, Disk, Voice, MAX_VOICES}};
use egui::{pos2, vec2, Align2, CursorIcon, Id, Rect, Sense, Stroke, StrokeKind, Ui};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Voices {
    /// a escolhida: duas vozes podem estar iguais por um momento
    open: Option<u32>,
    sure: bool,
    code: String,
    problem: Option<&'static str>,
}

#[cfg(test)]
impl Voices { pub fn set_code(&mut self, s: &str) { self.code = s.into(); } }
impl App {
    /// Quem montou a voz em uma versao antiga a encontra guardada, com nome.
    pub(super) fn keep_old_voice(&mut self) {
        let b = &mut self.m.board;
        if b.next_voice != 0 || !b.voices.is_empty() || b.disk == Disk::Unread || self.m.cfg.my_voice == [0.0; 5] { return; }
        let id = b.new_voice_id();
        b.voices.push(Voice { id, name: EFFECTS[MINE].1.into(), set: self.m.cfg.my_voice, ..Default::default() });
        self.m.board_dirty = Some(Instant::now());
    }
    /// A voz guardada que esta em uso, se for uma delas.
    fn voice_now(&self) -> Option<u32> {
        let (b, set) = (&self.m.board, self.m.cfg.my_voice);
        self.voices.open.filter(|id| b.voice(*id).is_some_and(|v| v.set == set)).or_else(|| b.voices.iter().find(|v| v.set == set).map(|v| v.id))
    }
    fn use_voice(&mut self, id: u32) {
        let Some(set) = self.m.board.voice(id).map(|v| v.set) else { return };
        self.voices = Voices { open: Some(id), ..Default::default() };
        self.m.cfg.my_voice = set;
        self.m.cfg.effect_on = true;
        self.m.cfg.effect = EFFECTS[MINE].0.into();
    }
    fn add_voice(&mut self, set: [f32; 5], name: &str) {
        let id = self.m.board.new_voice_id();
        let mut n = name.to_string();
        let mut k = 2;
        while self.m.board.find_voice(&n).is_some() { n = format!("{name} {k}"); k += 1; }
        self.m.board.voices.push(Voice { id, name: n, set, ..Default::default() });
        self.m.board_now();
        self.use_voice(id);
    }

    /// `on`: o efeito ligado e uma voz montada. Devolve se os ajustes mudaram.
    pub(super) fn voices_ui(&mut self, ui: &mut Ui, p: &Pal, on: bool) -> bool {
        let mut changed = false;
        ui.add_space(8.0);
        text(ui, "Suas vozes", theme::strong(14.0), p.text, 1);
        text(ui, "Monte as suas, cada uma com nome e tecla.", theme::body(12.5), p.text2, 1);
        ui.add_space(8.0);
        let now = if on { self.voice_now() } else { None };
        let ids: Vec<Option<u32>> = self.m.board.voices.iter().map(|v| Some(v.id)).chain((self.m.board.voices.len() < MAX_VOICES).then_some(None)).collect();
        let w = (ui.available_width() - PAD * 2.0 - GAP * 2.0) / 3.0;
        for row in ids.chunks(3) {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0 + GAP), Sense::hover());
            for (col, id) in row.iter().enumerate() {
                let q = Rect::from_min_size(pos2(r.left() + PAD + col as f32 * (w + GAP), r.top()), vec2(w, 62.0));
                let o = ui.interact(q, Id::unique(("voz", id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                let sel = id.is_some() && *id == now;
                let (bg, fg, ink) = if sel { (p.on, p.on_knob, p.on_knob) } else { (if o.hovered() { p.hover } else { p.field }, p.text, p.text2) };
                ui.painter().rect(q, 10.0, bg, Stroke::new(1.0, if sel { p.on } else { p.line }), StrokeKind::Inside);
                focus_ring(ui, &o, q, 10.0, p.focus);
                let Some(v) = id.and_then(|id| self.m.board.voice(id)) else {
                    say(&o, egui::Role::Button, "Nova voz", None);
                    let c = pos2(q.center().x, q.top() + 22.0);
                    let s = Stroke::new(2.0, p.text2);
                    ui.painter().line_segment([c - vec2(7.0, 0.0), c + vec2(7.0, 0.0)], s);
                    ui.painter().line_segment([c - vec2(0.0, 7.0), c + vec2(0.0, 7.0)], s);
                    ui.painter().text(pos2(q.center().x, q.bottom() - 9.0), Align2::CENTER_BOTTOM, "Nova voz", theme::strong(13.0), p.text);
                    if o.clicked() && self.m.board.disk != Disk::Unread {
                        // uma voz de perfil, ainda sem dono, vira o ponto de partida
                        let set = if on && now.is_none() { self.m.cfg.my_voice } else { [0.0; 5] };
                        self.add_voice(set, "Voz nova");
                        changed = true;
                    }
                    continue;
                };
                say(&o, egui::Role::RadioButton, &v.name, Some(sel));
                wave(ui, Rect::from_min_max(q.min + vec2(12.0, 9.0), pos2(q.right() - 12.0, q.top() + 33.0)), MINE, ink);
                let key = (v.key != 0).then(|| galley(ui, &sys::key_name(v.key), theme::body(11.0), ink, w * 0.4, 1));
                let g = galley(ui, &v.name, theme::strong(13.0), fg, w - 24.0 - key.as_ref().map_or(0.0, |k| k.size().x + 6.0), 1);
                let y = q.bottom() - 9.0;
                put(ui.painter(), pos2(q.left() + 12.0, y - g.size().y), g);
                if let Some(k) = key { put(ui.painter(), pos2(q.right() - 12.0 - k.size().x, y - 2.0 - k.size().y), k); }
                if o.clicked() { self.use_voice(v.id); changed = true; }
            }
        }
        if on { changed |= self.voice_editor(ui, p, now); }
        changed | self.voice_code_ui(ui, p)
    }

    fn voice_editor(&mut self, ui: &mut Ui, p: &Pal, now: Option<u32>) -> bool {
        let mut changed = false;
        let at = now.and_then(|id| self.m.board.voices.iter().position(|v| v.id == id));
        ui.add_space(4.0);
        if let Some(i) = at {
            let id = self.m.board.voices[i].id;
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
            let f = Rect::from_min_size(pos2(r.left() + PAD, r.top()), vec2(r.width() - PAD * 2.0, 36.0));
            let mut name = self.m.board.voices[i].name.clone();
            let e = field(ui, p, f, Id::unique(("nome-voz", id)), &mut name, 24, "Nome da voz");
            if e.lost_focus() && name.trim().is_empty() { name = format!("Voz {id}"); }
            if name != self.m.board.voices[i].name { self.m.board.voices[i].name = name; self.m.board_dirty = Some(Instant::now()); }
        } else if self.m.board.voices.len() < MAX_VOICES && self.m.board.disk != Disk::Unread && row_button(ui, p, "guardar-voz", "Esta voz não está guardada", "Ela veio de um perfil.", "Guardar") {
            self.add_voice(self.m.cfg.my_voice, "Voz do perfil");
            return true;
        }
        let half = |v: f32| format!("{:+}", v).replace('.', ",").replace('-', "−");
        for (i, (id, name, low, high)) in [("minha-tom", "Tom", "mais grave", "mais agudo"), ("minha-corpo", "Garganta", "maior", "menor"), ("minha-tremor", "Tremor", "", ""), ("minha-rouca", "Rouquidão", "", ""), ("minha-eco", "Eco", "", "")].into_iter().enumerate() {
            let v = &mut self.m.cfg.my_voice[i];
            let max = crate::config::MY_RANGE[i].1;
            let s = if i > 1 { format!("{}%", (*v * 100.0).round()) } else if *v == 0.0 { "a sua".into() } else { format!("{}, {}", half(*v), if *v < 0.0 { low } else { high }) };
            label_value(ui, p, name, &s, 14.0);
            changed |= slider(ui, p, id, v, if i > 1 { Scale::Linear(max) } else { Scale::Db(max) }, true);
            ui.add_space(4.0);
        }
        text(ui, "Garganta menor afina a voz sem mudar o tom; maior engrossa. Dois cliques em Tom ou Garganta voltam para a sua.", theme::body(12.5), p.text2, 3);
        let Some(i) = at else { return changed };
        let id = self.m.board.voices[i].id;
        if changed { self.voices.open = Some(id); self.m.board.voices[i].set = self.m.cfg.my_voice; self.m.board_dirty = Some(Instant::now()); }
        self.key_row(ui, p, Slot::Voice(id), "Tecla desta voz");
        let code = voice_code(&self.m.board.voices[i].set);
        let done = self.copied_cmd.as_ref().is_some_and(|(c, t)| *c == code && t.elapsed() < Duration::from_secs(2));
        if row_button(ui, p, "copiar-voz", "Mandar para um amigo", &format!("Código {code}"), if done { "Copiado" } else { "Copiar" }) && sys::copy_text(&code) {
            self.copied_cmd = Some((code, Instant::now()));
            ui.ctx().request_repaint_after(Duration::from_millis(2050));
        }
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        let bw = text_width(ui, "Excluir mesmo", theme::strong(13.0)) + 28.0;
        let b = Rect::from_min_size(pos2(r.left() + PAD, r.top()), vec2(bw, 32.0));
        if !self.voices.sure { if button(ui, Id::unique("excluir-voz"), b, "Excluir voz", p.bg, p.warn_fg, p.field_line, p.focus) { self.voices.sure = true; } }
        else {
            if button(ui, Id::unique("excluir-voz-mesmo"), b, "Excluir mesmo", p.warn_fg, p.warn_bg, p.warn_fg, p.focus) {
                self.m.board.voices.remove(i);
                self.m.board_now();
                self.voices = Voices::default();
                self.m.cfg.my_voice = [0.0; 5];
                self.m.cfg.effect_on = false;
                return true;
            }
            if button(ui, Id::unique("nao-excluir-voz"), b.translate(vec2(bw + 8.0, 0.0)), "Cancelar", p.field, p.text, p.field_line, p.focus) { self.voices.sure = false; }
        }
        ui.add_space(6.0);
        changed
    }

    fn voice_code_ui(&mut self, ui: &mut Ui, p: &Pal) -> bool {
        if self.m.board.voices.len() >= MAX_VOICES { return false; }
        ui.add_space(6.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
        let bw = 84.0;
        let f = Rect::from_min_max(pos2(r.left() + PAD, r.top()), pos2(r.right() - PAD - bw - 8.0, r.bottom()));
        let e = field(ui, p, f, Id::unique("codigo-voz"), &mut self.voices.code, 24, "Código de um amigo");
        if e.changed() { self.voices.problem = None; }
        let b = Rect::from_min_size(pos2(r.right() - PAD - bw, r.top() + 1.0), vec2(bw, 34.0));
        let typed = !self.voices.code.trim().is_empty();
        let mut go = typed && e.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if !typed { button_off(ui, b, "Trazer", p.field, p.off_knob, p.line); } else { go |= button(ui, Id::unique("trazer-voz"), b, "Trazer", p.on, p.on_knob, p.on, p.focus); }
        if let Some(t) = self.voices.problem { ui.add_space(8.0); hint(ui, p, t); }
        if !go || self.m.board.disk == Disk::Unread { return false; }
        let Some(set) = voice_from_code(&self.voices.code) else { self.voices.problem = Some("Esse código não está certo. Confira se copiou inteiro."); return false };
        self.add_voice(set, "Voz de um amigo");
        true
    }
}
