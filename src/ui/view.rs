//! As partes da janela, de cima para baixo.
use super::{tabs::Tab, state::{Cmd, Lists, Model, COLS}, sys, theme::{self, Pal}, widgets::*, App};
use crate::{config::{VOICE_MAX, VOICE_MIN}, dsp::efeitos::{self, EFFECTS}, platform::{is_browser, AppInfo, Ask, Listener}, shared::Status};
use egui::{pos2, vec2, Align2, Color32, CursorIcon, Id, Rect, Sense, Shape, Stroke, Ui};
use std::{sync::atomic::Ordering::Relaxed, time::{Duration, Instant}};

pub struct Hero { title: &'static str, sub: String, pub bg: Color32, pub fg: Color32, pub fg2: Color32, raw: Color32, meter: bool }

struct Notice { title: &'static str, body: String, button: &'static str, act: Act }
enum Act { Name, Keys, Restart, Privacy, Sound, Comm, Recording, Cable }

fn stem(exe: &str) -> &str { exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(exe) }
fn meaning(v: u32) -> &'static str {
    match v {
        0 => "Sem filtro: passa tudo, inclusive o ruído.",
        1..=34 => "Leve: só abaixa o chiado de fundo.",
        35..=64 => "Equilibrada: reduz ruídos comuns sem mexer na voz.",
        65..=89 => "Forte: tira teclado, ventilador e rua. Recomendada.",
        _ => "Máxima: fundo em silêncio. Se a voz soar estranha, diminua.",
    }
}

/// "Discord e Google Chrome": ate dois nomes, e quantos mais.
fn names(v: &[&str]) -> String {
    match v { [] => String::new(), [a] => a.to_string(), [a, b] => format!("{a} e {b}"), [a, b, r @ ..] => format!("{a}, {b} e mais {}", r.len()) }
}
/// Quem recebe a voz ja tratada.
fn hearing(ears: &[Listener]) -> Option<String> {
    let v: Vec<&str> = ears.iter().filter(|l| l.clean).map(|l| l.title.as_str()).collect();
    (!v.is_empty()).then(|| format!("{} {} ouvindo você.", names(&v), if v.len() == 1 { "está" } else { "estão" }))
}

impl Model {
    fn lists(&self) -> std::sync::Arc<Lists> { self.live.lists.lock().unwrap().clone() }
    /// (parado, bloqueado, sem mic, sem microfone virtual)
    pub(super) fn trouble(&self) -> (bool, bool, bool, bool) {
        let (l, s) = (self.lists(), self.status());
        let stopped = self.live.stopped.load(Relaxed) || matches!(s, Status::Error | Status::MicBusy);
        let blocked = l.blocked || s == Status::MicBlocked;
        (stopped, blocked, !blocked && (s == Status::NoMic || (l.ready && l.mics.is_empty())), s == Status::NoCable || l.cable.as_ref().is_some_and(|c| !c.installed))
    }
    /// O motor esta vivo, mas o Windows nao entrega o som. Ele tenta sozinho: religar nao mudaria nada.
    fn waiting(&self) -> bool { !self.live.stopped.load(Relaxed) && matches!(self.status(), Status::Error | Status::MicBusy) }
    pub fn hero(&self, p: &Pal) -> Hero {
        let (stopped, blocked, nomic, nocable) = self.trouble();
        let muted = self.sh.muted.load(Relaxed) != 0;
        let (title, sub, good) = if self.waiting() { if self.status() == Status::MicBusy { ("Microfone ocupado", "Outro programa está usando seu microfone.", false) } else { ("Sem áudio", "Tentando de novo.", false) } }
            else if stopped { ("Parado", "O microfone não está sendo processado.", false) }
            else if blocked { ("Sem acesso", "O Windows não deixa usar o microfone.", false) }
            else if nomic { ("Sem microfone", "Nenhum microfone encontrado.", false) }
            else if nocable && self.lists().cable.as_ref().is_some_and(|c| c.off.is_some()) { ("Quase pronto", "O microfone virtual está desativado.", false) }
            else if nocable { ("Quase pronto", "Falta o microfone virtual.", false) }
            else if muted { ("Microfone mudo", "Ninguém ouve sua voz. Os sons que você tocar continuam.", false) }
            else if self.status() == Status::Starting { ("Ligando", "Só um instante.", self.cfg.enabled) }
            else if self.cfg.enabled { ("Voz limpa", "O filtro está ligado.", true) }
            else { ("Filtro desligado", "O ruído passa junto com a sua voz.", false) };
        let meter = !(stopped || blocked || nomic);
        let live = meter && !nocable && !muted && self.status() != Status::Starting;
        let sub = if live && self.live.clip.load(Relaxed) { Some("Sua voz está estourando no microfone.".to_string()) }
            else if let (true, Some(k)) = (live, self.sh.talk()) {
                Some(if self.sh.talking.load(Relaxed) != 0 { "Falando. Solte a tecla para fechar.".to_string() } else if k == crate::shared::NO_KEY { "Microfone fechado, esperando a lista de teclas.".into() } else { format!("Fechado. Segure {} para falar.", sys::key_name(k)) })
            }
            else if good { hearing(&self.lists().ears) } else { None }.unwrap_or_else(|| sub.to_string());
        if good { Hero { title, sub, bg: p.hero_on, fg: p.hero_on_fg, fg2: p.hero_on_fg2, raw: p.hero_on_raw, meter } }
        else { Hero { title, sub, bg: p.hero_off, fg: p.text, fg2: p.text2, raw: p.off_knob, meter } }
    }
}

