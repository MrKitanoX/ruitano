//! A aba Ajustes: o que vale para o programa inteiro, a copia de seguranca e, dentro dela, a tela Sobre.
use super::{pads::Done, state::{Cmd, Lists}, sys, tabs::Tab, theme::{self, Pal, ACCENTS}, view::{hint, line, text, Hero}, widgets::*, App};
use crate::{config::ZOOM, copia, sons::{Disk, MAX_PADS}};
use egui::{pos2, vec2, Align2, CursorIcon, Id, Rect, Sense, Stroke, Ui};
use std::{path::PathBuf, sync::atomic::Ordering::Relaxed};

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
    pub(super) fn settings_tab(&mut self, ui: &mut Ui, p: &Pal, h: &Hero, lists: &Lists) {
        self.head(ui, p, h, "Ajustes", concat!("RUITANO ", env!("CARGO_PKG_VERSION")), None);
        let mut changed = false;
        ui.add_space(4.0);
        changed |= switch_row(ui, p, "eco", "Cancelar eco", "Para quem ouve a call em caixas de som. Com fone, deixe desligado.", &mut self.m.cfg.echo_cancel);
        if switch_row(ui, p, "autostart", "Iniciar com o Windows", "Sua voz já sai limpa quando você liga o PC.", &mut self.m.cfg.autostart) {
            self.m.set_autostart(self.m.cfg.autostart);
            changed = true;
        }
        changed |= switch_row(ui, p, "aviso-na-tela", "Avisar na tela", "Mostra no canto quando você silencia ou troca de perfil, até no jogo em janela.", &mut self.m.cfg.toast);
        if let Some(mut on) = lists.cable.as_ref().filter(|c| c.installed).and_then(|c| c.renamed) {
            if switch_row(ui, p, "nome-cabo", "Chamar o microfone virtual de RUITANO", "Troca o nome do VB-CABLE no Windows inteiro. Desligue para voltar ao original.", &mut on) { let _ = self.m.cmd.send(Cmd::RenameCable(on)); }
            if self.m.live.rename_failed.load(Relaxed) { hint(ui, p, "O Windows não deixou trocar o nome. Feche os apps de call e tente de novo."); ui.add_space(10.0); }
        }
        ui.add_space(4.0);
        line(ui, p);

        ui.add_space(14.0);
        text(ui, "Cor", theme::strong(14.0), p.text, 1);
        ui.add_space(8.0);
        changed |= self.colors(ui, p);
        ui.add_space(12.0);
        text(ui, "Tema", theme::strong(14.0), p.text, 1);
        ui.add_space(6.0);
        const T: [(&str, &str); 3] = [("auto", "Do Windows"), ("claro", "Claro"), ("escuro", "Escuro")];
        let now = T.iter().position(|t| t.0 == self.m.cfg.theme).unwrap_or(0);
        if let Some(i) = choose(ui, p, "tema", &T.map(|t| t.1), now) { self.m.cfg.theme = T[i].0.into(); changed = true; }
        ui.add_space(8.0);
        changed |= self.zoom_row(ui, p);
        if switch_row(ui, p, "compacto", "Janela pequena", "Só o medidor e o botão de silenciar, sempre na frente das outras.", &mut self.m.cfg.compact) { changed = true; }
        ui.add_space(4.0);
        line(ui, p);

        self.update_ui(ui, p, true);
        changed |= switch_row(ui, p, "procurar-sozinho", "Avisar quando sair versão nova", "Procura ao abrir esta janela.", &mut self.m.cfg.check_updates);
        ui.add_space(4.0);
        line(ui, p);

        self.backup_ui(ui, p);
        line(ui, p);
        if self.m.cfg.setup_done && row_button(ui, p, "primeiros-passos", "Primeiros passos", "O que conferir e como escolher o microfone no Discord.", "Ver") { self.m.cfg.setup_done = false; changed = true; self.go(Tab::Voice); }
        if row_button(ui, p, "sobre", "Sobre o RUITANO", "Quem fez, privacidade e licenças.", "Abrir") { self.go(Tab::About); }
        ui.add_space(6.0);
        if changed { self.m.changed(); }
    }
    fn colors(&mut self, ui: &mut Ui, p: &Pal) -> bool {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
        let step = (r.width() - PAD * 2.0) / ACCENTS.len() as f32;
        let now = theme::accent_of(&self.m.cfg.accent);
        let mut changed = false;
        for (i, a) in ACCENTS.iter().enumerate() {
            let c = pos2(r.left() + PAD + step * (i as f32 + 0.5), r.top() + 15.0);
            let q = Rect::from_center_size(c, vec2(30.0, 30.0));
            let o = ui.interact(Rect::from_center_size(pos2(c.x, r.center().y), vec2(step - 2.0, 52.0)), Id::unique(("cor", a.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            say(&o, egui::Role::RadioButton, a.name, Some(i == now));
            ui.painter().circle_filled(c, if i == now { 11.0 } else { 14.0 }, a.dot);
            if i == now { ui.painter().circle_stroke(c, 14.5, Stroke::new(2.0, p.text)); }
            ui.painter().text(pos2(c.x, r.bottom()), Align2::CENTER_BOTTOM, a.name, if i == now { theme::strong(12.0) } else { theme::body(12.0) }, if i == now { p.text } else { p.text2 });
            focus_ring(ui, &o, q, 15.0, p.focus);
            if o.clicked() && i != now { self.m.cfg.accent = a.id.into(); changed = true; }
        }
        changed
    }
    fn zoom_row(&mut self, ui: &mut Ui, p: &Pal) -> bool {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
        let y = r.center().y;
        ui.painter().text(pos2(r.left() + PAD, y), Align2::LEFT_CENTER, "Tamanho das letras e botões", theme::strong(14.0), p.text);
        let z = self.m.cfg.zoom;
        let mut to = z;
        for (sign, name, d, x) in [("−", "Diminuir", -0.1, 124.0), ("+", "Aumentar", 0.1, 34.0)] {
            let b = Rect::from_min_size(pos2(r.right() - PAD - x, y - 17.0), vec2(34.0, 34.0));
            let v = ((z + d) * 10.0).round() / 10.0;
            if !(ZOOM.0 - 0.01..=ZOOM.1 + 0.01).contains(&v) { button_off(ui, b, sign, p.field, p.off_knob, p.line); }
            else if button_named(ui, Id::unique(("tamanho", name)), b, sign, name, p.field, p.text, p.field_line, p.focus) { to = v; }
        }
        ui.painter().text(pos2(r.right() - PAD - 62.0, y), Align2::CENTER_CENTER, format!("{}%", (z * 100.0).round()), theme::strong(14.0), p.text);
        self.m.cfg.zoom = to;
        to != z
    }

    fn backup_ui(&mut self, ui: &mut Ui, p: &Pal) {
        ui.add_space(14.0);
        text(ui, "Cópia de segurança", theme::strong(14.0), p.text, 1);
        ui.add_space(1.0);
        text(ui, "Um arquivo com seus ajustes, sons, vozes e perfis, para guardar ou levar para outro PC. Ao trazer de volta, nada do que está aqui é apagado.", theme::body(12.5), p.text2, 4);
        ui.add_space(10.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
        let w = (r.width() - PAD * 2.0 - 8.0) / 2.0;
        let cell = |k: usize| Rect::from_min_size(pos2(r.left() + PAD + k as f32 * (w + 8.0), r.top()), vec2(w, 34.0));
        let ready = !self.pads.busy() && self.m.board.disk != Disk::Unread;
        for (k, name) in ["Salvar cópia", "Trazer de volta"].into_iter().enumerate() {
            if !ready { button_off(ui, cell(k), name, p.field, p.off_knob, p.line); continue; }
            if !button(ui, Id::unique(("copia", k)), cell(k), name, p.field, p.text, p.field_line, p.focus) { continue; }
            self.note = None;
            let (cfg, board) = (self.m.cfg.clone(), self.m.board.clone());
            if k == 0 { self.pads.spawn(ui.ctx(), move |done| { if let Some(to) = sys::pick_save("RUITANO.copia") { done(Done::Saved(copia::export(&to, &cfg, &board).map(|()| to).map_err(|e| e.to_string()))); } }); }
            else {
                // numeros guardados para os sons que vierem: quem for adicionado enquanto isso fica fora da faixa
                let first = board.next_id.max(1);
                self.m.board.next_id = first + MAX_PADS as u32;
                self.pads.spawn(ui.ctx(), move |done| { if let Some(from) = sys::pick_files(sys::Kind::Copy).into_iter().next() { done(Done::Back(copia::import(&from, first, &board.pads).map(Box::new).map_err(|e| e.to_string()))); } });
            }
        }
        if let Some((bad, t)) = &self.note { ui.add_space(10.0); if *bad { hint(ui, p, t); } else { text(ui, t, theme::body(12.5), p.text2, 3); } }
        ui.add_space(16.0);
    }
    pub(super) fn backup_saved(&mut self, r: Result<PathBuf, String>) {
        self.note = Some(match r {
            Ok(f) => (false, format!("Cópia salva em “{}”.", f.file_name().unwrap_or_default().to_string_lossy())),
            Err(_) => (true, "Não consegui salvar a cópia. Veja se há espaço e tente em outra pasta.".into()),
        });
    }
    pub(super) fn backup_back(&mut self, r: Result<Box<copia::Restored>, String>) {
        self.note = Some(match r {
            Ok(v) => {
                let n = v.board.pads.len();
                v.merge(&mut self.m.cfg, &mut self.m.board);
                self.m.changed();
                self.m.board_now();
                (false, match n { 0 => "Pronto. Os ajustes voltaram; os sons da cópia já estavam aqui.".into(), 1 => "Pronto. Os ajustes voltaram, com 1 som novo.".into(), n => format!("Pronto. Os ajustes voltaram, com {n} sons novos.") })
            }
            Err(_) => (true, "Não consegui ler esse arquivo. Ele precisa ser uma cópia feita pelo RUITANO. Nada mudou aqui.".into()),
        });
    }

    pub(super) fn about_tab(&mut self, ui: &mut Ui, p: &Pal, h: &super::view::Hero) {
        if self.head(ui, p, h, "RUITANO", concat!("Versão ", env!("CARGO_PKG_VERSION")), Some("Voltar")) || ui.input(|i| i.key_pressed(egui::Key::Escape)) { return self.go(Tab::Settings); }
        ui.add_space(14.0);
        text(ui, "Criado por", theme::body(12.5), p.text2, 1);
        text(ui, AUTHOR, theme::title(24.0), p.text, 1);
        ui.add_space(4.0);
        text(ui, "Ideia, direção e testes. Programado com o Claude, da Anthropic.", theme::body(12.5), p.text2, 2);
        ui.add_space(10.0);
        text(ui, "Sua voz é tratada neste computador. Ela não é enviada a ninguém, e só fica guardado o som que você mandar gravar. A internet só serve para procurar e baixar atualizações no GitHub.", theme::body(12.5), p.text2, 4);
        ui.add_space(6.0);
        text(ui, "Código aberto, com a licença MIT: qualquer pessoa pode ler, usar e mudar.", theme::body(12.5), p.text2, 2);
        ui.add_space(14.0);
        line(ui, p);
        ui.add_space(12.0);
        text(ui, "Feito com o trabalho de", theme::strong(14.0), p.text, 1);
        ui.add_space(4.0);
        for (name, what, url) in CREDITS {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::hover());
            let o = ui.interact(r, Id::unique(("credito", name)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            say(&o, egui::Role::Link, name, None);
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
