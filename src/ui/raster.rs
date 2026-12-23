//! Desenha as formas do egui em um bitmap, na CPU, e so onde algo mudou desde o quadro anterior.
//! Sem OpenGL: nenhum driver de video no processo, nada de GPU, nada que dispute com o jogo.
//! O resultado foi comparado com capturas do egui_glow: ver `tests` e o relatorio da troca.
use egui::{epaint::{ClippedShape, ImageData, Primitive, Vertex}, Color32, Context, Pos2, Rect, Shape, TextureId, TexturesDelta};
use std::{collections::HashMap, sync::Arc};

/// Retangulo em pixels: x0, y0 inclusos; x1, y1 fora.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Px { pub x0: i32, pub y0: i32, pub x1: i32, pub y1: i32 }
impl Px {
    fn empty(&self) -> bool { self.x0 >= self.x1 || self.y0 >= self.y1 }
    fn and(&self, o: Px) -> Px { Px { x0: self.x0.max(o.x0), y0: self.y0.max(o.y0), x1: self.x1.min(o.x1), y1: self.y1.min(o.y1) } }
    fn or(&self, o: Px) -> Px { Px { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) } }
}

#[derive(Default)]
pub struct Raster {
    pub w: i32,
    pub h: i32,
    /// 0x00RRGGBB, de cima para baixo: o formato que o Windows copia direto para a janela
    pub buf: Vec<u32>,
    /// letras e fotos dos sons
    tex: HashMap<TextureId, Atlas>,
    prev: Vec<ClippedShape>,
    look: (f32, Color32),
}
#[derive(Default)]
struct Atlas { w: usize, h: usize, px: Vec<Color32> }

impl Raster {
    /// Atualiza o bitmap e devolve as areas que mudaram (vazio = nada a mostrar).
    pub fn paint(&mut self, ctx: &Context, shapes: Vec<ClippedShape>, mut tex: TexturesDelta, ppp: f32, bg: Color32, size: [u32; 2]) -> Vec<Px> {
        for (id, d) in std::mem::take(&mut tex.set) { let a = self.tex.entry(id).or_default(); d.into_iter().for_each(|d| a.update(d.image, d.pos)); }
        let (w, h) = (size[0] as i32, size[1] as i32);
        let all = Px { x0: 0, y0: 0, x1: w, y1: h };
        let bands = if (w, h) != (self.w, self.h) || self.look != (ppp, bg) {
            (self.w, self.h, self.look) = (w, h, (ppp, bg));
            self.buf = vec![0; (w * h) as usize];
            vec![all]
        } else { changed(&self.prev, &shapes, ppp, all) };
        self.prev = shapes;
        self.redraw(ctx, &bands);
        for id in std::mem::take(&mut tex.free) { self.tex.remove(&id); }
        tex.clear();
        bands
    }

    /// Troca so o medidor (a unica forma `Vec` com muitas partes) e refaz a area dele, sem passar pelo egui.
    /// None = nao ha medidor no ultimo quadro.
    pub fn meter(&mut self, ctx: &Context, shape: Shape) -> Option<Px> {
        let i = self.prev.iter().position(|s| matches!(&s.shape, Shape::Vec(v) if v.len() >= super::state::COLS))?;
        let all = Px { x0: 0, y0: 0, x1: self.w, y1: self.h };
        let before = bounds(&self.prev[i], self.look.0);
        self.prev[i].shape = shape;
        let b = before.or(bounds(&self.prev[i], self.look.0)).and(all);
        if b.empty() { return None; }
        self.redraw(ctx, &[b]);
        Some(b)
    }

    fn redraw(&mut self, ctx: &Context, bands: &[Px]) {
        let (w, (ppp, bg)) = (self.w, self.look);
        for b in bands {
            for y in b.y0..b.y1 { self.buf[(y * w + b.x0) as usize..(y * w + b.x1) as usize].fill(pack(bg)); }
            let here = self.prev.iter().filter(|s| !bounds(s, ppp).and(*b).empty()).cloned().collect();
            for p in ctx.tessellate(here, ppp) {
                let Primitive::Mesh(m) = &p.primitive else { continue };
                let Some(tex) = self.tex.get(&m.texture_id) else { continue };
                let c = p.clip_rect;
                let r = |v: f32| (v * ppp).round() as i32; // mesmo arredondamento do scissor do egui_glow
                let clip = Px { x0: r(c.min.x), y0: r(c.min.y), x1: r(c.max.x), y1: r(c.max.y) }.and(*b);
                if clip.empty() { continue; }
                for t in m.indices.chunks_exact(3) {
                    triangle(&mut self.buf, w, clip, tex, ppp, [&m.vertices[t[0] as usize], &m.vertices[t[1] as usize], &m.vertices[t[2] as usize]]);
                }
            }
        }
    }
}