/// Onde e com que cores desenhar o medidor: basta para refazer so ele entre dois quadros da janela.
#[derive(Clone, Copy)]
pub struct Meter { left: f32, mid: f32, width: f32, fg: Color32, raw: Color32 }
impl Meter {
    /// Uma forma so com todas as barras; `Raster` a reconhece por isso.
    pub fn shape(&self, hist: &[(u8, u8); COLS]) -> Shape {
        let step = (self.width + 3.0) / COLS as f32;
        let mut bars = Vec::with_capacity(COLS * 2);
        for (i, (a, b)) in hist.iter().enumerate() {
            let x = self.left + i as f32 * step + 1.5;
            let bar = |v: u8, c| Shape::rect_filled(Rect::from_center_size(pos2(x, self.mid), vec2(3.0, (v as f32 / 255.0 * 64.0).max(3.0))), 1.5, c);
            if a > b { bars.push(bar(*a, self.raw)); }
            bars.push(bar(*b, self.fg));
        }
        Shape::Vec(bars)
    }
}

pub(super) fn line(ui: &mut Ui, p: &Pal) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r.shrink2(vec2(PAD, 0.0)), 0.0, p.line);
}
pub(super) fn text(ui: &mut Ui, s: &str, font: egui::FontId, color: Color32, rows: usize) {
    let w = ui.available_width();
    let g = galley(ui, s, font, color, w - PAD * 2.0, rows);
    let (r, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
    put(ui.painter(), r.min + vec2(PAD, 0.0), g);
}
/// Aviso discreto dentro de uma secao.
pub(super) fn hint(ui: &mut Ui, p: &Pal, s: &str) {
    let w = ui.available_width();
    let g = galley(ui, s, theme::body(12.5), p.warn_fg, w - PAD * 2.0 - 24.0, 4);
    let (r, _) = ui.allocate_exact_size(vec2(w, g.size().y + 18.0), Sense::hover());
    ui.painter().rect_filled(r.shrink2(vec2(PAD, 0.0)), 8.0, p.warn_bg);
    put(ui.painter(), r.min + vec2(PAD + 12.0, 9.0), g);
}
/// Rotulo a esquerda e valor a direita, na mesma linha de base.
pub(super) fn label_value(ui: &mut Ui, p: &Pal, label: &str, value: &str, size: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), (size * 1.3).round()), Sense::hover());
    let y = r.bottom();
    ui.painter().text(pos2(r.left() + PAD, y - (size - 14.0) * 0.22), Align2::LEFT_BOTTOM, label, theme::strong(14.0), p.text);
    let font = if size > 16.0 { theme::title(size) } else { theme::strong(size) };
    ui.painter().text(pos2(r.right() - PAD, y), Align2::RIGHT_BOTTOM, value, font, p.text);
}

