//! Perfis: um conjunto de ajustes para cada situacao, trocado de uma vez.
use super::{pads::Slot, tabs::Tab, theme::{self, Pal}, view::{hint, line, text, Hero}, widgets::*, App};
use crate::{config::Settings, dsp::{efeitos::{self, EFFECTS}, timbre::{self, PRESETS}}, sons::{Profile, MAX_PROFILES}};
use egui::{pos2, vec2, Id, Rect, Sense, Stroke, StrokeKind, Ui};
use std::time::Instant;

/// O que o perfil faz, em uma ou duas linhas.
fn summary(s: &Settings) -> String {
    let mut v = vec![if s.enabled { format!("Filtro {}", (s.intensity * 100.0).round()) } else { "Filtro desligado".into() }];
    v.push(if s.auto_volume { "volume automático".into() } else { format!("volume {}%", (s.voice_volume * 100.0).round()) });
    v.push(format!("timbre {}", PRESETS[timbre::index_of(&s.tone) as usize].name));
    let e = efeitos::index_of(&s.effect) as usize;
    if s.effect_on && e != 0 { v.push(format!("efeito {}", EFFECTS[e].1)); }
    if s.push_talk { v.push("apertar para falar".into()); }
    if s.echo_cancel { v.push("sem eco".into()); }
    v.join(", ") + "."
}

