//! As abas: barra, cabecalho de cada uma e as telas Efeitos, Atalhos e Sobre. Voz fica em `view.rs`, Transmitir em `pads.rs`.
use super::{sys, theme::{self, Pal}, view::{hint, label_value, line, text}, widgets::*, App};
use crate::{dsp::efeitos::{self, EFFECTS, MINE, ORDER}, sons::ACTS};
use egui::{pos2, vec2, Align2, CursorIcon, Id, Rect, Sense, Stroke, StrokeKind, Ui};
use std::{sync::atomic::Ordering::Relaxed, time::{Duration, Instant}};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab { Voice, Tone, Effects, Cast, Keys, About, /** dentro de Voz, sem lugar na barra */ Profiles }
pub const TABS: [(Tab, &str); 6] = [(Tab::Voice, "Voz"), (Tab::Tone, "Timbre"), (Tab::Effects, "Efeitos"), (Tab::Cast, "Transmitir"), (Tab::Keys, "Atalhos"), (Tab::About, "Sobre")];
pub const BAR: f32 = 40.0;
/// Espaco entre os cartoes das grades, que tem tres colunas.
pub const GAP: f32 = 8.0;

/// Quem fez o que o RUITANO usa. (nome, autor e papel, pagina)
const CREDITS: [(&str, &str, &str); 7] = [
    ("DeepFilterNet 3", "Hendrik Schröter. A rede neural que limpa a voz.", "https://github.com/Rikorose/DeepFilterNet"),
    ("Sonora e WebRTC AEC3", "Projeto Sonora e autores do WebRTC. O cancelamento de eco.", "https://crates.io/crates/sonora-aec3"),
    ("VB-CABLE", "VB-Audio Software. O microfone virtual, instalado à parte.", super::CABLE_SITE),
    ("egui e winit", "Emil Ernerfeldt, rust-windowing e colaboradores. A janela.", "https://github.com/emilk/egui"),
    ("windows-rs", "Microsoft. A ponte com o som e o sistema.", "https://github.com/microsoft/windows-rs"),
    ("opus-pure e lewton", "Stephen Berry e RustAudio. A leitura de áudios OGG e Opus.", "https://github.com/stephenberry/opus-pure"),
    ("Rust", "Rust Foundation e comunidade. A linguagem.", "https://www.rust-lang.org"),
];
/// Quem criou o RUITANO: aparece na aba Sobre.
pub const AUTHOR: &str = "MrKitanoX";

