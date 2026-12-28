//! Primeiros passos, no alto da aba Voz: o que falta para a call ouvir a voz limpa. Cada passo se marca sozinho.
use super::{state::Lists, sys, theme::{self, Pal}, view::text, widgets::*, App, WIDTH};
use egui::{pos2, vec2, Id, Rect, Sense, Stroke, Ui};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Start {
    heard: bool,
    called: bool,
    /// onde fica a escolha no Discord
    how: bool,
}
/// Voz de verdade, e nao o ruido do quarto.
const SPEECH: f32 = 0.03;

impl App {
    pub(super) fn start_ui(&mut self, ui: &mut Ui, p: &Pal, lists: &Lists) {
        if self.m.cfg.setup_done || !lists.ready { return; }
        let sh = self.m.sh;
        let cable = lists.cable.as_ref().is_some_and(|c| c.installed);
        self.start.heard |= crate::shared::getf(&sh.mic_level) > SPEECH;
        self.start.called |= lists.ears.iter().any(|l| l.clean);
        let steps = [
            (cable, "Microfone virtual", if cable { "Instalado." } else { "Falta instalar. Veja o aviso acima." }.to_string()),
            (self.start.heard, "Sua voz", if self.start.heard { "Estou ouvindo você." } else { "Fale alguma coisa. Se nada acontecer, troque o microfone mais abaixo." }.to_string()),
            (self.start.called, "O app de call", match lists.ears.iter().find(|l| l.clean) { Some(l) => format!("{} já recebe sua voz limpa.", l.title), None if self.start.called => "Já recebeu sua voz limpa.".into(), None => "Entre em uma call e escolha o microfone do RUITANO.".into() }),
        ];
        let all = steps.iter().all(|s| s.0);
        ui.add_space(14.0);
        text(ui, if all { "Tudo certo" } else { "Primeiros passos" }, theme::strong(15.0), p.text, 1);
        ui.add_space(6.0);
        for (ok, name, note) in &steps {
            let a = galley(ui, name, theme::strong(13.5), p.text, WIDTH, 1);
            let b = galley(ui, note, theme::body(12.5), p.text2, ui.available_width() - PAD * 2.0 - 32.0, 2);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), a.size().y + b.size().y + 10.0), Sense::hover());
            let c = pos2(r.left() + PAD + 10.0, r.top() + 11.0);
            if *ok {
                ui.painter().circle_filled(c, 9.0, p.on);
                let s = Stroke::new(2.0, p.on_knob);
                ui.painter().line_segment([c + vec2(-4.0, 0.3), c + vec2(-1.2, 3.2)], s);
                ui.painter().line_segment([c + vec2(-1.2, 3.2), c + vec2(4.2, -3.0)], s);
            } else { ui.painter().circle_stroke(c, 8.0, Stroke::new(2.0, p.off_knob)); }
            let y = r.top() + 1.0;
            let h = a.size().y;
            put(ui.painter(), pos2(r.left() + PAD + 32.0, y), a);
            put(ui.painter(), pos2(r.left() + PAD + 32.0, y + h), b);
        }
        let name = lists.cable.as_ref().filter(|c| c.installed).map(|c| c.mic_name.clone());
        if self.start.how {
            let mic = name.as_deref().unwrap_or("RUITANO Microfone");
            for s in [
                "1. No Discord, clique na engrenagem ao lado do seu nome.".to_string(),
                "2. Abra “Voz e vídeo”.".into(),
                format!("3. Em “Dispositivo de entrada”, escolha “{mic}”."),
                "4. Em “Supressão de ruído”, escolha “Nenhuma”. O RUITANO já faz isso, e filtrar duas vezes estraga a voz.".into(),
            ] { ui.add_space(4.0); text(ui, &s, theme::body(12.5), p.text2, 3); }
            ui.add_space(8.0);
        }
        if all && !self.m.cfg.autostart {
            if switch_row(ui, p, "comecar-com-windows", "Iniciar com o Windows", "Sem o RUITANO aberto, ninguém ouve você por esse microfone.", &mut self.m.cfg.autostart) { self.m.set_autostart(true); self.m.changed(); }
        }
        ui.add_space(4.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        let w = (r.width() - PAD * 2.0 - 16.0) / 3.0;
        let cell = |k: usize| Rect::from_min_size(pos2(r.left() + PAD + k as f32 * (w + 8.0), r.top()), vec2(w, 34.0));
        if button(ui, Id::unique("como-no-discord"), cell(0), if self.start.how { "Esconder" } else { "No Discord" }, p.field, p.text, p.field_line, p.focus) { self.start.how = !self.start.how; }
        let copied = self.copied.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
        match &name {
            Some(n) => if button(ui, Id::unique("copiar-nome"), cell(1), if copied { "Copiado" } else { "Copiar nome" }, p.field, p.text, p.field_line, p.focus) && sys::copy_text(n) {
                self.copied = Some(Instant::now());
                ui.ctx().request_repaint_after(Duration::from_millis(2050));
            },
            None => button_off(ui, cell(1), "Copiar nome", p.field, p.off_knob, p.line),
        }
        let (bg, fg, edge) = if all { (p.on, p.on_knob, p.on) } else { (p.field, p.text, p.field_line) };
        if button(ui, Id::unique("fim-do-inicio"), cell(2), if all { "Pronto" } else { "Pular" }, bg, fg, edge, p.focus) { self.m.cfg.setup_done = true; self.start = Start::default(); self.m.changed(); }
        ui.add_space(14.0);
        super::view::line(ui, p);
        // os passos se marcam sozinhos, mesmo com o mouse parado
        if !all { ui.ctx().request_repaint_after(Duration::from_millis(300)); }
    }
}