impl App {
    fn current(&self) -> Option<&Profile> { let now = self.m.cfg.settings(); self.m.board.profiles.iter().find(|p| p.set.same(&now)) }
    /// Linha na aba Voz que leva aos perfis.
    pub(super) fn profiles_row(&mut self, ui: &mut Ui, p: &Pal) {
        let w = ui.available_width();
        let (r, _) = ui.allocate_exact_size(vec2(w, 58.0), Sense::hover());
        let bw = 84.0;
        let tw = w - PAD * 2.0 - bw - 16.0;
        let sub = match self.current() { Some(c) => format!("Usando {}.", c.name), None => "Um jeito para jogo, outro para reunião.".into() };
        put(ui.painter(), pos2(r.left() + PAD, r.top() + 10.0), galley(ui, "Perfis", theme::strong(14.0), p.text, tw, 1));
        put(ui.painter(), pos2(r.left() + PAD, r.top() + 30.0), galley(ui, &sub, theme::body(12.5), p.text2, tw, 1));
        let b = Rect::from_min_size(pos2(r.right() - PAD - bw, r.center().y - 17.0), vec2(bw, 34.0));
        if button(ui, Id::unique("abrir-perfis"), b, "Abrir", p.field, p.text, p.field_line, p.focus) { self.go(Tab::Profiles); }
    }
    pub(super) fn profiles_tab(&mut self, ui: &mut Ui, p: &Pal, h: &Hero) {
        let now = self.m.cfg.settings();
        let sub = match self.current() { Some(c) => format!("Usando {}.", c.name), None => "Troque todos os ajustes de uma vez.".into() };
        let typing = ui.memory(|m| m.focused().is_some());
        if self.head(ui, p, h, "Perfis", &sub, Some("Voltar")) || (self.pads.idle() && !typing && ui.input(|i| i.key_pressed(egui::Key::Escape))) { return self.go(Tab::Voice); }
        ui.add_space(14.0);
        text(ui, "Deixe a voz do jeito que você quer nas outras abas e guarde aqui. O perfil lembra filtro, volumes, timbre, efeito e apertar para falar. O microfone escolhido não muda.", theme::body(12.5), p.text2, 4);
        ui.add_space(12.0);
        let n = self.m.board.profiles.len();
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
        let b = Rect::from_min_size(pos2(r.left() + PAD, r.top()), vec2(r.width() - PAD * 2.0, 38.0));
        if n >= MAX_PROFILES { button_off(ui, b, &format!("Cabem até {MAX_PROFILES} perfis"), p.field, p.off_knob, p.line); }
        else if button(ui, Id::unique("novo-perfil"), b, "Guardar os ajustes de agora", p.on, p.on_knob, p.on, p.focus) {
            let id = self.m.board.new_profile_id();
            let name = ["Jogo", "Reunião", "Música"].into_iter().find(|n| self.m.board.find_profile(n).is_none()).map_or_else(|| format!("Perfil {id}"), str::to_string);
            self.m.board.profiles.push(Profile { id, name, set: now.clone(), ..Default::default() });
            self.m.board_now();
        }
        ui.add_space(8.0);
        if self.m.board.profiles.iter().any(|p| !p.app.is_empty()) {
            if switch_row(ui, p, "perfil-sozinho", "Trocar sozinho", "O perfil entra quando o programa dele abre na frente e sai quando ele fecha.", &mut self.m.cfg.auto_profile) { self.m.changed(); }
        }
        ui.add_space(6.0);
        if self.m.board.disk == crate::sons::Disk::Unread { hint(ui, p, "Outro programa está segurando a sua lista de perfis. Eles continuam guardados e voltam sozinhos."); ui.add_space(10.0); }
        let ids: Vec<u32> = self.m.board.profiles.iter().map(|p| p.id).collect();
        for id in ids { line(ui, p); ui.add_space(14.0); self.profile_card(ui, p, id, &now); ui.add_space(14.0); }
    }
    /// O jogo ou programa que liga este perfil sozinho.
    fn profile_app(&mut self, ui: &mut Ui, p: &Pal, i: usize, id: u32) {
        let l = self.m.live.lists.lock().unwrap().clone();
        let app = self.m.board.profiles[i].app.clone();
        let mut open = l.open.clone();
        if !app.is_empty() && !open.iter().any(|a| a.0.eq_ignore_ascii_case(&app)) { open.insert(0, (app.clone(), app.trim_end_matches(".exe").into())); }
        let name = open.iter().find(|a| a.0.eq_ignore_ascii_case(&app)).filter(|_| !app.is_empty()).map(|a| a.1.clone());
        let mut items = vec![Item { label: "Nenhum".into(), note: "Só troca quando você mandar".into(), selected: app.is_empty() }];
        items.extend(open.iter().map(|a| Item { label: a.1.clone(), note: a.0.clone(), selected: a.0.eq_ignore_ascii_case(&app) }));
        let now = name.map_or("Ligar sozinho com um jogo ou programa".to_string(), |n| format!("Liga sozinho com {n}"));
        let (r, pick) = select(ui, p, &format!("programa-do-perfil-{id}"), &now, &items, "");
        if r.clicked() { let _ = self.m.cmd.send(super::state::Cmd::Refresh); }
        let Some(k) = pick else { return };
        let exe = if k == 0 { String::new() } else { open[k - 1].0.clone() };
        // um programa liga um perfil so
        if !exe.is_empty() { for o in &mut self.m.board.profiles { if o.app.eq_ignore_ascii_case(&exe) { o.app.clear(); } } }
        self.m.board.profiles[i].app = exe;
        self.m.board_now();
    }
    fn profile_card(&mut self, ui: &mut Ui, p: &Pal, id: u32, now: &Settings) {
        let Some(i) = self.m.board.profiles.iter().position(|x| x.id == id) else { return };
        let on = self.m.board.profiles[i].set.same(now);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
        let bw = 84.0;
        let f = Rect::from_min_max(pos2(r.left() + PAD, r.top()), pos2(r.right() - PAD - bw - 8.0, r.bottom()));
        ui.painter().rect_filled(f, 8.0, p.field);
        let mut name = self.m.board.profiles[i].name.clone();
        let q = f.shrink2(vec2(10.0, 8.0));
        let e = ui.new_child(egui::UiBuilder::new().max_rect(q)).add(egui::TextEdit::singleline(&mut name).id(Id::unique(("nome-perfil", id))).font(theme::strong(14.0)).text_color(p.text).char_limit(24).frame(egui::Frame::NONE).desired_width(q.width()));
        ui.painter().rect_stroke(f, 8.0, Stroke::new(if e.has_focus() { 2.0 } else { 1.0 }, if e.has_focus() { p.focus } else { p.field_line }), StrokeKind::Inside);
        if e.lost_focus() && name.trim().is_empty() { name = format!("Perfil {id}"); }
        if name != self.m.board.profiles[i].name { self.m.board.profiles[i].name = name; self.m.board_dirty = Some(Instant::now()); }
        let b = Rect::from_min_size(pos2(r.right() - PAD - bw, r.top() + 1.0), vec2(bw, 34.0));
        if on { button_off(ui, b, "Em uso", p.on, p.on_knob, p.on); }
        else if button(ui, Id::unique(("usar-perfil", id)), b, "Usar", p.field, p.text, p.field_line, p.focus) {
            let set = self.m.board.profiles[i].set.clone();
            self.m.cfg.wear(&set);
            self.m.changed();
        }
        ui.add_space(8.0);
        text(ui, &summary(&self.m.board.profiles[i].set), theme::body(12.5), p.text2, 2);
        self.key_row(ui, p, Slot::Profile(id), "Tecla");
        self.profile_app(ui, p, i, id);
        ui.add_space(10.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        let b = Rect::from_min_size(pos2(r.left() + PAD, r.top()), vec2(222.0, 32.0));
        let x = Rect::from_min_max(pos2(b.right() + 8.0, r.top()), pos2(r.right() - PAD, r.bottom()));
        if self.sure == Some((id, true)) && !on {
            if button(ui, Id::unique(("perfil-trocar-mesmo", id)), b, "Trocar mesmo", p.on, p.on_knob, p.on, p.focus) { self.sure = None; self.m.board.profiles[i].set = now.clone(); self.m.board_now(); }
            if button(ui, Id::unique(("perfil-nao-trocar", id)), x, "Cancelar", p.field, p.text, p.field_line, p.focus) { self.sure = None; }
            return;
        }
        if self.sure == Some((id, false)) {
            if button(ui, Id::unique(("perfil-excluir-mesmo", id)), b, "Excluir mesmo", p.warn_fg, p.warn_bg, p.warn_fg, p.focus) { self.sure = None; self.m.board.profiles.remove(i); self.m.board_now(); }
            if button(ui, Id::unique(("perfil-nao-excluir", id)), x, "Cancelar", p.field, p.text, p.field_line, p.focus) { self.sure = None; }
            return;
        }
        if on { button_off(ui, b, "Guardado como está agora", p.bg, p.text2, p.line); }
        else if button(ui, Id::unique(("perfil-guardar", id)), b, "Trocar pelos ajustes de agora", p.field, p.text, p.field_line, p.focus) { self.sure = Some((id, true)); }
        if button(ui, Id::unique(("perfil-excluir", id)), x, "Excluir", p.bg, p.warn_fg, p.field_line, p.focus) { self.sure = Some((id, false)); }
    }
}
