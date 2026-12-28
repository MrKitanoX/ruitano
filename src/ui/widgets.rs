//! Controles desenhados a mao. Todos: Tab para focar, Espaco/Enter aciona, contorno visivel no foco.
use super::theme::{self, Pal};
use egui::{self, epaint::text::LayoutJob, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, FontId, Galley, Id, Key, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo, Role};
use std::sync::Arc;

pub const PAD: f32 = 24.0;

/// Texto que quebra em ate `rows` linhas dentro de `width`, com reticencias se nao couber.
pub fn galley(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32, rows: usize) -> Arc<Galley> {
    let mut j = LayoutJob::simple(text.to_owned(), font.clone(), color, width);
    j.wrap.max_rows = rows;
    j.wrap.break_anywhere = rows == 1;
    if let Some(s) = j.sections.first_mut() { s.format.line_height = Some((font.size * 1.38).round()); }
    ui.painter().layout_job(j)
}
pub fn put(p: &Painter, pos: Pos2, g: Arc<Galley>) { p.galley(pos, g, Color32::WHITE); }

pub fn focus_ring(ui: &Ui, r: &Response, rect: Rect, radius: f32, color: Color32) {
    if r.gained_focus() { ui.scroll_to_rect(rect.expand(16.0), None); }
    if r.has_focus() { ui.painter().rect_stroke(rect.expand(3.0), radius + 3.0, Stroke::new(2.0, color), StrokeKind::Middle); }
}

pub fn paint_switch(p: &Painter, rect: Rect, on: bool, track: Color32, knob: Color32, off: Color32) {
    let r = rect.height() / 2.0;
    let k = r * 0.62;
    if on {
        p.rect_filled(rect, r, track);
        p.circle_filled(pos2(rect.right() - r, rect.center().y), k, knob);
    } else {
        p.rect_stroke(rect, r, Stroke::new((r * 0.13).max(1.5), off), StrokeKind::Inside);
        p.circle_filled(pos2(rect.left() + r, rect.center().y), k * 0.86, off);
    }
}

