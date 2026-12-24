//! Timbre da voz: presets e tres controles. Entra depois do filtro de ruido, para nao aumentar o ruido, e antes dos
//! efeitos. Sem atraso. No "Natural", sem ajustes, a voz passa intacta, bit a bit. Nao aloca.
//!
//! Todo timbre sai com o mesmo volume: comparando, o mais alto sempre parece melhor.
use super::denoise::{level_db, Level};
use crate::HOP;
use std::f32::consts::TAU;

/// Ajuste maximo de cada controle, em dB.
pub const RANGE: f32 = 12.;
/// `eq`: grave, clareza e brilho (dB). `dense` (0..1): aproxima as silabas fracas das fortes. `soft` (0..1): segura o "s".
pub struct Preset { pub id: &'static str, pub name: &'static str, pub desc: &'static str, pub eq: [f32; 3], dense: f32, soft: f32, /** mede a voz e completa o que falta de clareza e brilho */ open: bool }
/// O indice 0 e "nada".
pub const PRESETS: [Preset; 5] = [
    Preset { id: "natural", name: "Natural", desc: "Sua voz como ela é", eq: [0., 0., 0.], dense: 0., soft: 0., open: false },
    Preset { id: "clara", name: "Clara", desc: "Abre a voz abafada do seu microfone", eq: [-5., 9., 7.], dense: 0.4, soft: 0.6, open: true },
    Preset { id: "encorpada", name: "Encorpada", desc: "Para microfone fino, de lata", eq: [11., 1., -2.], dense: 0.4, soft: 0., open: false },
    Preset { id: "locutor", name: "Locutor", desc: "Grave, brilho e volume constante", eq: [9., 6., 8.], dense: 1., soft: 0.8, open: false },
    Preset { id: "suave", name: "Suave", desc: "Para microfone estridente", eq: [3., -7., -10.], dense: 0.3, soft: 1., open: false },
];
pub fn index_of(id: &str) -> u32 { PRESETS.iter().position(|p| p.id.eq_ignore_ascii_case(id)).unwrap_or(0) as u32 }

#[derive(Clone, Copy)]
enum Kind { Band, High, LowShelf, Peak, HighShelf }
/// Filtro de 2a ordem (RBJ). Os coeficientes mudam sem perder o estado.
#[derive(Clone, Copy, Default)]
struct Biquad { b: [f32; 3], a: [f32; 2], z: [f32; 2] }
impl Biquad {
    fn set(&mut self, k: Kind, hz: f32, q: f32, db: f32) {
        let (s, c) = (TAU * hz / 48_000.).sin_cos();
        let (al, g) = (s / (2. * q), 10f32.powf(db / 40.));
        let r = 2. * g.sqrt() * al;
        let (b, a) = match k {
            Kind::Band => ([al, 0., -al], [1. + al, -2. * c, 1. - al]),
            Kind::High => ([(1. + c) / 2., -(1. + c), (1. + c) / 2.], [1. + al, -2. * c, 1. - al]),
            Kind::Peak => ([1. + al * g, -2. * c, 1. - al * g], [1. + al / g, -2. * c, 1. - al / g]),
            Kind::LowShelf => ([g * (g + 1. - (g - 1.) * c + r), 2. * g * (g - 1. - (g + 1.) * c), g * (g + 1. - (g - 1.) * c - r)], [g + 1. + (g - 1.) * c + r, -2. * (g - 1. + (g + 1.) * c), g + 1. + (g - 1.) * c - r]),
            Kind::HighShelf => ([g * (g + 1. + (g - 1.) * c + r), -2. * g * (g - 1. + (g + 1.) * c), g * (g + 1. + (g - 1.) * c - r)], [g + 1. - (g - 1.) * c + r, 2. * (g - 1. - (g + 1.) * c), g + 1. - (g - 1.) * c - r]),
        };
        self.b = b.map(|v| v / a[0]);
        self.a = [a[1] / a[0], a[2] / a[0]];
    }
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
    /// Ganho em `hz`, em dB.
    fn at(&self, hz: f32) -> f32 {
        let w = TAU * hz / 48_000.;
        let m = |v: [f32; 3]| { let (re, im) = (v[0] + v[1] * w.cos() + v[2] * (2. * w).cos(), v[1] * w.sin() + v[2] * (2. * w).sin()); re * re + im * im };
        10. * (m(self.b) / m([1., self.a[0], self.a[1]])).log10()
    }
}
type Bank = [Biquad; 5];
fn tune(b: &mut Bank, [low, clear, air]: [f32; 3]) {
    b[0].set(Kind::High, 75., 0.7, 0.); // ronco e batida na mesa, que o grave levantaria
    b[1].set(Kind::LowShelf, 230., 0.7, low);
    b[2].set(Kind::Peak, 330., 0.8, -0.35 * clear); // o abafado
    b[3].set(Kind::Peak, 3000., 0.7, clear);
    b[4].set(Kind::HighShelf, 7000., 0.7, air);
}
/// O que um ajuste faz em cada frequencia, em dB. Para o desenho na janela.
pub fn curve<const N: usize>(eq: [f32; 3], hz: [f32; N]) -> [f32; N] {
    let mut b = Bank::default();
    tune(&mut b, eq);
    hz.map(|f| b[1..].iter().map(|b| b.at(f)).sum())
}
/// Espectro medio da fala em tercos de oitava (Byrne, 1994), ja com o peso do ouvido (BS.1770).
const SPEECH: [(f32, f32); 20] = [(125., 57.), (160., 56.5), (200., 60.), (250., 60.3), (315., 59.), (400., 62.1), (500., 62.1), (630., 60.6), (800., 57.1), (1000., 54.4), (1250., 54.5), (1600., 54.5), (2000., 51.9), (2500., 51.7), (3150., 50.6), (4000., 49.5), (5000., 48.5), (6300., 48.3), (8000., 47.7), (10000., 47.4)];
/// Quanto `b` aumenta o volume da fala, em dB.
fn louder(b: &Bank) -> f32 {
    let (mut x, mut y) = (0., 0.);
    for (f, l) in SPEECH { x += 10f32.powf(l / 10.); y += 10f32.powf((l + b.iter().map(|b| b.at(f)).sum::<f32>()) / 10.); }
    10. * (y / x).log10()
}

/// Faixas para saber se a voz esta abafada: corpo, clareza e brilho.
const BANDS: [(f32, f32); 3] = [(500., 0.9), (3200., 1.), (9000., 1.2)];
/// Quanto falta de clareza e brilho na voz, em dB, contra uma fala comum. Aprende so enquanto ha fala.
struct Open { f: [[Biquad; 2]; 3], heard: [f32; 3], typical: [f32; 3], n: u32 }
impl Open {
    fn new() -> Self {
        let f = BANDS.map(|(hz, q)| { let mut b = Biquad::default(); b.set(Kind::Band, hz, q, 0.); [b; 2] });
        let mut ear = Biquad::default(); // `SPEECH` ja tem este peso: tira
        ear.set(Kind::HighShelf, 1682., 0.71, 4.);
        let typical = f.map(|b| 10. * SPEECH.iter().map(|(hz, l)| 10f32.powf((l - ear.at(*hz) + 2. * b[0].at(*hz)) / 10.)).sum::<f32>().log10());
        Self { f, heard: [0.; 3], typical, n: 0 }
    }
    fn feed(&mut self, x: &[f32; HOP], talking: bool) {
        let mut e = [0f32; 3];
        for v in x { for (b, e) in self.f.iter_mut().zip(&mut e) { let y = b[0].run(*v); let y = b[1].run(y); *e += y * y; } }
        if !talking { return; }
        self.n = (self.n + 1).min(400); // media de tudo ate 4 s de fala, depois anda devagar
        for (h, e) in self.heard.iter_mut().zip(e) { *h += (e - *h) / self.n as f32; }
    }
    /// (clareza, brilho) que faltam. Nada antes de meio segundo de fala.
    fn missing(&self) -> [f32; 2] {
        if self.n < 50 { return [0.; 2]; }
        let db = |i: usize| 10. * self.heard[i].max(1e-12).log10() - self.typical[i];
        [db(0) - db(1), db(0) - db(2)]
    }
}

pub struct Timbre {
    open: Open,
    /// Extras em uso: clareza, brilho (dB) e agudos recriados (0..1).
    extra: [f32; 3],
    /// Recria os agudos que o microfone cortou, a partir da faixa logo abaixo.
    air: [Biquad; 4],
    bank: Bank,
    /// Valores em uso, a caminho dos pedidos: [grave, clareza, brilho, dense, soft].
    now: [f32; 5],
    /// Quanto da voz passa por aqui (0 = original intacto).
    mix: f32,
    /// Ganho que devolve o volume original.
    even: f32,
    level: Level,
    env: f32,
    gain: f32,
    /// Volume da fala, como o ouvido mede, antes e depois do timbre: corrige o que `even` nao preve em cada voz.
    ear: [[Biquad; 2]; 2],
    heard: [f32; 2],
    hiss: Biquad,
    peak: [f32; 2],
}
impl Timbre {
    pub fn new() -> Self {
        let mut hiss = Biquad::default();
        hiss.set(Kind::High, 5500., 0.7, 0.);
        let mut ear = [Biquad::default(); 2];
        ear[0].set(Kind::HighShelf, 1682., 0.71, 4.);
        ear[1].set(Kind::High, 38., 0.5, 0.);
        let mut air = [Biquad::default(); 4];
        air[0].set(Kind::High, 3000., 0.7, 0.);
        air[1].set(Kind::Band, 4300., 1., 0.);
        for b in &mut air[2..] { b.set(Kind::High, 7000., 0.7, 0.); }
        Self { open: Open::new(), extra: [0.; 3], air, bank: Bank::default(), ear: [ear; 2], heard: [0.; 2], now: [0.; 5], mix: 0., even: 1., level: Level::new(), env: -100., gain: 1., hiss, peak: [0.; 2] }
    }
    pub fn process(&mut self, f: &mut [f32; HOP], preset: u32, eq: [f32; 3]) {
        let p = &PRESETS[(preset as usize).min(PRESETS.len() - 1)];
        let e = eq.map(|v| if v.is_finite() { v.clamp(-RANGE, RANGE) } else { 0. });
        let want = [e[0], e[1], e[2], p.dense, p.soft];
        let on = want != [0.; 5];
        let l = self.level.feed(level_db(f));
        // Escuta sempre, para o Clara ja entrar sabendo.
        self.open.feed(f, l > Level::UNKNOWN + 1. && level_db(f) > l - 15.);
        if !on && self.mix == 0. { return; }
        let miss = self.open.missing();
        let extra = if p.open { [(0.8 * miss[0]).clamp(0., 7.), (0.6 * miss[1]).clamp(0., 7.), ((miss[1] - 8.) / 10.).clamp(0., 1.)] } else { [0.; 3] };
        if self.mix == 0. { // entrando: ja comeca no ajuste certo
            for b in &mut self.bank { b.z = [0.; 2]; }
            for b in self.ear.iter_mut().flatten() { b.z = [0.; 2]; }
            self.heard = [0.; 2];
            (self.hiss.z, self.peak, self.gain, self.env) = ([0.; 2], [0.; 2], 1., -100.);
            self.now = want;
            self.extra = extra;
            for b in &mut self.air { b.z = [0.; 2]; }
            self.tune();
        } else if on && (self.now != want || self.extra != extra) { // caminho de ~50 ms, sem degrau
            for (n, w) in self.now.iter_mut().zip(want) { *n += (w - *n) * 0.3; if (*n - w).abs() < 0.01 { *n = w; } }
            for (n, w) in self.extra.iter_mut().zip(extra) { *n += (w - *n) * 0.1; if (*n - w).abs() < 0.02 { *n = w; } }
            self.tune();
        }
        let e = level_db(f);
        self.env = if e > self.env { e } else { self.env + (e - self.env) * 0.15 };
        // Perto da voz normal, puxa para o meio; o que ja e quase pausa nao sobe.
        let pull = (-0.55 * self.now[3] * (self.env - l + 3.)).clamp(-8., 7. * ((self.env - l + 32.) / 10.).clamp(0., 1.));
        let trim = if self.heard[1] > 0. { (self.heard[0] / self.heard[1]).sqrt().clamp(0.6, 1.7) } else { 1. };
        let talking = l > Level::UNKNOWN + 1. && self.env > l - 15.;
        let goal = self.even * trim * if l > Level::UNKNOWN + 1. { 10f32.powf(pull / 20.) } else { 1. };
        let (step, to) = (1. / 480., if on { 1. } else { 0. });
        let mut sum = [0f32; 2];
        for v in f.iter_mut() {
            let x = *v;
            let mut y = x;
            for b in &mut self.bank { y = b.run(y); }
            let a = self.air[0].run(y);
            let a = self.air[1].run(a).abs(); // dobra a frequencia, no mesmo volume relativo
            let a = self.air[2].run(a);
            y += self.air[3].run(a) * 1.5 * self.extra[2];
            let s = self.hiss.run(y);
            for (p, v) in self.peak.iter_mut().zip([s, y]) { let v = v.abs(); *p += (v - *p) * if v > *p { 0.05 } else { 0.0008 }; }
            let r = self.peak[0] / (self.peak[1] + 1e-6);
            if r > 0.3 { y -= s * self.now[4] * (1. - 0.3 / r); }
            self.gain += (goal - self.gain) * (1. / 480.);
            self.mix += (to - self.mix).clamp(-step, step);
            *v = x + (y * self.gain - x) * self.mix;
            for ((e, s), v) in self.ear.iter_mut().zip(&mut sum).zip([x, y * self.gain / trim]) { let v = e[0].run(v); let v = e[1].run(v); *s += v * v; }
        }
        // Media de ~1,5 s de fala; o comeco vale mais, para acertar logo.
        if talking { for (h, s) in self.heard.iter_mut().zip(sum) { *h += (s - *h) * 0.0067; } }
    }
    fn tune(&mut self) {
        tune(&mut self.bank, [self.now[0], self.now[1] + self.extra[0], self.now[2] + self.extra[1]]);
        self.even = 10f32.powf(-louder(&self.bank) / 20.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::mix::aloc;
    struct Rng(u32);
    impl Rng { fn next(&mut self) -> f32 { self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223); (self.0 >> 8) as f32 / (1 << 23) as f32 - 1. } }
    fn run(x: &[f32], mut set: impl FnMut(usize) -> (u32, [f32; 3])) -> Vec<f32> {
        let mut t = Timbre::new();
        x.chunks_exact(HOP).enumerate().flat_map(|(k, c)| { let mut b: [f32; HOP] = c.try_into().unwrap(); let (p, e) = set(k); t.process(&mut b, p, e); b }).collect()
    }
    fn preset(i: usize) -> (u32, [f32; 3]) { (i as u32, PRESETS[i].eq) }
    /// Vogal em silabas, com um pouco de sopro.
    fn voz(n: usize) -> Vec<f32> {
        let mut r = Rng(3);
        (0..n).map(|i| { let t = i as f32 / 48_000.; let env = (t * 11.).sin().max(0.); ((1..30).map(|h| (t * 140. * h as f32 * TAU).sin() / h as f32).sum::<f32>() * 0.12 + r.next() * 0.01) * env }).collect()
    }
    /// Volume como o ouvido mede (BS.1770), so dos trechos com voz.
    fn loud(x: &[f32]) -> f32 {
        let (mut a, mut b) = (Biquad::default(), Biquad::default());
        a.set(Kind::HighShelf, 1682., 0.71, 4.);
        b.set(Kind::High, 38., 0.5, 0.);
        let y: Vec<f32> = x.iter().map(|v| b.run(a.run(*v))).collect();
        let l: Vec<f32> = y.chunks_exact(19_200).map(level_db).collect();
        let top = l.iter().fold(-100f32, |m, v| m.max(*v));
        let v: Vec<f32> = l.into_iter().filter(|v| *v > top - 15.).map(|v| 10f32.powf(v / 10.)).collect();
        10. * (v.iter().sum::<f32>() / v.len() as f32).log10()
    }
    #[test]
    fn natural_e_identico() {
        let x = voz(HOP * 200);
        assert_eq!(run(&x, |_| preset(0)), x);
        // Liga e desliga: volta a ser identico depois da transicao.
        let y = run(&x, |k| preset(if (50..100).contains(&k) { 3 } else { 0 }));
        assert!(y[..50 * HOP] == x[..50 * HOP] && y[60 * HOP..90 * HOP] != x[60 * HOP..90 * HOP] && y[102 * HOP..] == x[102 * HOP..]);
    }
    #[test]
    fn controles_fazem_o_que_dizem() {
        let [g, m, c, a] = curve([8., 0., 0.], [100., 1000., 3000., 12_000.]);
        assert!(g > 6. && m.abs() < 0.6 && c.abs() < 0.1 && a.abs() < 0.1, "grave {g} {m} {c} {a}");
        let [g, m, c, a] = curve([0., 8., 0.], [100., 330., 3000., 14_000.]);
        assert!(g.abs() < 1. && m < -1.5 && c > 7. && a < 2., "clareza {g} {m} {c} {a}");
        let [g, m, c, a] = curve([0., 0., 8.], [100., 1000., 3000., 14_000.]);
        assert!(g.abs() < 0.1 && m.abs() < 0.1 && c < 2. && a > 6., "brilho {g} {m} {c} {a}");
        // O desenho e o som sao a mesma coisa: dois tons juntos, um na clareza e outro fora dela.
        let tons: Vec<f32> = (0..96_000).map(|i| [1000., 3000.].map(|f| (i as f32 * f / 48_000. * TAU).sin() * 0.1).iter().sum()).collect();
        let y = run(&tons, |_| (0, [0., 8., 0.]));
        let forca = |f: f32| { let (s, c) = y[48_000..].iter().enumerate().fold((0., 0.), |(s, c), (i, v)| { let w = (i as f32 * f / 48_000. % 1.) * TAU; (s + v * w.sin(), c + v * w.cos()) }); 10. * f32::log10(s * s + c * c) };
        let [a, b] = curve([0., 8., 0.], [1000., 3000.]);
        let real = forca(3000.) - forca(1000.);
        assert!((real - (b - a)).abs() < 0.3, "{real} {}", b - a);
    }
    #[test]
    fn mesmo_volume_e_sem_estalo() {
        let x = voz(HOP * 600);
        let d2 = |x: &[f32]| x.windows(3).map(|w| (w[0] - 2. * w[1] + w[2]).abs()).fold(0., f32::max);
        for i in 1..PRESETS.len() {
            let d = loud(&run(&x, |_| preset(i))) - loud(&x);
            println!("{}: volume {d:+.1} dB", PRESETS[i].name);
            assert!(d.abs() < 1.);
        }
        // Trocar a toda hora nao cria degrau maior que o do timbre mais brilhante parado.
        let pior = (0..PRESETS.len()).map(|i| d2(&run(&x, |_| preset(i)))).fold(0., f32::max);
        let y = run(&x, |k| preset(k / 9 % PRESETS.len()));
        println!("maior degrau trocando {:.4}, parado {pior:.4}", d2(&y));
        assert!(d2(&y) < pior * 1.2);
    }
    #[test]
    fn silencio_lixo_e_alocacao() {
        let mut r = Rng(5);
        let mut t = Timbre::new();
        let n = aloc::conta(|| for k in 0..4000usize {
            let mut f: [f32; HOP] = std::array::from_fn(|_| if k % 100 < 50 { r.next() } else { 0. });
            t.process(&mut f, (k / 7 % 9) as u32, [[12., -12., f32::NAN], [-99., 12., 12.]][k / 5 % 2]);
            assert!(f.iter().all(|v| v.is_finite() && v.abs() < 16.));
        });
        assert_eq!(n, 0);
    }
    /// O Clara mede a voz: quanto mais abafada, mais ele abre. Os outros nao mudam sozinhos.
    #[test]
    fn clara_abre_mais_a_voz_abafada() {
        let boa = voz(HOP * 600);
        let mut b = Biquad::default();
        b.set(Kind::HighShelf, 2500., 0.7, -14.);
        let ruim: Vec<f32> = boa.iter().map(|v| b.run(*v)).collect();
        let extra = |x: &[f32], i: usize| { let mut t = Timbre::new(); let (p, e) = preset(i); for c in x.chunks_exact(HOP) { t.process(&mut c.try_into().unwrap(), p, e) } t.extra };
        let (a, c) = (extra(&boa, 1), extra(&ruim, 1));
        println!("extra na voz boa {a:?}, na abafada {c:?}");
        assert!(c[0] + c[1] > a[0] + a[1] + 3. && c.iter().all(|v| (0. ..=7.).contains(v)));
        assert_eq!(extra(&ruim, 3), [0.; 3]);
    }
    /// Microfone abafado de mentira (perde de 2 kHz para cima; headset sem fio, que corta em 7 kHz): o que o filtro e o
    /// Clara fazem com cada faixa, contra a mesma fala bem gravada.
    #[test]
    #[ignore = "precisa de arquivo .wav"]
    fn mede_abafado() {
        let x: Vec<f32> = hound::WavReader::open(std::env::var("NITIDO_WAV").unwrap()).unwrap().samples::<i16>().map(|s| s.unwrap() as f32 / 32768. * 0.4).collect();
        let faixas = |x: &[f32]| { let mut o = Open::new(); let mut l = Level::new(); for c in x.chunks_exact(HOP) { let e = level_db(c); let v = l.feed(e); o.feed(c.try_into().unwrap(), e > v - 15.) } o.missing() };
        let base = faixas(&x);
        println!("falta na fala boa: clareza {:.1}, brilho {:.1}", base[0], base[1]);
        for (nome, cortes) in [("bom", vec![]), ("abafado", vec![(2500., -14.)]), ("sem fio", vec![(3500., -6.), (7000., -30.), (7000., -30.)])] {
            let mut f: Vec<Biquad> = cortes.iter().map(|(hz, db)| { let mut b = Biquad::default(); b.set(Kind::HighShelf, *hz, 0.7, *db); b }).collect();
            let mut r = Rng(9);
            let mic: Vec<f32> = x.iter().map(|v| f.iter_mut().fold(*v, |v, b| b.run(v)) + r.next() * 0.002).collect();
            let mut den = crate::dsp::denoise::Denoiser::new();
            let lim: Vec<f32> = mic.chunks_exact(HOP).flat_map(|c| { let mut b: [f32; HOP] = c.try_into().unwrap(); den.process(&mut b, 0.8); b }).collect();
            let sai = |n: &str, y: &[f32]| { let m = faixas(y); println!("{nome:8} {n:9} clareza {:+5.1}, brilho {:+5.1} dB; volume {:+.1}", base[0] - m[0], base[1] - m[1], loud(y) - loud(&lim)) };
            sai("microfone", &mic); sai("filtro", &lim); sai("Clara", &run(&lim, |_| preset(1))); sai("Locutor", &run(&lim, |_| preset(3)));
        }
    }
    /// NITIDO_WAV=fala.wav (48 kHz mono 16 bits). Com NITIDO_SAIDA=<pasta>, grava cada timbre.
    #[test]
    #[ignore = "precisa de arquivo .wav"]
    fn mede_timbres() {
        let x: Vec<f32> = hound::WavReader::open(std::env::var("NITIDO_WAV").unwrap()).unwrap().samples::<i16>().map(|s| s.unwrap() as f32 / 32768. * 0.4).collect();
        let faixa = |x: &[f32], a: f32, b: f32| { let mut h = [Biquad::default(); 8]; for (i, h) in h.iter_mut().enumerate() { if i < 4 { h.set(Kind::High, a, 0.7, 0.) } else { h.set(Kind::HighShelf, b, 0.7, -30.) } }
            level_db(&x.iter().map(|v| h.iter_mut().fold(*v, |v, h| h.run(v))).collect::<Vec<_>>()) };
        // Com ruido de verdade, filtrado antes: quanto o timbre levanta o que sobra nas pausas.
        let mut den = crate::dsp::denoise::Denoiser::new();
        let mut r = Rng(9);
        let limpa: Vec<f32> = x.chunks_exact(HOP).flat_map(|c| { let mut f: [f32; HOP] = std::array::from_fn(|i| c[i] + r.next() * 0.01); den.process(&mut f, 0.85); f }).collect();
        let pausa = |x: &[f32]| { let mut l: Vec<f32> = x[96_000..].chunks_exact(HOP).map(level_db).collect(); l.sort_by(f32::total_cmp); l[l.len() / 10] };
        for (i, p) in PRESETS.iter().enumerate() {
            let y = run(&x, |_| preset(i));
            println!("{:10} volume {:+.1} dB; graves {:+.1}, clareza {:+.1}, brilho {:+.1} dB; pico {:.2}", p.name, loud(&y) - loud(&x), faixa(&y, 80., 220.) - faixa(&x, 80., 220.), faixa(&y, 2000., 4500.) - faixa(&x, 2000., 4500.), faixa(&y, 8000., 16000.) - faixa(&x, 8000., 16000.), y.iter().fold(0f32, |m, v| m.max(v.abs())));
            let t0 = std::time::Instant::now();
            let z = run(&limpa, |_| preset(i));
            println!("    pausas {:.1} -> {:.1} dB; {:.1} us por quadro", pausa(&limpa), pausa(&z), t0.elapsed().as_secs_f64() * 1e6 / (z.len() / HOP) as f64);
            if let Ok(d) = std::env::var("NITIDO_SAIDA") {
                let mut w = hound::WavWriter::create(format!("{d}/{}.wav", p.id), hound::WavSpec { channels: 1, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }).unwrap();
                for v in &y { w.write_sample((v.clamp(-1., 1.) * 32767.) as i16).unwrap() }
            }
        }
    }
}
