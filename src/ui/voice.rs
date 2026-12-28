//! "Testar minha voz": fala, ouve o original e depois o filtrado. O motor faz tudo; aqui so pede e mostra.
use super::{theme::{self, Pal}, widgets::*, App};
use crate::shared::{getf, Shared, Status};
use egui::{pos2, vec2, Id, Rect, Sense, Ui};
use std::{sync::atomic::Ordering::Relaxed, time::{Duration, Instant}};

/// Prazo para o motor responder a um pedido; depois disso a tela volta ao normal.
const REPLY: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stage { Idle, Waiting, Recording, Original, Filtered, Failed }

#[derive(Default)]
pub struct VoiceTest {
    /// (quando pediu, test_state naquela hora)
    asked: Option<(Instant, u32)>,
    stopped: Option<Instant>,
    /// esta janela ja pediu um teste: uma falha antiga nao aparece ao abrir
    pub seen: bool,
}
impl VoiceTest {
    /// `again`: repete a gravacao filtrada ate parar, para comparar timbres.
    pub fn start(&mut self, sh: &Shared, now: Instant, again: bool) {
        sh.listen.store(0, Relaxed); // um por vez
        *self = Self { asked: Some((now, sh.test_state.load(Relaxed))), stopped: None, seen: true };
        sh.test_loop.store(again as u32, Relaxed);
        sh.test_start.fetch_add(1, Relaxed);
    }
    pub fn stop(&mut self, sh: &Shared, now: Instant) {
        *self = Self { asked: None, stopped: Some(now), seen: false };
        sh.test_stop.fetch_add(1, Relaxed);
    }
    pub fn stage(&mut self, state: u32, now: Instant) -> Stage {
        let late = |t: Instant| now.saturating_duration_since(t) >= REPLY;
        if let Some((t, before)) = self.asked {
            if state != 0 && state != before { self.asked = None; }
            else if late(t) { self.asked = None; self.seen = false; }
            else { return Stage::Waiting; }
        }
        if let Some(t) = self.stopped {
            if state == 0 || late(t) { self.stopped = None; } else { return Stage::Idle; }
        }
        match state { 1 => Stage::Recording, 2 => Stage::Original, 3 => Stage::Filtered, 4 if self.seen => Stage::Failed, _ => Stage::Idle }
    }
}