impl App {
    pub(super) fn contents(&mut self, ui: &mut Ui, p: &Pal, hero: &Hero) {
        let lists = self.m.lists();
        if self.tab != Tab::Voice { self.muted_bar(ui, p); }
        if self.m.save_failed() && self.tab != Tab::Voice { hint(ui, p, "Não consegui salvar suas mudanças. Vou tentar de novo."); }
        match self.tab {
            Tab::Voice => {}
            Tab::Tone => return self.tone_tab(ui, p, hero),
            Tab::Effects => return self.effects_tab(ui, p, hero),
            Tab::Cast => return self.cast_tab(ui, p, hero, &lists),
            Tab::Keys => return self.keys_tab(ui, p, hero),
            Tab::Settings => return self.settings_tab(ui, p, hero, &lists),
            Tab::About => return self.about_tab(ui, p, hero),
            Tab::Profiles => return self.profiles_tab(ui, p, hero),
        }
        let mut changed = self.hero_ui(ui, p, hero);
        self.update_ui(ui, p, false);
        self.notices(ui, p, &lists);
        changed |= self.effect_row(ui, p);
        self.start_ui(ui, p, &lists);
        if self.m.save_failed() {
            ui.add_space(12.0);
            hint(ui, p, "Não consegui salvar suas escolhas. Trocas de microfone ou de aplicativo só valem depois de salvar. Vou tentar de novo.");
        }

        ui.add_space(12.0);
        let v = (self.m.cfg.intensity * 100.0).round() as u32;
        label_value(ui, p, "Intensidade do filtro", &v.to_string(), 24.0);
        ui.add_space(3.0);
        changed |= slider(ui, p, "intensidade", &mut self.m.cfg.intensity, Scale::Linear(1.0), self.m.cfg.enabled);
        ui.add_space(3.0);
        text(ui, if self.m.cfg.enabled { meaning(v) } else { "Vale quando o filtro estiver ligado." }, theme::body(12.5), p.text2, 1);
        ui.add_space(9.0);
        let v = (self.m.cfg.voice_volume * 100.0).round() as u32;
        let auto = self.m.cfg.auto_volume;
        label_value(ui, p, "Volume da sua voz", &if auto { "Automático".into() } else { format!("{v}%") }, 14.0);
        // mexer na barra e escolher o volume a mao
        if slider(ui, p, "volume-voz", &mut self.m.cfg.voice_volume, Scale::Gain(VOICE_MIN, VOICE_MAX), !auto) { self.m.cfg.auto_volume = false; changed = true; }
        { text(ui, if auto { "O RUITANO cuida do volume. Mexa na barra para escolher." } else { match v { 100 => "Normal. Aumente se os outros ouvirem você baixo.", 101.. => "Mais alta e mais clara, sem estourar.", _ => "Dois cliques na barra voltam para 100%." } }, theme::body(12.5), p.text2, 1); }
        ui.add_space(2.0);
        changed |= switch_row(ui, p, "volume-automatico", "Volume automático", "Deixa sua voz sempre na mesma altura.", &mut self.m.cfg.auto_volume);
        line(ui, p);
        self.voice_ui(ui, p, false);
        line(ui, p);

        ui.add_space(11.0);
        text(ui, "Microfone", theme::strong(14.0), p.text, 1);
        ui.add_space(6.0);
        changed |= self.mic_select(ui, p, &lists);
        // com um aviso maior na tela, quem fala do mudo e a linha do teste de voz
        if self.m.live.mute.load(Relaxed) && !self.has_notice(&lists) {
            ui.add_space(8.0);
            hint(ui, p, "Seu microfone não está mandando som. Veja se ele está ligado e sem mudo.");
        }
        let chosen = self.m.cfg.mic_id.as_deref();
        if lists.mics.iter().any(|m| m.wireless && chosen.map_or(m.is_default, |id| id == m.id)) {
            ui.add_space(8.0);
            text(ui, "Este é Bluetooth: com o microfone dele aberto, o fone toca com som de telefone. Se der, use outro microfone.", theme::body(12.5), p.text2, 3);
        }
        self.tune_ui(ui, p);
        line(ui, p);

        if let Some(c) = lists.cable.as_ref().filter(|c| c.installed) {
            self.call_mic(ui, p, &c.mic_name);
            line(ui, p);
        }

        self.profiles_row(ui, p);
        line(ui, p);
        ui.add_space(8.0);
        self.footer(ui, p);
        if changed { self.m.changed(); }
    }

