//! Muda o tom e a ressonancia da garganta separadamente (PSOLA): recorta a voz em pedacos de dois periodos, le cada
//! um mais rapido ou mais devagar (ressonancia) e os recoloca mais juntos ou mais espacados (tom). So subir o tom
//! levaria a ressonancia junto, e a voz viraria desenho animado. Atraso de 5 a 20 ms. Nao aloca depois de `new`.
use super::efeitos::Biquad;
use std::f32::consts::{PI, TAU};

const N: usize = 8192;
const M: usize = N - 1;
/// O tom e procurado no som reduzido a 6 kHz, de 60 a 460 Hz.
const DEC: usize = 8;
const LAGS: (usize, usize) = (13, 100);
const WIN: usize = 100;
/// Meia largura do pedaco nos trechos sem tom (s, f, respiro).
const HISS: f32 = 240.;

#[derive(Clone, Copy)]
pub enum Tone { /** multiplica o tom */ By(f32), /** leva o tom medio de quem fala ate esta altura (Hz), dentro da faixa de multiplicacao */ To(f32, f32, f32) }
#[derive(Clone, Copy)]
pub struct Shape { pub tone: Tone, /** > 1 = garganta menor */ pub size: f32, /** tremor, 0..1 */ pub shake: f32, /** sem cordas vocais: so sopro */ pub whisper: bool }

