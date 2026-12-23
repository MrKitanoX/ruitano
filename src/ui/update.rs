//! Aviso de versao nova e botao de atualizar. O trabalho fica em `platform::update`, noutra thread.
use super::{theme::{self, Pal}, view::hint, widgets::*, App};
use crate::platform::update::{self, Release};
use egui::{pos2, vec2, Id, Rect, Sense, Ui};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub enum Stage { #[default] Idle, Checking, Latest, Found(Release), Loading(f32), Failed(String, Option<Release>) }
#[derive(Clone, Default)]
pub struct Updater(Arc<Mutex<Stage>>);
impl Updater {
    pub fn stage(&self) -> Stage { self.0.lock().unwrap().clone() }
    pub fn set(&self, s: Stage) { *self.0.lock().unwrap() = s; }
    /// `quiet`: busca automatica; sem internet, nao incomoda.
    pub fn check(&self, ctx: &egui::Context, quiet: bool) {
        if matches!(self.stage(), Stage::Checking | Stage::Loading(_)) { return; }
        self.set(Stage::Checking);
        let (me, ctx) = (self.clone(), ctx.clone());
        std::thread::spawn(move || {
            me.set(match update::check() { Ok(Some(r)) => Stage::Found(r), Ok(None) => Stage::Latest, Err(_) if quiet => Stage::Idle, Err(e) => Stage::Failed(e, None) });
            ctx.request_repaint();
        });
    }
    fn install(&self, ctx: &egui::Context, r: Release) {
        self.set(Stage::Loading(0.0));
        let (me, ctx) = (self.clone(), ctx.clone());
        std::thread::spawn(move || {
            let step = |f| { me.set(Stage::Loading(f)); ctx.request_repaint(); };
            if let Err(e) = update::install(&r, &step) { me.set(Stage::Failed(e, Some(r))); ctx.request_repaint(); }
        });
    }
}

impl App {
    /// Na aba Voz so aparece quando ha algo a fazer; na Sobre, sempre.
    pub(super) fn update_ui(&mut self, ui: &mut Ui, p: &Pal, always: bool) {
        let st = self.update.stage();
        let (title, desc, label) = match &st {
            Stage::Found(r) => (format!("Versão {} disponível", r.version), "Baixa, troca e abre de novo. A voz para por alguns segundos.", Some("Atualizar")),
            Stage::Loading(f) if *f < 1.0 => (format!("Baixando {}%", (f * 100.0) as u32), "Pode continuar falando.", None),
            Stage::Loading(_) => ("Trocando a versão".into(), "O RUITANO vai fechar e abrir de novo.", None),
            Stage::Failed(_, Some(_)) => ("A atualização não terminou".into(), "Você continua na versão atual.", Some("Tentar")),
            _ if !always => return,
            Stage::Checking => ("Atualização".into(), "Procurando no GitHub…", None),
            Stage::Latest => ("Atualização".into(), "Você está na versão mais nova.", Some("Procurar")),
            _ => ("Atualização".into(), "Veja se saiu uma versão nova no GitHub.", Some("Procurar")),
        };
        let w = ui.available_width();
        let (r, _) = ui.allocate_exact_size(vec2(w, 72.0), Sense::hover());
        if !always { ui.painter().rect_filled(r, 0.0, p.hover); }
        let bw = 92.0;
        let tw = w - PAD * 2.0 - if label.is_some() { bw + 16.0 } else { 0.0 };
        let (t, d) = (galley(ui, &title, theme::strong(14.0), p.text, tw, 1), galley(ui, desc, theme::body(12.5), p.text2, tw, 2));
        let (th, dh) = (t.size().y, d.size().y);
        let y = r.center().y - (th + dh + 1.0) / 2.0;
        put(ui.painter(), pos2(r.left() + PAD, y), t);
        put(ui.painter(), pos2(r.left() + PAD, y + th + 1.0), d);
        if let Stage::Loading(f) = st { ui.painter().rect_filled(Rect::from_min_size(pos2(r.left(), r.bottom() - 4.0), vec2(w * f, 4.0)), 0.0, p.on); }
        if let Some(l) = label {
            let b = Rect::from_min_size(pos2(r.right() - PAD - bw, r.center().y - 17.0), vec2(bw, 34.0));
            let go = matches!(st, Stage::Found(_) | Stage::Failed(_, Some(_)));
            let (bg, fg, edge) = if go { (p.on, p.on_knob, p.on) } else { (p.field, p.text, p.field_line) };
            if button(ui, Id::unique("atualizar"), b, l, bg, fg, edge, p.focus) {
                match &st { Stage::Found(r) | Stage::Failed(_, Some(r)) => self.update.install(ui.ctx(), r.clone()), _ => self.update.check(ui.ctx(), false) }
            }
        }
        if let Stage::Failed(e, _) = &st { hint(ui, p, e); ui.add_space(8.0); }
    }
}