/// O que um leitor de tela diz: o tipo, o nome e, se houver, ligado ou desligado.
pub fn say(r: &Response, t: Role, name: &str, on: Option<bool>) {
    r.widget_info(|| match on { Some(on) => WidgetInfo::selected(t, true, on, name), None => WidgetInfo::labeled(t, true, name) });
}
/// Poucas opcoes lado a lado. Devolve a que foi clicada.
pub fn choose(ui: &mut Ui, p: &Pal, id: &str, names: &[&str], now: usize) -> Option<usize> {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    let w = (r.width() - PAD * 2.0 - 6.0 * (names.len() - 1) as f32) / names.len() as f32;
    let mut got = None;
    for (i, n) in names.iter().enumerate() {
        let q = Rect::from_min_size(pos2(r.left() + PAD + i as f32 * (w + 6.0), r.top()), vec2(w, 34.0));
        let o = ui.interact(q, Id::unique((id, i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        say(&o, Role::RadioButton, n, Some(i == now));
        let (bg, fg, edge) = if i == now { (p.on, p.on_knob, p.on) } else { (if o.hovered() { p.hover } else { p.field }, p.text, p.field_line) };
        ui.painter().rect(q, 8.0, bg, Stroke::new(1.0, edge), StrokeKind::Inside);
        ui.painter().text(q.center(), Align2::CENTER_CENTER, n, theme::strong(13.0), fg);
        focus_ring(ui, &o, q, 8.0, p.focus);
        if o.clicked() && i != now { got = Some(i); }
    }
    got
}
/// Campo de texto de uma linha. `ghost` aparece enquanto esta vazio.
pub fn field(ui: &mut Ui, p: &Pal, f: Rect, id: Id, value: &mut String, max: usize, ghost: &str) -> Response {
    ui.painter().rect_filled(f, 8.0, p.field);
    let q = f.shrink2(vec2(10.0, 8.0));
    let e = ui.new_child(egui::UiBuilder::new().max_rect(q)).add(egui::TextEdit::singleline(value).id(id).font(theme::body(14.0)).text_color(p.text).char_limit(max).frame(egui::Frame::NONE).desired_width(q.width()));
    if value.is_empty() { ui.painter().text(pos2(q.left(), f.center().y), Align2::LEFT_CENTER, ghost, theme::body(14.0), p.text2); }
    let on = e.has_focus();
    ui.painter().rect_stroke(f, 8.0, Stroke::new(if on { 2.0 } else { 1.0 }, if on { p.focus } else { p.field_line }), StrokeKind::Inside);
    e
}
/// Titulo, explicacao e um botao a direita.
pub fn row_button(ui: &mut Ui, p: &Pal, id: &str, title: &str, desc: &str, label: &str) -> bool {
    let w = ui.available_width();
    let bw = (text_width(ui, label, theme::strong(13.0)) + 28.0).max(84.0);
    let tw = w - PAD * 2.0 - bw - 16.0;
    let (t, d) = (galley(ui, title, theme::strong(14.0), p.text, tw, 2), galley(ui, desc, theme::body(12.5), p.text2, tw, 3));
    let (th, dh) = (t.size().y, d.size().y);
    let (r, _) = ui.allocate_exact_size(vec2(w, th + dh + 25.0), Sense::hover());
    let y = r.center().y - (th + dh + 1.0) / 2.0;
    put(ui.painter(), pos2(r.left() + PAD, y), t);
    put(ui.painter(), pos2(r.left() + PAD, y + th + 1.0), d);
    let b = Rect::from_min_size(pos2(r.right() - PAD - bw, r.center().y - 17.0), vec2(bw, 34.0));
    button_named(ui, Id::unique(id), b, label, &format!("{label}: {title}"), p.field, p.text, p.field_line, p.focus)
}
/// Linha inteira clicavel: titulo, explicacao e chave a direita.
pub fn switch_row(ui: &mut Ui, p: &Pal, id: &str, title: &str, desc: &str, on: &mut bool) -> bool {
    let w = ui.available_width();
    let tw = w - PAD * 2.0 - 60.0;
    let t = galley(ui, title, theme::strong(14.0), p.text, tw, 2);
    let d = (!desc.is_empty()).then(|| galley(ui, desc, theme::body(12.5), p.text2, tw, 3));
    let th = t.size().y + d.as_ref().map_or(0.0, |d| d.size().y + 1.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, th + 20.0), Sense::hover());
    let r = ui.interact(rect, Id::unique(id), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if r.hovered() { ui.painter().rect_filled(rect, 0.0, p.hover); }
    let y = rect.center().y - th / 2.0;
    let h = t.size().y;
    put(ui.painter(), pos2(rect.left() + PAD, y), t);
    if let Some(d) = d { put(ui.painter(), pos2(rect.left() + PAD, y + h + 1.0), d); }
    if r.clicked() { *on = !*on; }
    say(&r, Role::Switch, title, Some(*on));
    let sw = Rect::from_center_size(pos2(rect.right() - PAD - 21.0, rect.center().y), vec2(42.0, 24.0));
    paint_switch(ui.painter(), sw, *on, p.on, p.on_knob, p.off_knob);
    focus_ring(ui, &r, sw, 12.0, p.focus);
    r.clicked()
}

/// De onde ate onde vai um controle deslizante, em ganho ou fracao (1 = 100%).
#[derive(Clone, Copy)]
pub enum Scale {
    /// 0 ate o maximo, em linha reta
    Linear(f32),
    /// Volume da voz: cada dobro ocupa o mesmo espaco (sobra ajuste fino perto de 100%), com encaixe e marca em 100%.
    Gain(f32, f32),
    /// de -max a +max, em dB, de meio em meio; o zero fica no meio
    Db(f32),
}
impl Scale {
    fn ends(self) -> (f32, f32) { match self { Self::Linear(b) => (0.0, b), Self::Gain(a, b) => (a, b), Self::Db(m) => (-m, m) } }
    pub fn pos(self, v: f32) -> f32 { match self { Self::Linear(b) => v / b, Self::Gain(a, b) => (v / a).ln() / (b / a).ln(), Self::Db(m) => (v / m + 1.0) / 2.0 }.clamp(0.0, 1.0) }
    /// Valor para a posicao do mouse, ja arredondado para o que a tela mostra.
    pub fn value(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear(b) => (t * b * 100.0).round() / 100.0,
            Self::Db(m) => { let v = ((t * 2.0 - 1.0) * m * 2.0).round() / 2.0; if v.abs() < 0.6 { 0.0 } else { v } }
            Self::Gain(a, b) => {
                let v = a * (b / a).powf(t) * 100.0;
                let v = if v > 120.0 { (v / 5.0).round() * 5.0 } else { v.round() } / 100.0;
                if (v - 1.0).abs() < 0.045 { 1.0 } else { v.clamp(a, b) }
            }
        }
    }
}

/// Controle deslizante. Setas: 1 ponto; PageUp/PageDown: 10; Home/End: extremos.
pub fn slider(ui: &mut Ui, p: &Pal, id: &str, v: &mut f32, scale: Scale, active: bool) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let rect = rect.shrink2(vec2(PAD, 0.0));
    let r = ui.interact(rect.expand2(vec2(8.0, 0.0)), Id::unique(id), Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
    let old = *v;
    let (x0, x1) = (rect.left() + 10.0, rect.right() - 10.0);
    if let Some(m) = r.interact_pointer_pos() { if r.dragged() || r.clicked() || r.is_pointer_button_down_on() {
        *v = scale.value((m.x - x0) / (x1 - x0));
    } }
    if r.double_clicked() { match scale { Scale::Gain(..) => *v = 1.0, Scale::Db(_) => *v = 0.0, Scale::Linear(_) => {} } }
    if r.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(r.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        let d = ui.input(|i| {
            let n = |k| i.num_presses(k) as f32;
            if i.key_pressed(Key::Home) { -1e3 } else if i.key_pressed(Key::End) { 1e3 }
            else { n(Key::ArrowRight) - n(Key::ArrowLeft) + 10.0 * (n(Key::PageUp) - n(Key::PageDown)) }
        });
        if let Scale::Db(m) = scale { if d != 0.0 { *v = (*v + d * if d.abs() < 10.0 { 0.5 } else { 0.3 }).clamp(-m, m); } }
        else if d != 0.0 { *v = ((*v * 100.0).round() + d).clamp(scale.ends().0 * 100.0, scale.ends().1 * 100.0) / 100.0; }
    }
    r.widget_info(|| WidgetInfo::slider(true, *v as f64, &id.replace('-', " ")));
    let y = rect.center().y;
    // mudou sem a mao da pessoa (ajuste, perfil, desfazer): a barra anda ate o lugar novo, para dar para ver
    let by_hand = r.dragged() || r.is_pointer_button_down_on() || *v != old || r.has_focus();
    let x = x0 + (x1 - x0) * ui.ctx().animate_value_with_time(r.id.with("anda"), scale.pos(*v), if by_hand { 0.0 } else { 0.6 });
    let (full, rest) = if active { (p.on, p.field_line) } else { (p.field_line, p.field_line) };
    let pt = ui.painter();
    let mid = match scale { Scale::Gain(..) => Some(1.0), Scale::Db(_) => Some(0.0), Scale::Linear(_) => None };
    if let Some(m) = mid {
        // onde fica o 100%, ou o zero
        let m = (x0 + (x1 - x0) * scale.pos(m)).round();
        pt.rect_filled(Rect::from_min_max(pos2(m - 1.0, y - 7.0), pos2(m + 1.0, y + 7.0)), 1.0, rest);
    }
    pt.rect_filled(Rect::from_min_max(pos2(rect.left(), y - 1.0), pos2(rect.right(), y + 1.0)), 1.0, rest);
    // com zero no meio, a barra cheia sai dele para o lado escolhido
    let from = if let Scale::Db(_) = scale { x0 + (x1 - x0) * 0.5 } else { rect.left() };
    pt.rect_filled(Rect::from_min_max(pos2(from.min(x), y - 3.0), pos2(from.max(x), y + 3.0)), 3.0, full);
    let big = if r.hovered() || r.dragged() { 1.0 } else { 0.0 };
    let knob = Rect::from_center_size(pos2(x, y), vec2(12.0 + big, 24.0 + big));
    pt.rect_filled(knob.expand(3.0), 9.0, p.bg); // respiro em volta do cursor
    pt.rect_filled(knob, 6.0, full);
    focus_ring(ui, &r, knob, 6.0, p.focus);
    *v != old
}

pub fn button(ui: &mut Ui, id: Id, rect: Rect, text: &str, bg: Color32, fg: Color32, line: Color32, focus: Color32) -> bool { button_named(ui, id, rect, text, text, bg, fg, line, focus) }
/// `name`: o que um leitor de tela diz, quando o texto sozinho nao basta.
#[allow(clippy::too_many_arguments)]
pub fn button_named(ui: &mut Ui, id: Id, rect: Rect, text: &str, name: &str, bg: Color32, fg: Color32, line: Color32, focus: Color32) -> bool {
    let r = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    say(&r, Role::Button, name, None);
    let bg = if r.is_pointer_button_down_on() { bg.gamma_multiply(0.8) } else if r.hovered() { bg.gamma_multiply(0.9) } else { bg };
    ui.painter().rect(rect, 8.0, bg, Stroke::new(1.0, line), StrokeKind::Inside);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, theme::strong(13.0), fg);
    focus_ring(ui, &r, rect, 8.0, focus);
    r.clicked()
}
/// Mesmo desenho, sem reagir nem receber foco.
pub fn button_off(ui: &Ui, rect: Rect, text: &str, bg: Color32, fg: Color32, line: Color32) {
    ui.painter().rect(rect, 8.0, bg, Stroke::new(1.0, line), StrokeKind::Inside);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, theme::body(13.0), fg);
}
pub fn text_width(ui: &Ui, text: &str, font: FontId) -> f32 { ui.painter().layout_no_wrap(text.to_owned(), font, Color32::WHITE).size().x }

