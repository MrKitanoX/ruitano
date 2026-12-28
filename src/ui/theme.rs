//! Cores e letras. Identidade: roxo. Claro: bloco roxo com branco; escuro: noite roxa com luz lilas.
use egui::{self, epaint::text::VariationCoords, Color32, FontData, FontDefinitions, FontFamily, FontId};
use std::sync::{atomic::{AtomicUsize, Ordering::Relaxed}, Arc};

#[derive(Clone, Copy)]
pub struct Pal {
    pub dark: bool,
    pub bg: Color32,
    pub line: Color32,
    pub text: Color32,
    pub text2: Color32,
    pub field: Color32,
    pub field_line: Color32,
    pub hover: Color32,
    /// parte cheia de controles ligados, e o que vai por cima dela
    pub on: Color32,
    pub on_knob: Color32,
    pub off_knob: Color32,
    pub hero_on: Color32,
    pub hero_on_fg: Color32,
    pub hero_on_fg2: Color32,
    /// som que entra (atras) no medidor ligado
    pub hero_on_raw: Color32,
    pub hero_off: Color32,
    pub warn_bg: Color32,
    pub warn_fg: Color32,
    pub focus: Color32,
}
const fn c(h: u32) -> Color32 { Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8) }
pub const LIGHT: Pal = Pal {
    dark: false, bg: c(0xF7F5FA), line: c(0xE1DCE8), text: c(0x1A1424), text2: c(0x5D5668), field: c(0xFFFFFF), field_line: c(0x8B8398),
    hover: c(0xEEEAF4), on: c(0x4C1D95), on_knob: c(0xFFFFFF), off_knob: c(0x736B80),
    hero_on: c(0x7430DC), hero_on_fg: c(0xFFFFFF), hero_on_fg2: c(0xEADFFF), hero_on_raw: c(0xC3A5F5), hero_off: c(0xE5E1EB),
    warn_bg: c(0xFFDFD4), warn_fg: c(0x7E230C), focus: c(0x1660C9),
};
pub const DARK: Pal = Pal {
    dark: true, bg: c(0x141119), line: c(0x2B2634), text: c(0xF0EDF5), text2: c(0xA9A2B5), field: c(0x1F1A27), field_line: c(0x706880),
    hover: c(0x1D1825), on: c(0xB48CFF), on_knob: c(0x1A1424), off_knob: c(0xA098AD),
    hero_on: c(0x2A1A4A), hero_on_fg: c(0xD0B5FF), hero_on_fg2: c(0xC0AEE0), hero_on_raw: c(0x7B62B1), hero_off: c(0x1F1A27),
    warn_bg: c(0x42190F), warn_fg: c(0xFFC1AD), focus: c(0x86B7FF),
};
/// Uma cor para a janela inteira: muda o topo, os botoes cheios e as chaves; textos e fundos ficam.
pub struct Accent { pub id: &'static str, pub name: &'static str, pub dot: Color32, light: Pal, dark: Pal }
/// Claro: (cheio, topo, texto fraco, som que entra). Escuro: (cheio, topo, texto, texto fraco, som que entra).
const fn accent(id: &'static str, name: &'static str, l: [u32; 4], d: [u32; 5]) -> Accent {
    Accent { id, name, dot: c(l[1]),
        light: Pal { on: c(l[0]), hero_on: c(l[1]), hero_on_fg2: c(l[2]), hero_on_raw: c(l[3]), ..LIGHT },
        dark: Pal { on: c(d[0]), hero_on: c(d[1]), hero_on_fg: c(d[2]), hero_on_fg2: c(d[3]), hero_on_raw: c(d[4]), ..DARK } }
}
pub static ACCENTS: [Accent; 6] = [
    Accent { id: "roxo", name: "Roxo", dot: LIGHT.hero_on, light: LIGHT, dark: DARK },
    accent("azul", "Azul", [0x1E3A8A, 0x1D58DB, 0xE4EDFF, 0xAFCAFB], [0x7FB0FF, 0x14264D, 0xB5D0FF, 0xA9BEE3, 0x5A80C4]),
    accent("verde", "Verde", [0x14532D, 0x0F7536, 0xE0F8E8, 0x84CDA1], [0x6FD897, 0x12331F, 0xA9EBC1, 0xA0CDB0, 0x4A9367]),
    accent("rosa", "Rosa", [0x831843, 0xC02672, 0xFFE6F1, 0xF2AECE], [0xFF8FC0, 0x42142B, 0xFFBAD7, 0xE3AAC4, 0xB85C8A]),
    accent("laranja", "Laranja", [0x7C2D12, 0xB8430F, 0xFFEBE0, 0xF1B799], [0xFFA472, 0x40200F, 0xFFC9A9, 0xE3BBA4, 0xB56E46]),
    accent("grafite", "Grafite", [0x1F2937, 0x374151, 0xE1E6ED, 0x9AA5B5], [0xC5CEDB, 0x262C36, 0xDCE3EC, 0xB7C0CC, 0x78859A]),
];
pub fn accent_of(id: &str) -> usize { ACCENTS.iter().position(|a| a.id == id).unwrap_or(0) }
static NOW: AtomicUsize = AtomicUsize::new(0);
/// Poe na janela a aparencia escolhida. Barato quando nada mudou: roda em todo quadro.
pub fn wear(ctx: &egui::Context, cfg: &crate::config::Config) {
    use egui::ThemePreference as T;
    let t = match cfg.theme.as_str() { "claro" => T::Light, "escuro" => T::Dark, _ => T::System };
    if ctx.options(|o| o.theme_preference) != t { ctx.set_theme(t); }
    if (ctx.zoom_factor() - cfg.zoom).abs() > 0.001 { ctx.set_zoom_factor(cfg.zoom); }
    NOW.store(accent_of(&cfg.accent), Relaxed);
}
pub fn pal(ctx: &egui::Context) -> &'static Pal { let a = &ACCENTS[NOW.load(Relaxed)]; if ctx.theme() == egui::Theme::Dark { &a.dark } else { &a.light } }