pub struct Throat {
    x: Box<[f32]>, n: usize,
    d: Box<[f32]>, dn: usize, lp: [Biquad; 2],
    out: Box<[f32]>,
    /// Periodo em amostras; 0 = sem tom.
    t: f32, last: [f32; 3],
    /// log2 do tom medio de quem fala, e quantas medidas ja entraram.
    base: f32, seen: u32,
    mark: usize, next: f64, ratio: f32, ph: f32, rnd: u32,
    /// Forca media da voz antes e depois (~0,4 s): o volume sai igual ao que entrou.
    force: [f32; 2],
}
impl Throat {
    pub fn new() -> Self {
        Self { x: vec![0.; N].into(), n: N, d: vec![0.; 512].into(), dn: 512, lp: [Biquad::new(1_100., 0.7, false); 2], out: vec![0.; N].into(),
            t: 0., last: [0.; 3], base: 0., seen: 0, mark: N, next: N as f64, ratio: 1., ph: 0., rnd: 1, force: [0.; 2] }
    }
    /// Recomeca, mas lembra o tom de quem fala.
    pub fn clear(&mut self) {
        self.x.fill(0.); self.d.fill(0.); self.out.fill(0.);
        self.lp = [Biquad::new(1_100., 0.7, false); 2];
        (self.n, self.dn, self.t, self.last, self.mark, self.next, self.ph) = (N, 512, 0., [0.; 3], N, N as f64, 0.);
        self.force = [0.; 2];
    }
    fn dice(&mut self) -> f32 { self.rnd = self.rnd.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (self.rnd >> 9) as f32 / 4_194_304. - 1. }
    /// Periodo do trecho mais recente, ou 0.
    fn listen(&self) -> f32 {
        let at = |k: usize| self.d[(self.dn - 1 - k) & 511];
        let e0: f32 = (0..WIN).map(|k| at(k) * at(k)).sum();
        if e0 < WIN as f32 * 1e-7 { return 0. }
        let mut c = [0f32; LAGS.1 + 2];
        let mut top = 0f32;
        for l in LAGS.0 - 1..=LAGS.1 + 1 {
            let (mut xy, mut yy) = (0., 1e-9);
            for k in 0..WIN { let y = at(k + l); xy += at(k) * y; yy += y * y; }
            c[l] = xy / (e0 * yy).sqrt();
            if (LAGS.0..=LAGS.1).contains(&l) { top = top.max(c[l]) }
        }
        if top < 0.6 { return 0. }
        // O primeiro pico quase tao alto quanto o maior: os seguintes sao multiplos do periodo.
        let Some(l) = (LAGS.0..=LAGS.1).find(|&l| c[l] > 0.88 * top && c[l] >= c[l - 1] && c[l] >= c[l + 1]) else { return 0. };
        let bend = c[l - 1] - 2. * c[l] + c[l + 1];
        (l as f32 + if bend < -1e-6 { 0.5 * (c[l - 1] - c[l + 1]) / bend } else { 0. }) * DEC as f32
    }
    fn hear(&mut self) {
        let p = self.listen();
        self.last = [self.last[1], self.last[2], p];
        let m = self.last;
        let mid = m[0].max(m[1]).min(m[0].min(m[1]).max(m[2]));
        let was = self.t;
        self.t = mid;
        if mid == 0. { return }
        if was == 0. {
            // Comeco de um trecho com tom: ancora no ponto mais forte, onde as cordas vocais fecham.
            let from = self.n - (2. * mid) as usize;
            self.mark = (from..from + mid as usize).max_by(|a, b| self.x[a & M].abs().total_cmp(&self.x[b & M].abs())).unwrap_or(from);
        }
        self.seen = (self.seen + 1).min(1200); // media de 6 s de voz
        self.base += ((48_000. / mid).log2() - self.base) / self.seen as f32;
    }
    /// Passo ate o proximo ponto igual da onda, perto de um periodo.
    fn step(&self) -> usize {
        let t = self.t as i32;
        let score = |lag: i32, by: usize| {
            let (mut xy, mut yy) = (0f32, 1e-9f32);
            for k in (-t / 2..t / 2).step_by(by) {
                let (a, b) = (self.x[self.mark.wrapping_add_signed(k as isize) & M], self.x[self.mark.wrapping_add_signed((k + lag) as isize) & M]);
                xy += a * b; yy += b * b;
            }
            xy / yy.sqrt()
        };
        let r = t / 7;
        let best = |from: i32, to: i32, by: usize| (from..=to).step_by(by).max_by(|a, b| score(*a, 4).total_cmp(&score(*b, 4))).unwrap_or(t);
        let near = best(t - r, t + r, 3);
        best(near - 2, near + 2, 1) as usize
    }
    fn grain(&mut self, center: usize, half: f32, size: f32, gain: f32) {
        let skip = (self.next.ceil() - self.next) as f32;
        let start = self.next.ceil() as usize;
        let (sin, cos) = (PI * size / half).sin_cos();
        let a = -PI + PI * size * skip / half;
        let (mut c, mut s) = (a.cos(), a.sin());
        for j in 0..((2. * half / size - skip) as usize).min(N / 2) {
            let u = -half + size * (j as f32 + skip);
            let p = u.floor();
            let (t, i) = (u - p, center.wrapping_add_signed(p as isize));
            let g = |k: usize| self.x[i.wrapping_add(k).wrapping_sub(1) & M];
            let (e, b, d, f) = (g(0), g(1), g(2), g(3));
            let y = ((((0.5 * (f - e) + 1.5 * (b - d)) * t + e - 2.5 * b + 2. * d - 0.5 * f) * t) + (d - e) * 0.5) * t + b;
            self.out[(start + j) & M] += y * 0.5 * (1. + c) * gain;
            (c, s) = (c * cos - s * sin, s * cos + c * sin);
        }
    }
    pub fn run(&mut self, x: f32, k: Shape) -> f32 {
        self.x[self.n & M] = x;
        self.n += 1;
        let y = self.lp[0].run(x);
        let y = self.lp[1].run(y);
        if self.n % DEC == 0 { self.d[self.dn & 511] = y; self.dn += 1; }
        if self.n % 240 == 0 { self.hear(); }
        self.ph = (self.ph + 5.3 / 48_000.).fract();
        while self.next <= self.n as f64 {
            if k.whisper {
                // Pedacos curtos, com hora e sinal ao acaso: some o tom, fica o formato da boca.
                let g = if self.dice() > 0. { 1. } else { -1. };
                self.grain(self.n - 150, 110., k.size, g * 0.9);
                self.next += (38. + 30. * self.dice()) as f64;
            } else if self.t > 0. {
                if self.n - self.mark > (4. * self.t) as usize { self.mark = self.n - (2. * self.t) as usize; }
                while self.mark + (1.65 * self.t) as usize + 4 < self.n { self.mark += self.step().max(40); }
                let want = match k.tone { Tone::By(r) => r, Tone::To(hz, lo, hi) => (hz / self.base.exp2()).clamp(lo, hi) };
                self.ratio += (want - self.ratio) * 0.2;
                let w = (self.ph * TAU).sin();
                let r = self.ratio * (1. + k.shake * (0.07 * w + 0.025 * self.dice()));
                self.grain(self.mark, self.t, k.size, (k.size / r).sqrt() * (1. + 0.35 * k.shake * w));
                self.next += (self.t / r) as f64;
            } else {
                self.grain(self.n - 300, HISS, k.size, 1.);
                self.next += (HISS / k.size) as f64;
            }
        }
        let y = std::mem::take(&mut self.out[(self.n - 1) & M]);
        for (f, v) in self.force.iter_mut().zip([x, y]) { *f += (v * v - *f) * (1. / 19_200.); }
        y * ((self.force[0] + 1e-7) / (self.force[1] + 1e-7)).sqrt().clamp(0.5, 2.)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    /// NITIDO_WAV=fala.wav. Fala de verdade: tom medio e quanto da voz continua com tom limpo depois da troca.
    #[test]
    #[ignore = "precisa de arquivo .wav"]
    fn mede_garganta() {
        use crate::{dsp::efeitos::{Effects, EFFECTS}, HOP};
        let x: Vec<f32> = hound::WavReader::open(std::env::var("NITIDO_WAV").unwrap()).unwrap().samples::<i16>().map(|s| s.unwrap() as f32 / 65_536.).collect();
        let tons = |x: &[f32]| { let mut t = Throat::new(); let mut v = vec![]; let mut n = 0; for (i, s) in x.iter().enumerate() { t.run(*s, Shape { tone: Tone::By(1.), size: 1., shake: 0., whisper: false }); if i % 240 == 0 { n += 1; if t.t > 0. { v.push(48_000. / t.t) } } } let k = v.len(); v.sort_by(f32::total_cmp); (v[k / 10], v[k / 2], v[k * 9 / 10], k as f32 / n as f32) };
        println!("original: {:.0?}", tons(&x));
        for k in 12..18u32 {
            let mut e = Effects::new();
            let y: Vec<f32> = x.chunks_exact(HOP).flat_map(|c| { let mut b: [f32; HOP] = c.try_into().unwrap(); e.process(&mut b, k, 0.6); b }).collect();
            let (a, b, c, d) = tons(&y);
            println!("{:10} tom {a:.0} / {b:.0} / {c:.0} Hz, com tom {:.0}%, pico {:.2}", EFFECTS[k as usize].1, d * 100., y.iter().fold(0f32, |m, v| m.max(v.abs())));
        }
    }
}