impl Atlas {
    fn update(&mut self, image: ImageData, pos: Option<[usize; 2]>) {
        let ImageData::Color(img) = image;
        let [iw, ih] = img.resolution();
        match pos {
            None => { (self.w, self.h) = (iw, ih); self.px = img.pixels().to_vec(); }
            Some([x, y]) => for r in 0..ih {
                let to = (y + r) * self.w + x;
                self.px[to..to + iw].copy_from_slice(&img.pixels()[r * iw..(r + 1) * iw]);
            },
        }
    }
    fn at(&self, x: i32, y: i32) -> Color32 { self.px[y.clamp(0, self.h as i32 - 1) as usize * self.w + x.clamp(0, self.w as i32 - 1) as usize] }
}

fn pack(c: Color32) -> u32 { (c.r() as u32) << 16 | (c.g() as u32) << 8 | c.b() as u32 }

/// Comparar textos inteiros custaria mais que desenhar; o egui guarda os layouts, entao basta ver se e o mesmo.
fn same(a: &ClippedShape, b: &ClippedShape) -> bool {
    if a.clip_rect != b.clip_rect || a.transform_after_tessellation != b.transform_after_tessellation { return false; }
    match (&a.shape, &b.shape) {
        (Shape::Text(a), Shape::Text(b)) => Arc::ptr_eq(&a.galley, &b.galley) && a.pos == b.pos && a.underline == b.underline && a.fallback_color == b.fallback_color
            && a.override_text_color == b.override_text_color && a.opacity_factor == b.opacity_factor && a.angle == b.angle,
        (a, b) => a == b,
    }
}
/// Area de uma forma em pixels, com folga para a suavizacao das bordas.
fn bounds(s: &ClippedShape, ppp: f32) -> Px {
    let r = if s.transform_after_tessellation == egui::emath::TSTransform::IDENTITY { s.shape.visual_bounding_rect() } else { Rect::EVERYTHING }.intersect(s.clip_rect);
    if !(r.width() >= 0.0 && r.height() >= 0.0) { return Px { x0: 0, y0: 0, x1: 0, y1: 0 }; }
    Px { x0: (r.min.x * ppp - 2.0).floor() as i32, y0: (r.min.y * ppp - 2.0).floor() as i32, x1: (r.max.x * ppp + 2.0).ceil() as i32, y1: (r.max.y * ppp + 2.0).ceil() as i32 }
}
/// Faixas que precisam ser refeitas entre dois quadros. Vizinhas viram uma so.
fn changed(old: &[ClippedShape], new: &[ClippedShape], ppp: f32, all: Px) -> Vec<Px> {
    let head = old.iter().zip(new).take_while(|(a, b)| same(a, b)).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev()).take_while(|(a, b)| same(a, b)).count();
    let (old, new) = (&old[head..old.len() - tail], &new[head..new.len() - tail]);
    let mut v: Vec<Px> = Vec::new();
    let mut add = |s: &ClippedShape| {
        let mut r = bounds(s, ppp).and(all);
        if r.empty() { return; }
        // junta com tudo que encosta (em linhas): as faixas ficam sem sobreposicao
        while let Some(i) = v.iter().position(|b| b.y0 <= r.y1 + 8 && r.y0 <= b.y1 + 8) { r = r.or(v.swap_remove(i)); }
        v.push(r);
    };
    if old.len() == new.len() {
        for (a, b) in old.iter().zip(new) { if !same(a, b) { add(a); add(b); } }
    } else { old.iter().chain(new).for_each(&mut add); }
    v
}

/// Posicoes em 1/256 de pixel, como a GPU: triangulos vizinhos nunca pintam o mesmo pixel duas vezes nem deixam fresta.
const SUB: f32 = 256.0;