pub fn body(size: f32) -> FontId { FontId::new(size, FontFamily::Proportional) }
pub fn strong(size: f32) -> FontId { FontId::new(size, FontFamily::Name("forte".into())) }
pub fn title(size: f32) -> FontId { FontId::new(size, FontFamily::Name("titulo".into())) }

/// Segoe UI Variable do proprio Windows; senao Segoe UI; senao as fontes embutidas do egui.
pub fn install(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    let base = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let dir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| "C:\\Windows".into()).join("Fonts");
    let mut names: [Option<&str>; 3] = [None; 3];
    if let Ok(b) = std::fs::read(dir.join("SegUIVar.ttf")) {
        let blob = FontData::from_owned(b).font; // um so buffer para os tres pesos
        for (i, (n, w, o)) in [("texto", 400.0, 10.5), ("forte", 600.0, 10.5), ("titulo", 640.0, 30.0)].into_iter().enumerate() {
            let mut d = FontData::from_blob(blob.clone(), 0);
            d.tweak.coords = VariationCoords::new([(b"wght", w), (b"opsz", o)]);
            f.font_data.insert(n.into(), Arc::new(d));
            names[i] = Some(n);
        }
    } else {
        for (i, (n, file)) in [("texto", "segoeui.ttf"), ("forte", "seguisb.ttf"), ("titulo", "seguisb.ttf")].into_iter().enumerate() {
            if let Ok(b) = std::fs::read(dir.join(file)) {
                f.font_data.insert(n.into(), Arc::new(FontData::from_owned(b)));
                names[i] = Some(n);
            }
        }
    }
    for (i, fam) in [FontFamily::Proportional, FontFamily::Name("forte".into()), FontFamily::Name("titulo".into())].into_iter().enumerate() {
        let mut v: Vec<String> = names[i].iter().map(|s| s.to_string()).collect();
        v.extend(base.iter().cloned());
        f.families.insert(fam, v);
    }
    ctx.set_fonts(f);
    for (theme, p) in [(egui::Theme::Light, &LIGHT), (egui::Theme::Dark, &DARK)] {
        ctx.style_mut_of(theme, |s| {
            s.animation_time = 0.0;
            s.interaction.selectable_labels = false;
            s.spacing.item_spacing = egui::Vec2::ZERO;
            s.scroll_animation = egui::style::ScrollAnimation::none();
            s.spacing.scroll.dormant_handle_opacity = 0.55;
            s.visuals.text_cursor.blink = false; // piscar seria um quadro novo a cada meio segundo
            s.visuals.panel_fill = p.bg;
            s.visuals.window_fill = p.field;
            s.visuals.override_text_color = Some(p.text);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn lum(c: Color32) -> f32 {
        let f = |v: u8| { let v = v as f32 / 255.0; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    }
    fn contrast(a: Color32, b: Color32) -> f32 { let (a, b) = (lum(a), lum(b)); (a.max(b) + 0.05) / (a.min(b) + 0.05) }
    #[test]
    fn contraste_wcag_aa() {
        for (cor, p) in ACCENTS.iter().flat_map(|a| [(a.id, a.light), (a.id, a.dark)]) {
            for (n, a, b, min) in [
                ("texto", p.text, p.bg, 7.0), ("texto2", p.text2, p.bg, 4.5), ("campo", p.text, p.field, 7.0), ("campo2", p.text2, p.field, 4.5),
                ("hover2", p.text2, p.hover, 4.5), ("hero", p.hero_on_fg, p.hero_on, 4.5), ("hero2", p.hero_on_fg2, p.hero_on, 4.5),
                ("hero off", p.text, p.hero_off, 4.5), ("hero off2", p.text2, p.hero_off, 4.5), ("aviso", p.warn_fg, p.warn_bg, 4.5),
                ("botao", p.warn_bg, p.warn_fg, 4.5), ("borda", p.field_line, p.bg, 3.0), ("borda campo", p.field_line, p.field, 3.0),
                ("chave", p.on, p.bg, 3.0), ("botao da chave", p.on_knob, p.on, 3.0), ("chave off", p.off_knob, p.bg, 3.0), ("foco", p.focus, p.bg, 3.0),
                ("medidor", p.hero_on_raw, p.hero_on, 3.0), ("medidor off", p.off_knob, p.hero_off, 3.0),
            ] {
                let k = contrast(a, b);
                assert!(k >= min, "{cor}, {n} (escuro={}): {k:.2} < {min}", p.dark);
            }
        }
    }
}