    /// So aparece com um efeito ligado: ninguem entra na call com voz de robo sem saber.
    fn effect_row(&mut self, ui: &mut Ui, p: &Pal) -> bool {
        let k = efeitos::index_of(&self.m.cfg.effect) as usize;
        if !self.m.cfg.effect_on || k == 0 { return false; }
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::hover());
        ui.painter().rect_filled(r, 0.0, p.on);
        let w = r.width() - PAD * 2.0 - 84.0 - 12.0;
        let a = galley(ui, &format!("Efeito ligado: {}", EFFECTS[k].1), theme::strong(14.5), p.on_knob, w, 1);
        let b = galley(ui, "Todo mundo na call ouve você assim.", theme::body(12.5), p.on_knob, w, 1);
        put(ui.painter(), pos2(r.left() + PAD, r.top() + 11.0), a);
        put(ui.painter(), pos2(r.left() + PAD, r.top() + 31.0), b);
        let q = Rect::from_min_size(pos2(r.right() - PAD - 84.0, r.center().y - 17.0), vec2(84.0, 34.0));
        if !button(ui, Id::unique("tirar-efeito"), q, "Tirar", p.on, p.on_knob, p.on_knob, p.on_knob) { return false; }
        self.m.cfg.effect_on = false;
        true
    }

    /// Fora da aba Voz: quem esta mudo ve e resolve de qualquer lugar.
    fn muted_bar(&mut self, ui: &mut Ui, p: &Pal) {
        if self.m.sh.muted.load(Relaxed) == 0 { return; }
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
        ui.painter().rect_filled(r, 0.0, p.warn_bg);
        ui.painter().text(pos2(r.left() + PAD, r.center().y), Align2::LEFT_CENTER, "Seu microfone está mudo.", theme::strong(13.5), p.warn_fg);
        let b = Rect::from_min_size(pos2(r.right() - PAD - 116.0, r.center().y - 16.0), vec2(116.0, 32.0));
        if button(ui, Id::unique("voltar-a-falar"), b, "Voltar a falar", p.warn_fg, p.warn_bg, p.warn_fg, p.focus) { self.m.send(Ask::Mute, 0); }
    }
    /// A janela pequena: estado, medidor e silenciar.
    pub(super) fn small_ui(&mut self, ui: &mut Ui, p: &Pal, h: &Hero) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), super::SMALL.y), Sense::hover());
        ui.painter().rect_filled(r, 0.0, h.bg);
        let pad = 14.0;
        put(ui.painter(), pos2(r.left() + pad, r.top() + 6.0), galley(ui, h.title, theme::title(19.0), h.fg, r.width() - pad * 2.0 - 56.0, 1));
        let sw = Rect::from_min_size(pos2(r.right() - pad - 44.0, r.top() + 8.0), vec2(44.0, 25.0));
        let o = ui.interact(sw.expand(5.0), Id::unique("filtro"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        say(&o, egui::Role::Switch, "Filtro de ruído", Some(self.m.cfg.enabled));
        if o.clicked() { self.m.cfg.enabled = !self.m.cfg.enabled; self.m.changed(); }
        paint_switch(ui.painter(), sw, self.m.cfg.enabled, h.fg, h.bg, h.fg);
        let ring = if p.dark || h.bg != p.hero_on { p.focus } else { h.fg };
        focus_ring(ui, &o, sw, 12.5, ring);
        self.meter = None;
        if h.meter {
            let m = Meter { left: r.left() + pad, mid: r.top() + 72.0, width: r.width() - pad * 2.0, fg: h.fg, raw: h.raw };
            ui.painter().add(m.shape(&self.m.live.hist.lock().unwrap()));
            self.meter = Some(m);
        } else { put(ui.painter(), pos2(r.left() + pad, r.top() + 44.0), galley(ui, &h.sub, theme::body(12.5), h.fg2, r.width() - pad * 2.0, 3)); }
        let muted = self.m.sh.muted.load(Relaxed) != 0;
        let (y, big) = (r.bottom() - 40.0, 88.0);
        let b = Rect::from_min_max(pos2(r.left() + pad, y), pos2(r.right() - pad - big - 8.0, y + 30.0));
        let (bg, fg) = if muted { (h.fg, h.bg) } else { (h.bg, h.fg) };
        let edge = h.fg2.gamma_multiply(0.7);
        if button(ui, Id::unique("mudo"), b, if muted { "Voltar a falar" } else { "Silenciar" }, bg, fg, edge, ring) { self.m.send(Ask::Mute, 0); }
        let b = Rect::from_min_size(pos2(r.right() - pad - big, y), vec2(big, 30.0));
        if button(ui, Id::unique("ampliar"), b, "Ampliar", h.bg, h.fg, edge, ring) { self.m.cfg.compact = false; self.m.changed(); }
    }

    fn has_notice(&self, l: &Lists) -> bool {
        let (stopped, blocked, nomic, nocable) = self.m.trouble();
        stopped || blocked || nomic || nocable || l.cable.as_ref().is_some_and(|c| c.is_default_output)
    }

    fn hero_ui(&mut self, ui: &mut Ui, p: &Pal, h: &Hero) -> bool {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), if h.meter { 174.0 } else { 92.0 }), Sense::hover());
        ui.painter().rect_filled(r, 0.0, h.bg);
        let t = galley(ui, h.title, theme::title(29.0), h.fg, r.width() - PAD * 2.0 - 84.0, 1);
        let s = galley(ui, &h.sub, theme::body(13.5), h.fg2, r.width() - PAD * 2.0 - 84.0, 2);
        put(ui.painter(), pos2(r.left() + PAD - 1.0, r.top() + 10.0), t);
        put(ui.painter(), pos2(r.left() + PAD, r.top() + 50.0), s);

        let sw = Rect::from_min_size(pos2(r.right() - PAD - 68.0, r.top() + 18.0), vec2(68.0, 38.0));
        let resp = ui.interact(sw.expand(6.0), Id::unique("filtro"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        say(&resp, egui::Role::Switch, "Filtro de ruído", Some(self.m.cfg.enabled));
        if resp.clicked() { self.m.cfg.enabled = !self.m.cfg.enabled; }
        paint_switch(ui.painter(), sw, self.m.cfg.enabled, h.fg, h.bg, h.fg);
        focus_ring(ui, &resp, sw, 19.0, if p.dark || h.bg != p.hero_on { p.focus } else { h.fg });

        self.meter = None;
        if !h.meter { return resp.clicked(); }
        // Medidor: atras, o que entra; na frente, o que sai. A sobra e o ruido tirado.
        let area_l = r.left() + PAD;
        let m = Meter { left: area_l, mid: r.top() + 108.0, width: r.width() - PAD * 2.0, fg: h.fg, raw: h.raw };
        ui.painter().add(m.shape(&self.m.live.hist.lock().unwrap()));
        self.meter = Some(m);
        let y = r.bottom() - 18.0;
        let mut x = area_l;
        for (c, s) in [(h.raw, "O que entra"), (h.fg, "O que sai")] {
            ui.painter().rect_filled(Rect::from_center_size(pos2(x + 1.5, y), vec2(3.0, 12.0)), 1.5, c);
            let q = ui.painter().text(pos2(x + 9.0, y), Align2::LEFT_CENTER, s, theme::body(12.0), h.fg2);
            x = q.right() + 18.0;
        }
        let muted = self.m.sh.muted.load(Relaxed) != 0;
        let s = if muted { "Voltar a falar" } else { "Silenciar" };
        let bw = text_width(ui, s, theme::strong(13.0)) + 24.0;
        let b = Rect::from_min_size(pos2(r.right() - PAD - bw, y - 14.0), vec2(bw, 28.0));
        let (bg, fg) = if muted { (h.fg, h.bg) } else { (h.bg, h.fg) };
        if button(ui, Id::unique("mudo"), b, s, bg, fg, if muted { h.fg } else { h.fg2.gamma_multiply(0.7) }, if p.dark || h.bg != p.hero_on { p.focus } else { h.fg }) { self.m.send(Ask::Mute, 0); }
        resp.clicked()
    }

    fn notices(&mut self, ui: &mut Ui, p: &Pal, lists: &Lists) {
        let (stopped, blocked, nomic, nocable) = self.m.trouble();
        let mut v = Vec::new();
        if self.m.waiting() {
            v.push(if self.m.status() == Status::MicBusy { Notice { title: "Outro programa está usando seu microfone", body: "Ninguém ouve você na call agora. Feche esse programa, ou desmarque “Permitir que aplicativos assumam controle exclusivo” nas propriedades do microfone, aba Avançado. O RUITANO volta sozinho.".into(), button: "Abrir painel de som", act: Act::Recording } }
                else { Notice { title: "O Windows não está entregando o som", body: "Ninguém ouve você na call agora. O RUITANO tenta de novo sozinho. Se demorar, desconecte e conecte o microfone.".into(), button: "Ver entradas de som", act: Act::Sound } });
        } else if stopped {
            v.push(Notice { title: "O RUITANO parou de funcionar", body: "Sem ele, ninguém ouve você na call.".into(), button: "Religar", act: Act::Restart });
        } else {
            if blocked { v.push(Notice { title: "Microfone bloqueado no Windows", body: "Ative “Acesso ao microfone” e “Permitir que aplicativos da área de trabalho acessem seu microfone”.".into(), button: "Abrir privacidade", act: Act::Privacy }); }
            if nomic { v.push(Notice { title: "Nenhum microfone encontrado", body: "Conecte um microfone. O RUITANO começa sozinho quando ele aparecer.".into(), button: "Ver entradas de som", act: Act::Sound }); }
            if let Some((name, out)) = lists.cable.as_ref().and_then(|c| c.off.as_ref()).filter(|_| nocable) {
                let tab = if *out { "Reprodução" } else { "Gravação" };
                v.push(Notice { title: "O microfone virtual está desativado", body: format!("Sua voz não chega à call. No painel de som, aba {tab}, clique com o botão direito na lista e marque “Mostrar Dispositivos Desabilitados”. Depois, clique com o botão direito em “{name}” e escolha “Habilitar”."), button: "Abrir painel de som", act: if *out { Act::Comm } else { Act::Recording } });
            } else if nocable { v.push(Notice { title: "Falta instalar o VB-CABLE", body: "É o microfone virtual que leva sua voz para a call, feito pela VB-Audio. Baixe no site, extraia a pasta, abra o VBCABLE_Setup_x64 como administrador e reinicie o PC. Depois de reiniciar, o RUITANO abre aqui para terminar.".into(), button: "Abrir site do VB-CABLE", act: Act::Cable }); }
            if lists.cable.as_ref().is_some_and(|c| c.installed && c.only_comm) {
                v.push(Notice { title: "Falta trocar a saída de comunicações", body: "O som das calls ainda está indo para o microfone virtual. No painel de som, clique com o botão direito no seu fone e escolha “Definir como Dispositivo de Comunicação Padrão”.".into(), button: "Abrir painel de som", act: Act::Comm });
            } else if lists.cable.as_ref().is_some_and(|c| c.installed && c.is_default_output) {
                v.push(Notice { title: "O som do PC está indo para o microfone virtual", body: "Você pode ficar sem ouvir o PC ou a call. No Windows, escolha seu fone ou caixa de som como saída padrão e de comunicações.".into(), button: "Escolher saída", act: Act::Sound });
            }
        }
        if self.m.sh.other_mic.load(Relaxed) != 0 && !(stopped || blocked || nomic) {
            let now = lists.mics.iter().find(|m| m.is_default).map_or("o padrão do Windows".to_string(), |m| format!("“{}”", m.name));
            v.push(Notice { title: "O microfone que você escolheu sumiu", body: format!("Enquanto isso, a call ouve você por {now}. Quando o seu voltar, o RUITANO troca sozinho."), button: "Ver entradas de som", act: Act::Sound });
        }
        // Quem usa o microfone direto nao passa pelo filtro, nem pelo mudo daqui.
        let raw: Vec<&str> = lists.ears.iter().filter(|l| !l.clean).map(|l| l.title.as_str()).collect();
        if let Some(c) = lists.cable.as_ref().filter(|c| c.installed && !raw.is_empty()) {
            let one = raw.len() == 1;
            v.push(Notice { title: if one { "Um aplicativo ouve você sem o filtro" } else { "Aplicativos ouvem você sem o filtro" }, body: format!("{} {} direto do seu microfone, sem filtro, efeito ou mudo do RUITANO. Nas configurações de voz, escolha “{}” como microfone.", names(&raw), if one { "pega o som" } else { "pegam o som" }, c.mic_name), button: "Copiar nome", act: Act::Name });
        }
        let mute = self.m.board.keys[crate::sons::Act::Mute as usize];
        if self.m.sh.key_bad(mute) { v.push(Notice { title: "A tecla de silenciar não funciona agora", body: format!("Outro programa pegou {}. Se você a apertar, seu microfone continua aberto.", sys::key_name(mute)), button: "Ver atalhos", act: Act::Keys }); }
        for (i, n) in v.into_iter().enumerate() {
            let w = ui.available_width();
            let t = galley(ui, n.title, theme::strong(14.5), p.warn_fg, w - PAD * 2.0, 2);
            let b = galley(ui, &n.body, theme::body(13.0), p.warn_fg, w - PAD * 2.0, 6);
            let (th, bh) = (t.size().y, b.size().y);
            let (r, _) = ui.allocate_exact_size(vec2(w, th + bh + 74.0), Sense::hover());
            ui.painter().rect_filled(r, 0.0, p.warn_bg);
            if i > 0 { ui.painter().hline(r.x_range().shrink(PAD), r.top(), Stroke::new(1.0, p.warn_fg.gamma_multiply(0.3))); }
            put(ui.painter(), pos2(r.left() + PAD, r.top() + 14.0), t);
            put(ui.painter(), pos2(r.left() + PAD, r.top() + 16.0 + th), b);
            let bw = text_width(ui, n.button, theme::strong(13.0)) + 28.0;
            let br = Rect::from_min_size(pos2(r.left() + PAD, r.bottom() - 48.0), vec2(bw, 32.0));
            if button(ui, Id::unique(("aviso", n.title)), br, n.button, p.warn_fg, p.warn_bg, p.warn_fg, p.focus) {
                match n.act {
                    Act::Name => if let Some(c) = &lists.cable { if sys::copy_text(&c.mic_name) { self.copied = Some(Instant::now()); } },
                    Act::Keys => self.go(Tab::Keys),
                    Act::Restart => self.m.restart_engine(),
                    Act::Privacy => sys::open_settings("ms-settings:privacy-microphone"),
                    Act::Sound => sys::open_settings("ms-settings:sound"),
                    Act::Comm => sys::open_settings(sys::SOUND_PANEL),
                    Act::Recording => sys::open_settings(sys::RECORDING_PANEL),
                    Act::Cable => { sys::open_settings(super::CABLE_SITE); if !self.m.fake { crate::platform::open_after_restart(); } }
                }
            }
        }
    }

    fn mic_select(&mut self, ui: &mut Ui, p: &Pal, l: &Lists) -> bool {
        let def = l.mics.iter().find(|m| m.is_default).map(|m| m.name.as_str());
        let sel = self.m.cfg.mic_id.clone();
        let current = match &sel {
            None => def.map_or("Padrão do Windows".to_string(), |n| format!("{n}, padrão")),
            Some(id) => l.mics.iter().find(|m| &m.id == id).map_or(if l.ready { "Desconectado. Escolha outro ou reconecte.".into() } else { "Procurando…".into() }, |m| m.name.clone()),
        };
        let mut items = Vec::new();
        if !l.mics.is_empty() {
            items.push(Item { label: "Padrão do Windows".into(), note: def.unwrap_or("Acompanha a escolha do Windows").into(), selected: sel.is_none() });
            items.extend(l.mics.iter().map(|m| Item { label: m.name.clone(), note: String::new(), selected: sel.as_deref() == Some(&m.id) }));
        }
        let (r, pick) = select(ui, p, "mic", &current, &items, "Nenhum microfone conectado.");
        if r.clicked() { let _ = self.m.cmd.send(Cmd::Refresh); }
        let Some(i) = pick else { return false };
        self.m.cfg.mic_id = if i == 0 { None } else { Some(l.mics[i - 1].id.clone()) };
        true
    }

    pub(super) fn app_audio(&mut self, ui: &mut Ui, p: &Pal, l: &Lists) -> bool {
        let mut changed = switch_row(ui, p, "som-app", "Som de um aplicativo", "Toca na call o som do app que você escolher. Não passa pelo filtro.", &mut self.m.cfg.app_audio);
        if !self.m.cfg.app_audio { self.m.live.apps_open.store(false, Relaxed); return changed; }

        // um item por programa; quem esta tocando vem primeiro
        let mut apps: Vec<&AppInfo> = Vec::new();
        for a in &l.apps { if !apps.iter().any(|b| b.exe.eq_ignore_ascii_case(&a.exe)) { apps.push(a); } }
        apps.sort_by_key(|a| !l.apps.iter().any(|b| b.playing && b.exe.eq_ignore_ascii_case(&a.exe)));
        let sel = self.m.cfg.app_exe.clone();
        let name = |exe: &str| l.apps.iter().find(|a| a.exe.eq_ignore_ascii_case(exe)).map(|a| a.title.clone()).filter(|t| !t.is_empty()).unwrap_or_else(|| stem(exe).to_string());
        let current = sel.as_deref().map_or("Escolha o aplicativo".to_string(), name);
        let items: Vec<Item> = apps.iter().map(|a| Item {
            label: name(&a.exe), selected: sel.as_deref().is_some_and(|s| s.eq_ignore_ascii_case(&a.exe)),
            note: if l.apps.iter().any(|b| b.playing && b.exe.eq_ignore_ascii_case(&a.exe)) { "Tocando agora".into() } else { String::new() },
        }).collect();
        ui.add_space(-4.0);
        let (_, pick) = select(ui, p, "app", &current, &items, if l.apps_ready { "Nenhum aplicativo com som agora. Dê play no app que você quer e ele aparece aqui." } else { "Procurando…" });
        let open = is_open(ui, "app");
        if self.m.live.apps_open.swap(open, Relaxed) != open && open { let _ = self.m.cmd.send(Cmd::Refresh); }
        if let Some(i) = pick { self.m.cfg.app_exe = Some(apps[i].exe.clone()); changed = true; }

        ui.add_space(6.0);
        let st = match (&sel, self.m.sh.app_state.load(Relaxed)) {
            (None, _) => "Nada é enviado até você escolher.".to_string(),
            (Some(_), 2) => format!("Enviando {current} para a call."),
            (Some(_), 3) => format!("Não consegui capturar {current}. Feche e abra o app."),
            _ => format!("Esperando {current} abrir ou tocar."),
        };
        text(ui, &st, theme::body(12.5), p.text2, 2);
        if sel.as_deref().is_some_and(is_browser) {
            ui.add_space(8.0);
            hint(ui, p, "Se a call estiver aberta neste navegador, os outros vão ouvir a própria voz de volta. Use outro navegador para a call.");
        }
        ui.add_space(10.0);
        label_value(ui, p, "Volume do app", &format!("{}%", (self.m.cfg.app_volume * 100.0).round()), 14.0);
        changed |= slider(ui, p, "volume-app", &mut self.m.cfg.app_volume, Scale::Linear(2.0), true);
        changed |= switch_row(ui, p, "abaixar", "Abaixar quando eu falar", "A música cai enquanto você fala e volta sozinha depois.", &mut self.m.cfg.duck);
        ui.add_space(4.0);
        changed
    }

    fn call_mic(&mut self, ui: &mut Ui, p: &Pal, name: &str) {
        let w = ui.available_width();
        let (r, _) = ui.allocate_exact_size(vec2(w, 60.0), Sense::hover());
        let done = self.copied.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
        if done { ui.ctx().request_repaint_after(Duration::from_millis(250)); }
        let bw = 84.0;
        let a = galley(ui, "No Discord, WhatsApp ou Meet, escolha", theme::body(12.5), p.text2, w - PAD * 2.0 - bw - 12.0, 1);
        let b = galley(ui, name, theme::strong(15.0), p.text, w - PAD * 2.0 - bw - 12.0, 1);
        put(ui.painter(), pos2(r.left() + PAD, r.top() + 10.0), a);
        put(ui.painter(), pos2(r.left() + PAD, r.top() + 28.0), b);
        let br = Rect::from_min_size(pos2(r.right() - PAD - bw, r.center().y - 17.0), vec2(bw, 34.0));
        if button(ui, Id::unique("copiar"), br, if done { "Copiado" } else { "Copiar" }, p.field, p.text, p.field_line, p.focus) && sys::copy_text(name) {
            self.copied = Some(Instant::now());
            ui.ctx().request_repaint_after(Duration::from_millis(2050));
        }
    }

    fn footer(&mut self, ui: &mut Ui, p: &Pal) {
        let (stopped, blocked, nomic, _) = self.m.trouble();
        let c = self.m.live.cpu.load(Relaxed);
        let strain = self.m.live.strain.load(Relaxed);
        let s = if stopped || blocked || nomic { "Sem uso de processador agora".to_string() }
            else if strain { "O PC está no limite e sua voz pode falhar. Feche algum programa.".to_string() }
            else if c == 0 { "Usando menos de 0,1% do processador".to_string() }
            else { format!("Usando {},{}% do processador", c / 10, c % 10) };
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
        ui.painter().text(pos2(r.left() + PAD, r.top() + 3.0), Align2::LEFT_TOP, s, theme::body(12.0), if strain { p.warn_fg } else { p.text2 });
    }
}