impl App {
    pub(super) fn tab_bar(&mut self, ui: &mut Ui, p: &Pal, h: &super::view::Hero) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAR), Sense::hover());
        ui.painter().rect_filled(r, 0.0, h.bg);
        ui.painter().rect_filled(Rect::from_min_max(pos2(r.left(), r.bottom() - 1.0), r.max), 0.0, h.fg.gamma_multiply(0.16));
        let ws = TABS.map(|t| text_width(ui, t.1, theme::strong(13.5)));
        let gap = (r.width() - PAD * 2.0 - ws.iter().sum::<f32>()) / (TABS.len() - 1) as f32;
        let mut x = r.left() + PAD;
        for ((t, name), w) in TABS.into_iter().zip(ws) {
            let q = Rect::from_min_max(pos2(x, r.top()), pos2(x + w, r.bottom()));
            let o = ui.interact(q.expand2(vec2(gap / 2.0 - 1.0, 0.0)), Id::unique(("aba", name)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            let on = self.tab == t || (self.tab == Tab::Profiles && t == Tab::Voice);
            ui.painter().text(pos2(x, q.center().y), Align2::LEFT_CENTER, name, theme::strong(13.5), if on || o.hovered() { h.fg } else { h.fg2 });
            if on { ui.painter().rect_filled(Rect::from_min_max(pos2(x, r.bottom() - 3.0), pos2(x + w, r.bottom())), 1.5, h.fg); }
            focus_ring(ui, &o, q.shrink2(vec2(0.0, 7.0)).expand2(vec2(3.0, 0.0)), 5.0, if p.dark || h.bg != p.hero_on { p.focus } else { h.fg });
            if o.clicked() && self.tab != t { self.go(t); }
            x += w + gap;
        }
    }
    pub(super) fn go(&mut self, t: Tab) {
        self.tab = t;
        self.pads.leave();
        self.sure = None;
        self.m.live.watch.store(t == Tab::Cast, Relaxed);
        self.m.live.apps_open.store(false, Relaxed);
    }

    /// Titulo da aba. Devolve o clique no botao da direita, se houver um.
    pub(super) fn head(&mut self, ui: &mut Ui, p: &Pal, h: &super::view::Hero, title: &str, sub: &str, side: Option<&str>) -> bool {
        self.meter = None;
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 78.0), Sense::hover());
        ui.painter().rect_filled(r, 0.0, h.bg);
        let bw = side.map_or(0.0, |s| text_width(ui, s, theme::strong(13.0)) + 28.0);
        let w = r.width() - PAD * 2.0 - bw - 12.0;
        let t = galley(ui, title, theme::title(24.0), h.fg, w, 1);
        let muted = self.m.sh.muted.load(Relaxed) != 0;
        let s = galley(ui, if muted { "Seu microfone está mudo." } else { sub }, theme::body(13.0), h.fg2, w, 1);
        put(ui.painter(), pos2(r.left() + PAD - 1.0, r.top() + 9.0), t);
        put(ui.painter(), pos2(r.left() + PAD, r.top() + 44.0), s);
        let Some(side) = side else { return false };
        let b = Rect::from_min_size(pos2(r.right() - PAD - bw, r.center().y - 17.0), vec2(bw, 34.0));
        button(ui, Id::unique("cabecalho"), b, side, h.fg, h.bg, h.fg, if p.dark { p.focus } else { h.fg })
    }

    pub(super) fn effects_tab(&mut self, ui: &mut Ui, p: &Pal, h: &super::view::Hero) {
        let on = self.m.cfg.effect_on;
        let cur = if on { efeitos::index_of(&self.m.cfg.effect) as usize } else { 0 };
        let mut changed = false;
        if self.head(ui, p, h, "Efeitos de voz", &if cur == 0 { "Nenhum. Sua voz está natural.".to_string() } else if cur == MINE { "Ligada a voz que você montou.".into() } else { format!("{} ligado. {}.", EFFECTS[cur].1, EFFECTS[cur].2) }, (cur != 0).then_some("Tirar")) {
            self.m.cfg.effect_on = false;
            changed = true;
        }
        ui.add_space(14.0);
        self.live_ui(ui, p);
        let w = (ui.available_width() - PAD * 2.0 - GAP * 2.0) / 3.0;
        for row in 0..ORDER.len().div_ceil(3) {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0 + GAP), Sense::hover());
            for col in 0..3 {
                let Some(&i) = ORDER.get(row * 3 + col) else { break };
                let (id, name, _) = &EFFECTS[i];
                let q = Rect::from_min_size(pos2(r.left() + PAD + col as f32 * (w + GAP), r.top()), vec2(w, 62.0));
                let o = ui.interact(q, Id::unique(("efeito", *id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                let sel = i == cur;
                let (bg, fg, ink) = if sel { (p.on, p.on_knob, p.on_knob) } else { (if o.hovered() { p.hover } else { p.field }, p.text, p.text2) };
                ui.painter().rect(q, 10.0, bg, Stroke::new(1.0, if sel { p.on } else { p.line }), StrokeKind::Inside);
                wave(ui, Rect::from_min_max(q.min + vec2(12.0, 9.0), pos2(q.right() - 12.0, q.top() + 33.0)), i, ink);
                ui.painter().text(pos2(q.left() + 12.0, q.bottom() - 9.0), Align2::LEFT_BOTTOM, name, theme::strong(13.0), fg);
                let k = self.m.board.effect_key(id);
                if k != 0 {
                    let g = galley(ui, &sys::key_name(k), theme::body(11.0), ink, w - 34.0 - text_width(ui, name, theme::strong(13.0)), 1);
                    put(ui.painter(), pos2(q.right() - 12.0 - g.size().x, q.bottom() - 11.0 - g.size().y), g);
                }
                focus_ring(ui, &o, q, 10.0, p.focus);
                if o.clicked() {
                    self.m.cfg.effect_on = i != 0;
                    if i != 0 { self.m.cfg.effect = (*id).into(); }
                    changed = true;
                }
            }
        }
        changed |= self.mine_card(ui, p, cur == MINE);
        ui.add_space(8.0);
        if cur == MINE { changed |= self.mine_ui(ui, p); } else {
        label_value(ui, p, "Força", &format!("{}%", (self.m.cfg.effect_amount * 100.0).round()), 14.0);
        changed |= slider(ui, p, "forca-efeito", &mut self.m.cfg.effect_amount, Scale::Linear(1.0), cur != 0);
        text(ui, if cur == 0 { "Escolha um efeito para ajustar." } else { "Todo mundo na call ouve você assim." }, theme::body(12.5), p.text2, 1);
        }
        ui.add_space(8.0);
        if cur != 0 {
            line(ui, p);
            self.key_row(ui, p, super::pads::Slot::Effect(cur), &if cur == MINE { "Tecla da minha voz".to_string() } else { format!("Tecla de {}", EFFECTS[cur].1) });
        } else { ui.add_space(4.0); }
        line(ui, p);
        self.test_ui(ui, p, false);
        line(ui, p);
        ui.add_space(12.0);
        text(ui, if self.m.cfg.cast_fx { "O efeito entra depois do filtro de ruído. Ele também muda os sons e o aplicativo que você transmite; dá para desligar isso em Transmitir." } else { "O efeito entra depois do filtro de ruído e só muda a sua voz. Para mudar também os sons e o aplicativo, ligue em Transmitir." }, theme::body(12.5), p.text2, 3);
        if changed { self.m.changed(); }
    }

    /// Cartao largo do efeito que a pessoa monta.
    fn mine_card(&mut self, ui: &mut Ui, p: &Pal, sel: bool) -> bool {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 62.0), Sense::hover());
        let q = r.shrink2(vec2(PAD, 0.0));
        let o = ui.interact(q, Id::unique(("efeito", EFFECTS[MINE].0)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let (bg, fg, ink) = if sel { (p.on, p.on_knob, p.on_knob) } else { (if o.hovered() { p.hover } else { p.field }, p.text, p.text2) };
        ui.painter().rect(q, 10.0, bg, Stroke::new(1.0, if sel { p.on } else { p.line }), StrokeKind::Inside);
        wave(ui, Rect::from_min_size(pos2(q.right() - 104.0, q.center().y - 14.0), vec2(92.0, 28.0)), MINE, ink);
        put(ui.painter(), pos2(q.left() + 12.0, q.top() + 11.0), galley(ui, EFFECTS[MINE].1, theme::strong(14.0), fg, q.width() - 130.0, 1));
        put(ui.painter(), pos2(q.left() + 12.0, q.top() + 32.0), galley(ui, "Monte a sua. Ela fica guardada.", theme::body(12.5), ink, q.width() - 130.0, 1));
        focus_ring(ui, &o, q, 10.0, p.focus);
        if o.clicked() { self.m.cfg.effect_on = true; self.m.cfg.effect = EFFECTS[MINE].0.into(); }
        o.clicked()
    }
    fn mine_ui(&mut self, ui: &mut Ui, p: &Pal) -> bool {
        let mut changed = false;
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
        changed
    }

    pub(super) fn keys_tab(&mut self, ui: &mut Ui, p: &Pal, h: &super::view::Hero) {
        self.head(ui, p, h, "Atalhos", "Valem em qualquer programa ou jogo.", None);
        if switch_row(ui, p, "apertar-para-falar", "Apertar para falar", "O microfone só abre enquanto você segura a tecla. Ela continua funcionando no jogo.", &mut self.m.cfg.push_talk) { self.m.changed(); }
        if self.m.cfg.push_talk {
            self.key_row(ui, p, super::pads::Slot::Talk, "Tecla para falar");
            if self.m.board.talk == 0 { hint(ui, p, "Escolha a tecla. Sem ela, o microfone fica aberto o tempo todo."); ui.add_space(8.0); }
            else { text(ui, "No Discord, deixe em “Detecção de voz”. Se não funcionar em um jogo aberto como administrador, abra o RUITANO do mesmo jeito.", theme::body(12.5), p.text2, 3); ui.add_space(10.0); }
        }
        line(ui, p);
        ui.add_space(6.0);
        for (i, (_, name, _)) in ACTS.into_iter().enumerate() { self.key_row(ui, p, super::pads::Slot::Act(i), name); }
        ui.add_space(6.0);
        line(ui, p);
        ui.add_space(14.0);
        text(ui, "Efeitos de voz", theme::strong(14.0), p.text, 1);
        text(ui, "Um toque liga o efeito, outro toque volta à sua voz.", theme::body(12.5), p.text2, 1);
        ui.add_space(4.0);
        for i in ORDER.into_iter().skip(1).chain([MINE]) { self.key_row(ui, p, super::pads::Slot::Effect(i), EFFECTS[i].1); }
        ui.add_space(6.0);
        line(ui, p);
        ui.add_space(14.0);
        text(ui, "No Stream Deck", theme::strong(14.0), p.text, 1);
        ui.add_space(4.0);
        for s in [
            "1. Arraste a ação “Tecla de atalho” (Sistema) para um botão e escolha uma tecla de F13 a F24. O teclado não tem essas teclas, então elas não atrapalham nada.",
            "2. Aqui, clique em Definir e aperte o botão do Stream Deck. Para um som, faça o mesmo em Transmitir, no lápis do som.",
            "3. Sem teclas livres? Use a ação “Abrir” (Sistema) e cole um dos comandos abaixo no campo do programa.",
        ] { text(ui, s, theme::body(12.5), p.text2, 4); ui.add_space(6.0); }
        ui.add_space(6.0);
        for (_, name, cmd) in ACTS { self.copy_row(ui, p, name, cmd); }
        for (id, name) in self.m.board.profiles.iter().map(|p| (p.id, p.name.clone())).collect::<Vec<_>>() { self.copy_row(ui, p, &format!("Perfil {name}"), &format!("--perfil {id}")); }
        ui.add_space(6.0);
    }

    /// Linha com um comando para copiar.
    pub(super) fn copy_row(&mut self, ui: &mut Ui, p: &Pal, name: &str, cmd: &str) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::hover());
        let done = self.copied_cmd.as_ref().is_some_and(|(c, t)| c == cmd && t.elapsed() < Duration::from_secs(2));
        ui.painter().text(pos2(r.left() + PAD, r.center().y), Align2::LEFT_CENTER, name, theme::body(13.0), p.text);
        let b = Rect::from_min_size(pos2(r.right() - PAD - 84.0, r.center().y - 15.0), vec2(84.0, 30.0));
        if button(ui, Id::unique(("comando", cmd)), b, if done { "Copiado" } else { "Copiar" }, p.field, p.text, p.field_line, p.focus) {
            let exe = std::env::current_exe().map(|e| e.display().to_string()).unwrap_or_default();
            if sys::copy_text(&format!("\"{exe}\" {cmd}")) { self.copied_cmd = Some((cmd.to_string(), Instant::now())); ui.ctx().request_repaint_after(Duration::from_millis(2050)); }
        }
    }

    pub(super) fn about_tab(&mut self, ui: &mut Ui, p: &Pal, h: &super::view::Hero) {
        self.head(ui, p, h, "RUITANO", concat!("Versão ", env!("CARGO_PKG_VERSION")), None);
        self.update_ui(ui, p, true);
        let mut on = self.m.cfg.check_updates;
        if switch_row(ui, p, "procurar-sozinho", "Avisar quando sair versão nova", "Procura ao abrir esta janela.", &mut on) { self.m.cfg.check_updates = on; self.m.changed(); }
        ui.add_space(4.0);
        line(ui, p);
        ui.add_space(14.0);
        text(ui, "Criado por", theme::body(12.5), p.text2, 1);
        text(ui, AUTHOR, theme::title(24.0), p.text, 1);
        ui.add_space(4.0);
        text(ui, "Ideia, direção e testes. Programado com o Claude, da Anthropic.", theme::body(12.5), p.text2, 2);
        ui.add_space(10.0);
        text(ui, "Sua voz é tratada neste computador. Nada é gravado nem enviado. A internet só serve para procurar e baixar atualizações no GitHub.", theme::body(12.5), p.text2, 3);
        ui.add_space(14.0);
        line(ui, p);
        ui.add_space(12.0);
        text(ui, "Feito com o trabalho de", theme::strong(14.0), p.text, 1);
        ui.add_space(4.0);
        for (name, what, url) in CREDITS {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::hover());
            let o = ui.interact(r, Id::unique(("credito", name)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            if o.hovered() { ui.painter().rect_filled(r, 0.0, p.hover); }
            ui.painter().text(pos2(r.left() + PAD, r.top() + 7.0), Align2::LEFT_TOP, name, theme::strong(13.5), p.text);
            let g = galley(ui, what, theme::body(12.0), p.text2, r.width() - PAD * 2.0 - 20.0, 1);
            put(ui.painter(), pos2(r.left() + PAD, r.top() + 26.0), g);
            // seta para fora: abre o site
            let c = pos2(r.right() - PAD - 6.0, r.center().y);
            let s = Stroke::new(1.5, p.text2);
            ui.painter().line_segment([c + vec2(-4.0, 4.0), c + vec2(4.0, -4.0)], s);
            ui.painter().line_segment([c + vec2(-2.5, -4.0), c + vec2(4.0, -4.0)], s);
            ui.painter().line_segment([c + vec2(4.0, 2.5), c + vec2(4.0, -4.0)], s);
            focus_ring(ui, &o, r.shrink2(vec2(PAD - 6.0, 2.0)), 6.0, p.focus);
            if o.clicked() { sys::open_settings(url); }
        }
        ui.add_space(10.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        let b = Rect::from_min_size(pos2(r.left() + PAD, r.top()), vec2(126.0, 34.0));
        if button(ui, Id::unique("licencas"), b, "Ver as licenças", p.field, p.text, p.field_line, p.focus) { self.license_failed = !sys::show_text("RUITANO-licencas.txt", LICENSES); }
        if self.license_failed { ui.add_space(8.0); hint(ui, p, "Não consegui abrir o arquivo de licenças."); }
        ui.add_space(14.0);
    }
}
/// Gerado por `tools/licencas.py`.
const LICENSES: &str = include_str!("../../assets/licencas.txt");

/// Um desenho para cada efeito: a mesma onda, do jeito que ele a deixa.
fn wave(ui: &Ui, r: Rect, i: usize, c: egui::Color32) {
    let n = 15;
    let step = r.width() / n as f32;
    for k in 0..n {
        let (x, t) = (k as f32, (k as f32 + 0.5) / n as f32);
        let bell = (t * std::f32::consts::PI).sin();
        let s = |f: f32| (x * f).sin().abs();
        let v = match i {
            0 => bell * (0.45 + 0.55 * s(1.9)),
            1 => 0.35 + 0.65 * s(0.42),
            2 => (0.3 + 0.7 * s(2.6)) * 0.6,
            3 => 0.5 + 0.5 * s(0.3) - if k % 2 == 0 { 0.3 } else { 0.0 },
            4 => 0.15 + 0.5 * s(2.9),
            5 => if k % 4 < 2 { 0.85 } else { 0.3 },
            6 => 0.2 + 0.8 * (x * 0.8 + (x * 0.7).sin() * 2.0).sin().abs(),
            7 => if (3..12).contains(&k) { 0.45 + 0.2 * s(2.1) } else { 0.06 },
            8 => t * t * 0.9 + 0.1,
            9 => (1.0 - t).powf(1.6) * (0.75 + 0.25 * s(2.0)) + 0.05,
            10 => [1.0, 0.7, 0.1, 0.1, 0.65, 0.45, 0.1, 0.1, 0.4, 0.28, 0.1, 0.1, 0.24, 0.16, 0.06][k],
            12 => 0.2 + 0.65 * s(1.3) * bell.sqrt(),
            13 => 0.3 + 0.6 * s(0.6) * bell.sqrt(),
            14 => 0.55 + 0.45 * s(0.25),
            15 => if k % 2 == 0 { 0.75 * bell } else { 0.25 },
            16 => bell * (0.55 + 0.3 * (x * 2.4).sin()),
            17 => 0.08 + 0.16 * s(3.7),
            18 => bell * (0.3 + 0.7 * s(1.2)),
            _ => 0.35 + 0.22 * (x * 0.75).sin(),
        };
        let h = (v.clamp(0.0, 1.0) * r.height()).max(2.5);
        ui.painter().rect_filled(Rect::from_center_size(pos2(r.left() + (x + 0.5) * step, r.center().y), vec2(3.0, h)), 1.5, c);
    }
}
