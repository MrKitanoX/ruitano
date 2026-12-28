//! Aba Timbre: presets, comparacao na mesma gravacao e tres controles.
use super::{tabs::GAP, theme::{self, Pal}, view::{label_value, line, text, Hero}, widgets::*, App};
use crate::dsp::timbre::{curve, index_of, PRESETS, RANGE};
use egui::{pos2, vec2, Align2, CursorIcon, Id, Rect, Sense, Shape, Stroke, StrokeKind, Ui};

/// Cartoes por linha.
const ROWS: [&[usize]; 2] = [&[0, 1, 2], &[3, 4]];
const POINTS: usize = 33;

impl App {
    pub(super) fn tone_tab(&mut self, ui: &mut Ui, p: &Pal, h: &Hero) {
        let cur = index_of(&self.m.cfg.tone) as usize;
        let eq = |c: &crate::config::Config| [c.tone_low, c.tone_clear, c.tone_air];
        let adjusted = eq(&self.m.cfg) != PRESETS[cur].eq;
        let sub = if adjusted { format!("{}, com os seus ajustes.", PRESETS[cur].name) } else { format!("{}. {}.", PRESETS[cur].name, PRESETS[cur].desc) };
        let mut pick = self.head(ui, p, h, "Timbre da voz", &sub, adjusted.then_some("Desfazer")).then_some(cur);
        ui.add_space(16.0);
        for row in ROWS {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 70.0 + GAP), Sense::hover());
            let w = (r.width() - PAD * 2.0 - GAP * (row.len() - 1) as f32) / row.len() as f32;
            for (col, &i) in row.iter().enumerate() {
                let t = &PRESETS[i];
                let q = Rect::from_min_size(pos2(r.left() + PAD + col as f32 * (w + GAP), r.top()), vec2(w, 70.0));
                let o = ui.interact(q, Id::unique(("timbre", t.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                say(&o, egui::Role::RadioButton, t.name, Some(i == cur));
                let (bg, fg, ink) = if i == cur { (p.on, p.on_knob, p.on_knob) } else { (if o.hovered() { p.hover } else { p.field }, p.text, p.text2) };
                ui.painter().rect(q, 10.0, bg, Stroke::new(1.0, if i == cur { p.on } else { p.line }), StrokeKind::Inside);
                // o que ele faz, dos graves (esquerda) aos agudos
                let g = Rect::from_min_max(q.min + vec2(12.0, 9.0), pos2(q.right() - 12.0, q.top() + 41.0));
                ui.painter().add(Shape::line(plot(if i == cur { eq(&self.m.cfg) } else { t.eq }, g), Stroke::new(2.0, ink)));
                ui.painter().text(pos2(q.left() + 12.0, q.bottom() - 9.0), Align2::LEFT_BOTTOM, t.name, theme::strong(13.0), fg);
                focus_ring(ui, &o, q, 10.0, p.focus);
                if o.clicked() { pick = Some(i); }
            }
        }
        let mut changed = false;
        if let Some(i) = pick {
            let c = &mut self.m.cfg;
            c.tone = PRESETS[i].id.into();
            [c.tone_low, c.tone_clear, c.tone_air] = PRESETS[i].eq;
            changed = true;
        }
        ui.add_space(4.0);
        line(ui, p);
        self.voice_ui(ui, p, true);
        line(ui, p);
        ui.add_space(10.0);
        let c = &mut self.m.cfg;
        for (id, name, v) in [("grave", "Grave", &mut c.tone_low), ("clareza", "Clareza", &mut c.tone_clear), ("brilho", "Brilho", &mut c.tone_air)] {
            let s = if *v == 0.0 { "0".into() } else { format!("{v:+}").replace('.', ",").replace('-', "−") };
            label_value(ui, p, name, &s, 14.0);
            changed |= slider(ui, p, id, v, Scale::Db(RANGE), true);
            ui.add_space(6.0);
        }
        changed |= switch_row(ui, p, "p-e-s", "P e S mais suaves", "Tira o sopro do P e o chiado do S.", &mut self.m.cfg.soft_s);
        ui.add_space(4.0);
        text(ui, "Dois cliques numa barra voltam para 0. O volume fica sempre igual entre os timbres; para falar mais alto, use o volume na aba Voz.", theme::body(12.5), p.text2, 3);
        ui.add_space(12.0);
        if changed { self.m.changed(); }
    }
}
/// 80 Hz a 16 kHz, em oitavas; meia altura = `RANGE`.
fn plot(eq: [f32; 3], r: Rect) -> Vec<egui::Pos2> {
    let y = curve(eq, std::array::from_fn::<f32, POINTS, _>(|i| 80.0 * 200f32.powf(i as f32 / (POINTS - 1) as f32)));
    y.iter().enumerate().map(|(i, v)| pos2(r.left() + r.width() * i as f32 / (POINTS - 1) as f32, (r.center().y - v / 13.0 * r.height() / 2.0).clamp(r.top(), r.bottom()))).collect()
}