/// Trecho de `lo..=hi` em que k + s*x >= 0 para as tres arestas (k, s).
#[inline]
fn reach(e: [(i64, i64); 3], lo: i32, hi: i32, small: bool) -> (i32, i32) {
    if small {
        // poucos pixels: testar um a um sai mais barato que dividir
        let inside = |x: i32| e.iter().all(|(k, s)| k + s * x as i64 >= 0);
        let Some(l) = (lo..=hi).find(|x| inside(*x)) else { return (1, 0) };
        return (l, (l..=hi).rev().find(|x| inside(*x)).unwrap_or(l));
    }
    let (mut l, mut r) = (lo as i64, hi as i64);
    for (k, s) in e {
        if s < 0 { r = r.min(k.div_euclid(-s)); }
        else if s > 0 { l = l.max(-k.div_euclid(s)); }
        else if k < 0 { return (1, 0); }
    }
    (l as i32, r as i32)
}

fn triangle(buf: &mut [u32], stride: i32, clip: Px, atlas: &Atlas, ppp: f32, v: [&Vertex; 3]) {
    let fix = |p: Pos2| ((p.x * ppp * SUB).round() as i32, (p.y * ppp * SUB).round() as i32);
    let (mut a, mut b, c) = (v[0], v[1], v[2]);
    let (mut pa, mut pb, pc) = (fix(a.pos), fix(b.pos), fix(c.pos));
    // linhas e colunas cujo centro cai na caixa do triangulo; a maioria (cantos, bordas) nao tem nenhuma
    let lo = |x: i32, y: i32, z: i32, c: i32| ((x.min(y).min(z) + 127) >> 8).max(c);
    let hi = |x: i32, y: i32, z: i32, c: i32| ((x.max(y).max(z) - 128) >> 8).min(c - 1);
    let (y0, y1) = (lo(pa.1, pb.1, pc.1, clip.y0), hi(pa.1, pb.1, pc.1, clip.y1));
    if y0 > y1 { return; }
    let (x0, x1) = (lo(pa.0, pb.0, pc.0, clip.x0), hi(pa.0, pb.0, pc.0, clip.x1));
    if x0 > x1 { return; }
    let cross = |p: (i32, i32), q: (i32, i32), r: (i32, i32)| (q.0 - p.0) as i64 * (r.1 - p.1) as i64 - (q.1 - p.1) as i64 * (r.0 - p.0) as i64;
    let mut area = cross(pa, pb, pc);
    if area == 0 { return; }
    if area < 0 { std::mem::swap(&mut a, &mut b); std::mem::swap(&mut pa, &mut pb); area = -area; }

    // aresta p->q no centro do pixel (x, y): k + sx*x + sy*y >= 0 dentro; a regra "topo-esquerda" decide os empates
    let edge = |p: (i32, i32), q: (i32, i32)| {
        let (dx, dy) = ((q.0 - p.0) as i64, (q.1 - p.1) as i64);
        let own = dy < 0 || (dy == 0 && dx > 0);
        (dx * (128 - p.1) as i64 - dy * (128 - p.0) as i64 - !own as i64, -dy * 256, dx * 256)
    };
    let edges = [edge(pa, pb), edge(pb, pc), edge(pc, pa)];
    // primeiro e ultimo pixel de uma linha dentro das tres arestas; vazio se o primeiro passa do ultimo
    let small = x1 - x0 < 8;
    let span = |y: i32| reach(edges.map(|(k, sx, sy)| (k + sy * y as i64, sx)), x0, x1, small);
    let row = |y: i32, l: i32, r: i32| (y * stride + l) as usize..=(y * stride + r) as usize;

    let plain = a.uv == b.uv && b.uv == c.uv;
    let flat = a.color == b.color && b.color == c.color;
    let (tw, th) = (atlas.w as f32, atlas.h as f32);
    if plain && flat {
        let s = mul(a.color, atlas.at((a.uv.x * tw) as i32, (a.uv.y * th) as i32));
        let full = s[3] == 255 * 255;
        if y1 - y0 > 2 * (x1 - x0) {
            for x in x0..=x1 {
                let (t, b) = reach(edges.map(|(k, sx, sy)| (k + sx * x as i64, sy)), y0, y1, false);
                if t > b { continue; }
                let px = buf[(t * stride + x) as usize..=(b * stride + x) as usize].iter_mut().step_by(stride as usize);
                if full { for d in px { *d = pack(a.color); } } else { for d in px { *d = over(*d, s); } }
            }
            return;
        }
        for y in y0..=y1 {
            let (l, r) = span(y);
            if l > r { continue; }
            let row = &mut buf[row(y, l, r)];
            if full { row.fill(pack(a.color)); } else { for d in row { *d = over(*d, s); } }
        }
        return;
    }

    // plano de um valor linear: valor no centro do pixel (ox, oy) e quanto muda por pixel em x e em y
    let inv = 256.0 / area as f32;
    let (ox, oy) = (pa.0 >> 8, pa.1 >> 8);
    let (px, py) = (0.5 - (pa.0 & 255) as f32 / 256.0, 0.5 - (pa.1 & 255) as f32 / 256.0);
    let (bx, by, cx, cy) = ((pb.0 - pa.0) as f32, (pb.1 - pa.1) as f32, (pc.0 - pa.0) as f32, (pc.1 - pa.1) as f32);
    let plane = |fa: f32, fb: f32, fc: f32| {
        let (d1, d2) = (fb - fa, fc - fa);
        let (gx, gy) = ((d1 * cy - d2 * by) * inv, (d2 * bx - d1 * cx) * inv);
        (fa + gx * px + gy * py, gx, gy)
    };
    let at = |p: (f32, f32, f32), x: i32, y: i32| p.0 + p.1 * (x - ox) as f32 + p.2 * (y - oy) as f32;
    let one = a.color.to_array().map(|v| v as f32);
    let cols: [(f32, f32, f32); 4] = if flat { one.map(|v| (v, 0.0, 0.0)) } else {
        let (ca, cb, cc) = (a.color.to_array(), b.color.to_array(), c.color.to_array());
        std::array::from_fn(|i| plane(ca[i] as f32, cb[i] as f32, cc[i] as f32))
    };
    if plain && y1 - y0 > 2 * (x1 - x0) {
        // lateral de uma barra: alta e estreita. Por colunas, cada pixel e visitado uma vez so
        for x in x0..=x1 {
            let (t, b) = reach(edges.map(|(k, sx, sy)| (k + sx * x as i64, sy)), y0, y1, false);
            if t > b { continue; }
            let mut col = cols.map(|p| at(p, x, t));
            let from = (t * stride + x) as usize;
            let px = buf[from..=(b * stride + x) as usize].iter_mut().step_by(stride as usize);
            if cols.iter().all(|p| (p.2 * (b - t) as f32).abs() < 0.02) {
                let s = col.map(|v| (v.clamp(0.0, 255.0) * 255.0 + 0.5) as u32);
                if s[3] > 0 { for d in px { *d = over(*d, s); } }
            } else {
                for d in px {
                    *d = overf(*d, col, [255.0; 4]);
                    for i in 0..4 { col[i] += cols[i].2; }
                }
            }
        }
        return;
    }
    if plain {
        // borda suavizada: a cor muda de um lado ao outro
        for y in y0..=y1 {
            let (l, r) = span(y);
            if l > r { continue; }
            let mut col = cols.map(|p| at(p, l, y));
            for d in &mut buf[row(y, l, r)] {
                *d = overf(*d, col, [255.0; 4]);
                for i in 0..4 { col[i] += cols[i].1; }
            }
        }
        return;
    }
    let (us, vs) = (plane(a.uv.x * tw, b.uv.x * tw, c.uv.x * tw), plane(a.uv.y * th, b.uv.y * th, c.uv.y * th));
    // letras alinhadas ao pixel: cada pixel cai no centro de um ponto do atlas, sem interpolar
    let mid = |v: f32| (v - v.floor() - 0.5).abs() < 0.05;
    let aligned = flat && (us.1 - 1.0).abs() < 1e-3 && us.2.abs() < 1e-3 && vs.1.abs() < 1e-3 && (vs.2 - 1.0).abs() < 1e-3 && mid(us.0) && mid(vs.0);
    for y in y0..=y1 {
        let (l, r) = span(y);
        if l > r { continue; }
        let row = &mut buf[row(y, l, r)];
        let (tu, tv) = (at(us, l, y), at(vs, l, y));
        if aligned {
            let (tx, ty) = (tu.floor() as i32, tv.floor() as i32);
            for (i, d) in row.iter_mut().enumerate() {
                let t = atlas.at(tx + i as i32, ty);
                if t.a() != 0 { *d = over(*d, mul(a.color, t)); }
            }
            continue;
        }
        let mut col = cols.map(|p| at(p, l, y));
        for (i, d) in row.iter_mut().enumerate() {
            *d = overf(*d, col, atlas.linear(tu + us.1 * i as f32 - 0.5, tv + vs.1 * i as f32 - 0.5));
            for i in 0..4 { col[i] += cols[i].1; }
        }
    }
}