impl App {
    pub(super) fn voice_ui(&mut self, ui: &mut Ui, p: &Pal, compare: bool) {
        self.test_ui(ui, p, compare);
        self.live_ui(ui, p);
    }
    /// Ouvir a propria voz ao vivo, do jeito que a call ouve.
    pub(super) fn live_ui(&mut self, ui: &mut Ui, p: &Pal) {
        let sh = self.m.sh;
        let (stopped, blocked, nomic, _) = self.m.trouble();
        let can = !(stopped || blocked || nomic || self.m.live.still.load(Relaxed) || self.m.status() == Status::Starting);
        let on = can && sh.listen.load(Relaxed) != 0;
        let desc = match sh.listen_state.load(Relaxed) {
            2 if on => "Não deu para tocar. Veja se há um fone ligado.",
            _ if on && sh.muted.load(Relaxed) != 0 => "Seu microfone está mudo.",
            _ if on && sh.talk().is_some() && sh.talking.load(Relaxed) == 0 => "Segure a tecla de falar para se ouvir.",
            _ if on => "Você está se ouvindo, com um pequeno atraso.",
            _ => "Use fone. Na caixa de som dá microfonia.",
        };
        let w = ui.available_width();
        let (r, _) = ui.allocate_exact_size(vec2(w, 58.0), Sense::hover());
        let bw = 84.0;
        let tw = w - PAD * 2.0 - bw - 16.0;
        put(ui.painter(), pos2(r.left() + PAD, r.top() + 1.0), galley(ui, "Ouvir minha voz ao vivo", theme::strong(14.0), p.text, tw, 1));
        put(ui.painter(), pos2(r.left() + PAD, r.top() + 21.0), galley(ui, desc, theme::body(12.5), p.text2, tw, 2));
        let br = Rect::from_min_size(pos2(r.right() - PAD - bw, r.top() + 5.0), vec2(bw, 34.0));
        let label = if on { "Parar" } else { "Ouvir" };
        if !can { return button_off(ui, br, label, p.field, p.off_knob, p.line); }
        let (bg, fg, edge) = if on { (p.on, p.on_knob, p.on) } else { (p.field, p.text, p.field_line) };
        if button(ui, Id::unique("ouvir-ao-vivo"), br, label, bg, fg, edge, p.focus) {
            let now = Instant::now();
            if !on && (1..=3).contains(&sh.test_state.load(Relaxed)) { self.voice.stop(sh, now); }
            sh.listen.store(!on as u32, Relaxed);
            ui.ctx().request_repaint_after(Duration::from_millis(1));
        }
    }
    pub(super) fn test_ui(&mut self, ui: &mut Ui, p: &Pal, compare: bool) {
        let (now, sh) = (Instant::now(), self.m.sh);
        let (stopped, blocked, nomic, nocable) = self.m.trouble();
        let can = !(stopped || blocked || nomic || self.m.live.still.load(Relaxed) || self.m.status() == Status::Starting);
        let stage = if can { self.voice.stage(sh.test_state.load(Relaxed), now) } else { Stage::Idle };
        if stage == Stage::Waiting { ui.ctx().request_repaint_after(REPLY); }

        let mute = self.m.live.mute.load(Relaxed);
        // o que esta em curso pode ter comecado em outra aba
        let again = sh.test_loop.load(Relaxed) != 0;
        let (title, desc, step) = match stage {
            Stage::Idle if can && mute && nocable => ("Testar minha voz", "Seu microfone não está mandando som. Veja se ele está ligado e sem mudo.", None),
            Stage::Idle if compare => ("Comparar com a sua voz", "Fale por 6 segundos e troque de timbre enquanto ouve. Nada é salvo.", None),
            Stage::Filtered if again => ("Tocando sua gravação", if compare { "Toque em outro timbre para comparar." } else { "Ela repete até você parar." }, Some(1)),
            Stage::Idle => ("Testar minha voz", "Fale por 6 segundos e ouça sem e com o filtro. Nada é salvo.", None),
            Stage::Waiting => ("Preparando", "Já vai começar.", Some(0)),
            Stage::Recording => ("Fale normalmente", "Gravando. Nada é salvo.", Some(0)),
            Stage::Original => ("Assim você soava", "Sem o filtro.", Some(1)),
            Stage::Filtered => ("Assim fica com o RUITANO", "A mesma fala, com o filtro.", Some(2)),
            Stage::Failed => ("Não deu para tocar o teste", "Veja se há um fone ou caixa de som ligado e tente de novo.", None),
        };
        let label = match stage { Stage::Idle => if compare { "Gravar" } else { "Testar" }, Stage::Failed => "Repetir", _ => "Parar" };

        // altura fixa: a janela nao pula entre as etapas
        let w = ui.available_width();
        let (r, _) = ui.allocate_exact_size(vec2(w, 76.0), Sense::hover());
        let bw = 84.0;
        let tw = w - PAD * 2.0 - bw - 16.0;
        let t = galley(ui, title, theme::strong(14.0), p.text, tw, 1);
        let d = galley(ui, desc, theme::body(12.5), p.text2, tw, 2);
        let block = t.size().y + 1.0 + d.size().y + if step.is_some() { 13.0 } else { 0.0 };
        let y = r.center().y - block / 2.0;
        let (dy, by) = (y + t.size().y + 1.0, y + block - 2.0);
        put(ui.painter(), pos2(r.left() + PAD, y), t);
        put(ui.painter(), pos2(r.left() + PAD, dy), d);
        if let Some(step) = step {
            let done = if stage == Stage::Waiting { 0.0 } else { let v = getf(&sh.test_progress); if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 } };
            let n = if again { 2 } else { 3 };
            let seg = (tw - 6.0 * (n - 1) as f32) / n as f32;
            for i in 0..n {
                let x = r.left() + PAD + i as f32 * (seg + 6.0);
                let bar = |to: f32, h: f32| Rect::from_min_max(pos2(x, by - h / 2.0), pos2(x + seg * to, by + h / 2.0));
                ui.painter().rect_filled(bar(1.0, 2.0), 1.0, p.field_line);
                let f = if i < step { 1.0 } else if i == step { done } else { 0.0 };
                if f > 0.0 { ui.painter().rect_filled(bar(f, 6.0), 3.0, p.on); }
            }
        }
        let br = Rect::from_min_size(pos2(r.right() - PAD - bw, r.center().y - 17.0), vec2(bw, 34.0));
        if !can { return button_off(ui, br, label, p.field, p.off_knob, p.line); }
        // sem microfone virtual, testar e o proximo passo util: botao cheio
        let (bg, fg, edge) = if nocable && matches!(stage, Stage::Idle | Stage::Failed) { (p.on, p.on_knob, p.on) } else { (p.field, p.text, p.field_line) };
        if button(ui, Id::unique("testar-voz"), br, label, bg, fg, edge, p.focus) {
            if matches!(stage, Stage::Idle | Stage::Failed) { self.voice.start(sh, now, compare) } else { self.voice.stop(sh, now) }
            ui.ctx().request_repaint_after(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn etapas_e_prazos() {
        let sh: Shared = unsafe { std::mem::zeroed() };
        let (t, mut v) = (Instant::now(), VoiceTest::default());
        let at = |ms| t + Duration::from_millis(ms);
        assert_eq!(v.stage(4, t), Stage::Idle, "falha de outra janela");
        v.start(&sh, t, false);
        assert_eq!(sh.test_start.load(Relaxed), 1);
        assert_eq!(v.stage(0, at(1900)), Stage::Waiting);
        assert_eq!(v.stage(0, at(2000)), Stage::Idle, "motor mudo por 2 s");
        v.start(&sh, t, false);
        assert_eq!(v.stage(1, at(100)), Stage::Recording);
        assert_eq!(v.stage(2, at(6000)), Stage::Original);
        assert_eq!(v.stage(3, at(12000)), Stage::Filtered);
        v.stop(&sh, at(13000));
        assert_eq!(sh.test_stop.load(Relaxed), 1);
        assert_eq!(v.stage(3, at(13100)), Stage::Idle, "parar vale na hora");
        assert_eq!(v.stage(0, at(13200)), Stage::Idle);
        v.start(&sh, t, false);
        assert_eq!(v.stage(4, at(50)), Stage::Failed);
        sh.test_state.store(4, Relaxed);
        v.start(&sh, t, false);
        assert_eq!(v.stage(4, at(50)), Stage::Waiting, "falha anterior nao responde ao novo pedido");
        assert_eq!(v.stage(1, at(90)), Stage::Recording);
    }
}