fn chevron(p: &Painter, c: Pos2, color: Color32) {
    p.add(Shape::line(vec![c + vec2(-4.5, -2.0), c + vec2(0.0, 2.5), c + vec2(4.5, -2.0)], Stroke::new(1.6, color)));
}
fn check(p: &Painter, c: Pos2, color: Color32) {
    p.add(Shape::line(vec![c + vec2(-4.5, 0.0), c + vec2(-1.5, 3.2), c + vec2(4.8, -3.6)], Stroke::new(1.8, color)));
}

pub fn is_open(ui: &Ui, id: &str) -> bool { egui::Popup::is_id_open(ui.ctx(), Id::unique((id, "lista"))) }
pub struct Item { pub label: String, pub note: String, pub selected: bool }
/// Lista suspensa. Devolve o indice escolhido. `empty` aparece quando nao ha itens.
pub fn select(ui: &mut Ui, p: &Pal, id: &str, current: &str, items: &[Item], empty: &str) -> (Response, Option<usize>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
    let rect = rect.shrink2(vec2(PAD, 0.0));
    let r = ui.interact(rect, Id::unique(id), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    r.widget_info(|| { let mut i = WidgetInfo::labeled(Role::ComboBox, true, id.replace('-', " ")); i.current_text_value = Some(current.into()); i });
    let border = if r.hovered() { p.text2 } else { p.field_line };
    ui.painter().rect(rect, 8.0, p.field, Stroke::new(1.0, border), StrokeKind::Inside);
    let g = galley(ui, current, theme::body(14.0), p.text, rect.width() - 48.0, 1);
    put(ui.painter(), pos2(rect.left() + 12.0, rect.center().y - g.size().y / 2.0), g);
    chevron(ui.painter(), pos2(rect.right() - 18.0, rect.center().y), p.text2);
    focus_ring(ui, &r, rect, 8.0, p.focus);

    let mut chosen = None;
    let by_key = r.clicked() && ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space));
    let pop_id = Id::unique((id, "lista"));
    let frame = egui::Frame::new().fill(p.field).stroke(Stroke::new(1.0, p.field_line)).corner_radius(CornerRadius::same(10)).inner_margin(5.0)
        .shadow(egui::Shadow { offset: [0, 5], blur: 18, spread: 0, color: Color32::from_black_alpha(if p.dark { 110 } else { 45 }) });
    if egui::Popup::is_id_open(ui.ctx(), pop_id) && ui.input(|i| i.key_pressed(Key::Escape)) { r.request_focus(); }
    egui::Popup::menu(&r).id(pop_id).width(rect.width() - 12.0).gap(4.0).frame(frame).show(|ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        ui.set_width(rect.width() - 12.0);
        if items.is_empty() {
            let g = galley(ui, empty, theme::body(13.0), p.text2, rect.width() - 36.0, 4);
            let (q, _) = ui.allocate_exact_size(vec2(rect.width() - 12.0, g.size().y + 20.0), Sense::hover());
            put(ui.painter(), q.min + vec2(12.0, 10.0), g);
            return;
        }
        egui::ScrollArea::vertical().max_height(236.0).show(ui, |ui| {
            for (i, it) in items.iter().enumerate() {
                let h = if it.note.is_empty() { 36.0 } else { 50.0 };
                let (q, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                let o = ui.interact(q, pop_id.with(i), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                if by_key && (it.selected || (i == 0 && !items.iter().any(|x| x.selected))) { o.request_focus(); }
                if o.gained_focus() { o.scroll_to_me(None); }
                if o.hovered() || o.has_focus() { ui.painter().rect_filled(q, 6.0, p.hover); }
                say(&o, Role::ListBoxOption, &it.label, Some(it.selected));
                if o.has_focus() { ui.painter().rect_stroke(q, 6.0, Stroke::new(2.0, p.focus), StrokeKind::Inside); }
                let w = q.width() - 44.0;
                let f = if it.selected { theme::strong(14.0) } else { theme::body(14.0) };
                let a = galley(ui, &it.label, f, p.text, w, 1);
                let mut y = q.center().y - a.size().y / 2.0;
                if !it.note.is_empty() {
                    y -= 9.0;
                    let b = galley(ui, &it.note, theme::body(12.0), p.text2, w, 1);
                    put(ui.painter(), pos2(q.left() + 10.0, y + 19.0), b);
                }
                put(ui.painter(), pos2(q.left() + 10.0, y), a);
                if it.selected { check(ui.painter(), pos2(q.right() - 17.0, q.center().y), p.text); }
                if o.clicked() { chosen = Some(i); }
            }
        });
    });
    if chosen.is_some() {
        // o egui so fecha sozinho com clique do mouse
        egui::Popup::close_id(ui.ctx(), pop_id);
        if ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space)) { r.request_focus(); }
    }
    (r, chosen)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escala_do_volume_da_voz() {
        let s = Scale::Gain(0.5, 4.0);
        assert_eq!((s.value(0.0), s.value(1.0), s.value(1.0 / 3.0)), (0.5, 4.0, 1.0));
        assert_eq!((s.value(-1.0), s.value(9.0)), (0.5, 4.0));
        assert_eq!((s.value(s.pos(1.03)), s.value(s.pos(0.97))), (1.0, 1.0), "encaixe em 100%");
        assert_eq!((s.value(s.pos(1.06)), s.value(s.pos(0.94))), (1.06, 0.94));
        assert_eq!(s.value(s.pos(2.52)), 2.5);
        assert_eq!(Scale::Linear(2.0).value(0.5), 1.0);
        let s = Scale::Db(12.0);
        assert_eq!((s.value(0.0), s.value(0.5), s.value(1.0), s.value(s.pos(3.5)), s.value(s.pos(0.4))), (-12.0, 0.0, 12.0, 3.5, 0.0));
    }
}