impl Atlas {
    fn linear(&self, u: f32, v: f32) -> [f32; 4] {
        let (x, y) = (u.floor(), v.floor());
        let (fx, fy) = (u - x, v - y);
        let g = |dx, dy| self.at(x as i32 + dx, y as i32 + dy).to_array().map(|v| v as f32);
        let (a, b, c, d) = (g(0, 0), g(1, 0), g(0, 1), g(1, 1));
        std::array::from_fn(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
    }
}
/// cor * textura, em 0..=65025
fn mul(c: Color32, t: Color32) -> [u32; 4] { let (c, t) = (c.to_array(), t.to_array()); std::array::from_fn(|i| c[i] as u32 * t[i] as u32) }
/// Mistura com alfa pre-multiplicado, no mesmo espaco de cor que o egui usa na GPU.
fn over(d: u32, s: [u32; 4]) -> u32 {
    let k = 65025 - s[3];
    let f = |shift: u32, s: u32| (((d >> shift & 255) * k + s * 255 + 32512) / 65025).min(255) << shift;
    f(16, s[0]) | f(8, s[1]) | f(0, s[2])
}
fn overf(d: u32, c: [f32; 4], t: [f32; 4]) -> u32 {
    let k = 1.0 - (c[3] * t[3] * (1.0 / 65025.0)).clamp(0.0, 1.0);
    let f = |shift: u32, i: usize| (((d >> shift & 255) as f32 * k + c[i] * t[i] * (1.0 / 255.0) + 0.5).clamp(0.0, 255.0) as u32) << shift;
    f(16, 0) | f(8, 1) | f(0, 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2, Align2, CornerRadius, FontId, RawInput, Stroke};

    fn frame(ctx: &Context, r: &mut Raster, ppp: f32, draw: impl Fn(&egui::Painter)) -> Vec<Px> {
        let size = [(200.0 * ppp) as u32, (120.0 * ppp) as u32];
        let mut input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(200.0, 120.0))), max_texture_side: Some(2048), ..Default::default() };
        input.viewports.entry(input.viewport_id).or_default().native_pixels_per_point = Some(ppp);
        let out = ctx.run_ui(input, |ui| draw(ui.painter()));
        r.paint(ctx, out.shapes, out.textures_delta, ppp, Color32::from_rgb(20, 24, 26), size)
    }
    fn scene(p: &egui::Painter, k: f32) {
        p.rect_filled(Rect::from_min_size(pos2(3.0, 4.0), vec2(150.0, 60.0)), CornerRadius::same(9), Color32::from_rgb(255, 209, 26));
        p.text(pos2(12.0, 8.0), Align2::LEFT_TOP, "Voz limpa", FontId::proportional(22.0), Color32::BLACK);
        for i in 0..20 { p.rect_filled(Rect::from_center_size(pos2(14.0 + i as f32 * 6.3, 90.0), vec2(3.0, 4.0 + (i as f32 * k).sin().abs() * 30.0)), 1.5, Color32::WHITE); }
        p.circle_filled(pos2(170.0, 30.0), 11.0, Color32::from_rgb(200, 60, 30));
        p.circle_filled(pos2(170.0, 60.0), 4.3, Color32::from_rgba_unmultiplied(20, 160, 230, 120));
        p.rect_stroke(Rect::from_min_size(pos2(150.0, 80.0), vec2(40.0, 30.0)), 8.0, Stroke::new(1.0, Color32::GRAY), egui::StrokeKind::Inside);
    }

    /// O bitmap refeito aos pedacos tem que ser identico ao desenhado do zero.
    #[test]
    fn parcial_igual_ao_inteiro() {
        for ppp in [1.0, 1.25, 1.5, 2.0] {
            let ctx = Context::default();
            let mut r = Raster::default();
            frame(&ctx, &mut r, ppp, |p| scene(p, 0.0));
            for i in 1..30 {
                let k = i as f32 * 0.37;
                let extra = i % 3 == 0;
                let draw = |p: &egui::Painter| { scene(p, k); if extra {
                    let lista = Rect::from_min_size(pos2(60.0, 30.0), vec2(80.0, 40.0));
                    p.add(egui::Shadow { offset: [0, 5], blur: 18, spread: 0, color: Color32::from_black_alpha(110) }.as_shape(lista, 10.0));
                    p.rect_filled(lista, 10.0, Color32::DARK_GRAY);
                    p.text(pos2(90.0, 40.0), Align2::LEFT_TOP, format!("{i}%"), FontId::proportional(13.0), Color32::RED); } };
                let bands = frame(&ctx, &mut r, ppp, draw);
                assert!(!bands.is_empty());
                let part = r.buf.clone();
                r.look.0 = 0.0; // forca tudo de novo
                frame(&ctx, &mut r, ppp, draw);
                assert!(part == r.buf, "quadro {i}, escala {ppp}");
                assert!(frame(&ctx, &mut r, ppp, draw).is_empty(), "nada mudou, nada a desenhar");
            }
        }
    }
    /// Dois triangulos com borda comum: cada pixel pintado exatamente uma vez.
    #[test]
    fn sem_fresta_nem_pixel_dobrado() {
        let atlas = Atlas { w: 1, h: 1, px: vec![Color32::WHITE] };
        let v = |x: f32, y: f32| Vertex { pos: pos2(x, y), uv: Pos2::ZERO, color: Color32::from_rgba_premultiplied(50, 50, 50, 50) };
        for k in 0..200 {
            let o = k as f32 * 0.137;
            let q = [v(3.0 + o * 0.1, 2.0), v(40.0, 5.5 + o * 0.3), v(1.0, 41.0 - o * 0.2), v(44.7 - o * 0.3, 39.0)];
            let clip = Px { x0: 0, y0: 0, x1: 48, y1: 48 };
            let mut b = vec![0u32; 48 * 48];
            triangle(&mut b, 48, clip, &atlas, 1.0, [&q[0], &q[1], &q[2]]);
            triangle(&mut b, 48, clip, &atlas, 1.0, [&q[1], &q[3], &q[2]]);
            assert!(b.iter().all(|p| *p == 0 || *p == 0x323232), "{k}");
            for row in b.chunks(48) { // convexo: sem buraco dentro da linha
                let n = row.iter().filter(|p| **p != 0).count();
                if n > 0 { let (i, j) = (row.iter().position(|p| *p != 0).unwrap(), row.iter().rposition(|p| *p != 0).unwrap()); assert_eq!(j - i + 1, n, "{k}"); }
            }
        }
    }
}
#[cfg(test)]
mod custo {
    use super::*;
    /// Quanto custa um quadro do medidor. `cargo test --profile fast custo -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn custo_do_medidor() {
        use egui::{pos2, vec2, RawInput};
        let ctx = Context::default();
        let mut r = Raster::default();
        let (mut tess, mut tri, mut n) = (0u128, 0u128, 0);
        for i in 0..400 {
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 188.0))), max_texture_side: Some(2048), ..Default::default() };
            let out = ctx.run_ui(input, |ui| {
                let p = ui.painter();
                p.rect_filled(ui.max_rect(), 0.0, Color32::GOLD);
                for k in 0..59 {
                    let x = 24.0 + k as f32 * 6.0169 + 1.5;
                    let bar = |v: f32| Rect::from_center_size(pos2(x, 116.0), vec2(3.0, (v * 64.0).max(3.0)));
                    p.rect_filled(bar(((k + i) as f32 * 0.7).sin().abs()), 1.5, Color32::BROWN);
                    p.rect_filled(bar(((k + i) as f32 * 0.7).sin().abs() * 0.7), 1.5, Color32::BLACK);
                }
            });
            let t = std::time::Instant::now();
            let m = ctx.tessellate(out.shapes.clone(), 1.0);
            tess += t.elapsed().as_nanos();
            n = m.iter().map(|m| if let Primitive::Mesh(m) = &m.primitive { m.indices.len() / 3 } else { 0 }).sum();
            let t = std::time::Instant::now();
            r.paint(&ctx, out.shapes, out.textures_delta, 1.0, Color32::BLACK, [400, 188]);
            tri += t.elapsed().as_nanos();
        }
        println!("formas em triangulos {} us, quadro inteiro {} us, {n} triangulos", tess / 400_000, tri / 400_000);
    }
}
