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
/// Quanto de cada periodo (o atual e os anteriores) entra em cada pedaco. A voz se repete e soma, o ruido nao.
const MIX: [f32; 4] = [0.47, 0.33, 0.2, 0.];
/// Agudos, onde o chiado se ouve: partes iguais, e o que nao se repete cai ate `FLOOR`.
const SPLIT: f32 = 3_000.;
const FLOOR: f32 = 0.15;
/// Agudos do sopro (s, f, respiro) e da voz sussurrada, que e toda sopro.
const SOFT: f32 = 0.5;
const WHISPER: f32 = 0.35;

#[derive(Clone, Copy)]
pub enum Tone { /** multiplica o tom */ By(f32), /** leva o tom medio de quem fala ate esta altura (Hz), dentro da faixa de multiplicacao */ To(f32, f32, f32) }
#[derive(Clone, Copy)]
pub struct Shape { pub tone: Tone, /** > 1 = garganta menor */ pub size: f32, /** tremor, 0..1 */ pub shake: f32, /** sem cordas vocais: so sopro */ pub whisper: bool }

pub struct Throat {
    /// A voz inteira, e so os agudos dela.
    x: Box<[f32]>, hi: Box<[f32]>, cut: Biquad, n: usize,
    /// Quanto dos agudos e voz (1) ou chiado, suavizado.
    pure: f32,
    d: Box<[f32]>, dn: usize, lp: [Biquad; 2],
    out: Box<[f32]>,
    /// Periodo em amostras; 0 = sem tom.
    t: f32, last: [f32; 3],
    /// log2 do tom medio de quem fala, e quantas medidas ja entraram.
    base: f32, seen: u32,
    /// Ponto atual da voz, entre amostras: arredondar aqui vira chiado. E os tres passos que levaram ate ele (0 = ainda nao ha).
    mark: f64, back: [f64; 3], next: f64, ratio: f32, ph: f32, rnd: u32,
    /// Forca media da voz antes e depois (~0,4 s): o volume sai igual ao que entrou.
    force: [f32; 2],
}
impl Throat {
    pub fn new() -> Self {
        Self { x: vec![0.; N].into(), hi: vec![0.; N].into(), cut: Biquad::new(SPLIT, 0.5, false), pure: 1., n: N, d: vec![0.; 512].into(), dn: 512, lp: [Biquad::new(1_100., 0.7, false); 2], out: vec![0.; N].into(),
            t: 0., last: [0.; 3], base: 0., seen: 0, mark: N as f64, back: [0.; 3], next: N as f64, ratio: 1., ph: 0., rnd: 1, force: [0.; 2] }
    }
    /// Recomeca, mas lembra o tom de quem fala.
    pub fn clear(&mut self) {
        self.x.fill(0.); self.hi.fill(0.); self.pure = 1.; self.cut = Biquad::new(SPLIT, 0.5, false); self.d.fill(0.); self.out.fill(0.);
        self.lp = [Biquad::new(1_100., 0.7, false); 2];
        (self.n, self.dn, self.t, self.last, self.mark, self.next, self.ph) = (N, 512, 0., [0.; 3], N as f64, N as f64, 0.);
        self.back = [0.; 3];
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
            self.mark = (from..from + mid as usize).max_by(|a, b| self.x[a & M].abs().total_cmp(&self.x[b & M].abs())).unwrap_or(from) as f64;
            self.back = [0.; 3];
        }
        self.seen = (self.seen + 1).min(1200); // media de 6 s de voz
        self.base += ((48_000. / mid).log2() - self.base) / self.seen as f32;
    }
    /// Passo ate o proximo ponto igual da onda, perto de um periodo.
    fn step(&self) -> f64 {
        let t = self.t as i32;
        let mark = self.mark.round() as usize;
        let score = |lag: i32, by: usize| {
            let (mut xy, mut yy) = (0f32, 1e-9f32);
            for k in (-t / 2..t / 2).step_by(by) {
                let (a, b) = (self.x[mark.wrapping_add_signed(k as isize) & M], self.x[mark.wrapping_add_signed((k + lag) as isize) & M]);
                xy += a * b; yy += b * b;
            }
            xy / yy.sqrt()
        };
        let r = t / 7;
        let best = |from: i32, to: i32, by: usize| (from..=to).step_by(by).max_by(|a, b| score(*a, 4).total_cmp(&score(*b, 4))).unwrap_or(t);
        let near = best(t - r, t + r, 3);
        let l = best(near - 2, near + 2, 1);
        let (a, b, c) = (score(l - 1, 1), score(l, 1), score(l + 1, 1));
        let bend = a - 2. * b + c;
        l as f64 + if bend < 0. { (0.5 * (a - c) / bend).clamp(-1., 1.) as f64 } else { 0. }
    }
    /// Ganho dos agudos: compara a forca da media dos periodos com a de cada um. Voz pura da 1; chiado puro, `FLOOR`.
    fn voiced(&mut self) -> f32 {
        let marks = [self.mark, self.mark - self.back[0], self.mark - self.back[0] - self.back[1], self.mark - self.back[0] - self.back[1] - self.back[2]];
        if self.back[2] > 0. {
            let half = (self.t * 0.5) as i32;
            let (mut all, mut one) = (0f32, 1e-12f32);
            for k in -half..half {
                let v = marks.map(|m| { let p = m + k as f64; let (i, f) = (p.floor() as usize, p.fract() as f32); let (a, b) = (self.hi[i & M], self.hi[(i + 1) & M]); a + (b - a) * f });
                let s: f32 = v.iter().sum::<f32>() * 0.25;
                all += s * s;
                one += v.iter().map(|v| v * v).sum::<f32>() * 0.25;
            }
            let voice = ((all / one - 0.25) / 0.75).clamp(0., 1.);
            let want = (voice / (voice + (1. - voice) * 0.25 + 1e-6)).max(FLOOR);
            self.pure += (want - self.pure) * 0.4;
        }
        self.pure
    }
    fn grain(&mut self, center: f64, half: f32, size: f32, low: f32, high: f32) {
        let skip = (self.next.ceil() - self.next) as f32;
        let start = self.next.ceil() as usize;
        let (whole, part) = (center.floor() as usize, center.fract() as f32);
        let (sin, cos) = (PI * size / half).sin_cos();
        let a = -PI + PI * size * skip / half;
        let (mut c, mut s) = (a.cos(), a.sin());
        for j in 0..((2. * half / size - skip) as usize).min(N / 2) {
            let u = part - half + size * (j as f32 + skip);
            let p = u.floor();
            let (t, i) = (u - p, whole.wrapping_add_signed(p as isize));
            let g = |k: usize| { let at = i.wrapping_add(k).wrapping_sub(1) & M; let h = self.hi[at]; (self.x[at] - h) * low + h * high };
            let (e, b, d, f) = (g(0), g(1), g(2), g(3));
            let y = ((((0.5 * (f - e) + 1.5 * (b - d)) * t + e - 2.5 * b + 2. * d - 0.5 * f) * t) + (d - e) * 0.5) * t + b;
            self.out[(start + j) & M] += y * 0.5 * (1. + c);
            (c, s) = (c * cos - s * sin, s * cos + c * sin);
        }
    }
    pub fn run(&mut self, x: f32, k: Shape) -> f32 {
        self.x[self.n & M] = x;
        self.hi[self.n & M] = x - self.cut.run(x);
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
                self.grain((self.n - 150) as f64, 110., k.size, g * 0.9, g * WHISPER);
                self.next += (38. + 30. * self.dice()) as f64;
            } else if self.t > 0. {
                let (now, t) = (self.n as f64, self.t as f64);
                if now - self.mark > 4. * t { (self.mark, self.back) = (now - 2. * t, [0.; 3]); }
                while self.mark + 1.65 * t + 4. < now { self.back = [self.step().max(40.), self.back[0], self.back[1]]; self.mark += self.back[0]; }
                let want = match k.tone { Tone::By(r) => r, Tone::To(hz, lo, hi) => (hz / self.base.exp2()).clamp(lo, hi) };
                self.ratio += (want - self.ratio) * 0.2;
                let w = (self.ph * TAU).sin();
                let r = self.ratio * (1. + k.shake * (0.07 * w + 0.025 * self.dice()));
                let g = (k.size / r).sqrt() * (1. + 0.35 * k.shake * w);
                let h = g * self.voiced();
                let mut at = self.mark;
                let have = 1 + self.back.iter().take_while(|b| **b > 0.).count();
                let sum: f32 = MIX[..have].iter().sum();
                for i in 0..have {
                    self.grain(at, self.t, k.size, g * MIX[i] / sum, h / have as f32);
                    if i < 3 { at -= self.back[i]; }
                }
                self.next += (self.t / r) as f64;
            } else {
                self.grain((self.n - 300) as f64, HISS, k.size, 1., SOFT);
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
    /// Aspereza: quanto cada periodo se parece com o seguinte, em dB (maior = mais limpo). (mediana, 10% piores), na voz
    /// inteira e so acima de 2 kHz, onde a aspereza se ouve como chiado.
    fn limpeza(x: &[f32]) -> [f32; 4] {
        let mut t = Throat::new();
        let per: Vec<f32> = x.iter().map(|s| { t.run(*s, Shape { tone: Tone::By(1.), size: 1., shake: 0., whisper: false }); t.t }).collect();
        let mut hp = [Biquad::new(2_000., 0.7, true); 2];
        let agudo: Vec<f32> = x.iter().map(|v| { let y = hp[0].run(*v); hp[1].run(y) }).collect();
        let f = |x: &[f32]| {
            let mut v: Vec<f32> = (2_000..x.len() - 2_000).step_by(480).filter(|&i| per[i] > 0. && per[i - 480] > 0. && per[i + 480] > 0.).filter_map(|i| {
                let (p, w) = (per[i], per[i] as usize);
                let c = |l: usize| { let (a, b) = (&x[i - w..i], &x[i - w + l..i + l]); let (xy, xx, yy) = a.iter().zip(b).fold((0., 1e-9, 1e-9), |(p, q, r), (a, b)| (p + a * b, q + a * a, r + b * b)); xy / f32::sqrt(xx * yy) };
                let (a, b) = ((p * 0.93) as usize, (p * 1.07) as usize + 1);
                let l = (a..=b).max_by(|a, b| c(*a).total_cmp(&c(*b)))?;
                let (e, m, g) = (c(l - 1), c(l), c(l + 1));
                let m = (m - (g - e) * (g - e) / (8. * (e - 2. * m + g)).min(-1e-6)).clamp(0.01, 0.99999);
                Some(10. * (m / (1. - m)).log10())
            }).collect();
            v.sort_by(f32::total_cmp);
            (v[v.len() / 2], v[v.len() / 10])
        };
        let (a, b) = (f(x), f(&agudo));
        [a.0, a.1, b.0, b.1]
    }
    /// Vogal com chiado de microfone: a voz trocada sai mais limpa que a original.
    #[test]
    fn troca_limpa_o_chiado() {
        use crate::{dsp::efeitos::Effects, HOP};
        let mut z = Throat::new();
        let x: Vec<f32> = (0..HOP * 300).map(|i| { let t = i as f32 / 48_000.; (1..40).map(|h| ((t * 120. * h as f32).fract() * TAU).sin() / h as f32).sum::<f32>() * 0.1 + z.dice() * 0.006 }).collect();
        let antes = chia(&x)[0];
        for k in 12..17u32 {
            let mut e = Effects::new();
            let y: Vec<f32> = x.chunks_exact(HOP).flat_map(|c| { let mut b: [f32; HOP] = c.try_into().unwrap(); e.process(&mut b, k, 0.6); b }).collect();
            let depois = chia(&y)[0];
            println!("voz {k}: chiado {antes:.1} -> {depois:.1} dB");
            assert!(depois < antes - 3.);
        }
    }
    /// Quanto chiado (agudos que nao se repetem) ha durante a voz, e os agudos do sopro, em dB abaixo da fala.
    fn chia(x: &[f32]) -> [f32; 2] {
        let mut t = Throat::new();
        let mut hp = [Biquad::new(3_500., 0.7, true); 2];
        let h: Vec<f32> = x.iter().map(|v| { let y = hp[0].run(*v); hp[1].run(y) }).collect();
        let (mut voz, mut ruido, mut sopro, mut n) = (0f64, 0f64, 0f64, [1f64; 2]);
        for i in 0..x.len() {
            t.run(x[i], Shape { tone: Tone::By(1.), size: 1., shake: 0., whisper: false });
            if i < 3_000 || i % 240 != 0 || i + 2_000 > x.len() { continue }
            let p = t.t as usize;
            if p == 0 { sopro += h[i - 240..i].iter().map(|v| (v * v) as f64).sum::<f64>() / 240.; n[1] += 1.; continue }
            let (a, e) = (&h[i - p..i], h[i - p..i].iter().map(|v| v * v).sum::<f32>() + 1e-12);
            let r = (p * 93 / 100..p * 107 / 100 + 2).map(|l| { let b = &h[i - p + l..i + l]; let (xy, yy) = a.iter().zip(b).fold((0., 1e-12), |(p, q), (a, b)| (p + a * b, q + b * b)); xy / f32::sqrt(e * yy) }).fold(0f32, f32::max);
            voz += x[i - p..i].iter().map(|v| (v * v) as f64).sum::<f64>() / p as f64;
            ruido += (e * (1. - r)) as f64 / p as f64;
            n[0] += 1.;
        }
        [10. * (ruido / voz).log10() as f32, 10. * ((sopro / n[1]) / (voz / n[0])).log10() as f32]
    }
    #[test]
    #[ignore = "precisa de arquivo .wav"]
    fn mede_ruido() {
        use crate::{dsp::efeitos::Effects, HOP};
        let x: Vec<f32> = hound::WavReader::open(std::env::var("NITIDO_WAV").unwrap()).unwrap().samples::<i16>().map(|s| s.unwrap() as f32 / 65_536.).collect();
        // Vogal limpa e grave, com entonacao: o caso de um homem usando a voz feminina.
        let mut r = [(700f32, 90f32), (1220., 110.), (2600., 160.), (3500., 200.), (5500., 400.)].map(|(f, bw)| { let p = (-PI * bw / 48_000.).exp(); (2. * p * (TAU * f / 48_000.).cos(), -p * p, 0f32, 0f32) });
        let mut ph = 0f32;
        let grave: Vec<f32> = (0..HOP * 500).map(|i| {
            let s = i as f32 / 48_000.;
            let d = 115. * (1. + 0.12 * (s * 4.).sin()) / 48_000.;
            ph += d;
            // pulso entre amostras: metade em cada uma
            let (a, b) = if ph >= 1. { ph -= 1.; (1. - ph / d, ph / d) } else { (0., 0.) };
            let e = a * 0.5 + b * 0.5;
            r.iter_mut().map(|r| { let y = e + r.0 * r.2 + r.1 * r.3; (r.3, r.2) = (r.2, y); y }).sum::<f32>() * 0.03
        }).collect();
        // Como no uso real: headset sem fio abafado e com ruido, filtro em 80, timbre Clara.
        let mut f = [(3_500f32, 0.6f32), (7_000., 0.7)].map(|(hz, q)| Biquad::new(hz, q, false));
        let mut z = Throat::new();
        let mut den = crate::dsp::denoise::Denoiser::new();
        let mut tim = crate::dsp::timbre::Timbre::new();
        let head: Vec<f32> = x.chunks_exact(HOP).flat_map(|c| {
            let mut b: [f32; HOP] = std::array::from_fn(|i| { let y = f[0].run(c[i]) * 0.7 + c[i] * 0.3; f[1].run(y) + z.dice() * 0.002 });
            den.process(&mut b, 0.8);
            tim.process(&mut b, 1, crate::dsp::timbre::PRESETS[1].eq);
            b
        }).collect();
        for (nome, x) in [("fala", &x), ("grave", &grave), ("headset+Clara", &head)] {
            let trocas = |x: &[f32]| { let mut t = Throat::new(); let (mut n, mut was) = (0, false); for s in x { t.run(*s, Shape { tone: Tone::By(1.), size: 1., shake: 0., whisper: false }); if (t.t > 0.) != was { was = !was; n += 1 } } n as f32 / (x.len() as f32 / 48_000.) };
            // nivel acima de 4 kHz nos 30% mais quietos e no meio da fala
            let chiado = |x: &[f32]| { let mut h = [Biquad::new(4_000., 0.7, true); 2]; let y: Vec<f32> = x.iter().map(|v| { let y = h[0].run(*v); h[1].run(y) }).collect(); let mut l: Vec<f32> = y.chunks_exact(HOP).map(crate::dsp::denoise::level_db).collect(); l.sort_by(f32::total_cmp); [l[l.len() * 3 / 10], l[l.len() / 2]] };
            println!("{nome}: original chia {:.1?}, {:.1?}, {:.1} trocas/s, agudos {:.0?}", chia(x), limpeza(x), trocas(x), chiado(x));
            for k in 12..18u32 {
                let mut e = Effects::new();
                let y: Vec<f32> = x.chunks_exact(HOP).flat_map(|c| { let mut b: [f32; HOP] = c.try_into().unwrap(); e.process(&mut b, k, 0.6); b }).collect();
                println!("{nome}: efeito {k} chia {:.1?}, {:.1?}, agudos {:.0?}", chia(&y), limpeza(&y), chiado(&y));
                if let Ok(d) = std::env::var("NITIDO_SAIDA") {
                    let mut w = hound::WavWriter::create(format!("{d}/{nome}-{k}.wav"), hound::WavSpec { channels: 1, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }).unwrap();
                    for v in &y { w.write_sample((v.clamp(-1., 1.) * 32_767.) as i16).unwrap() }
                }
            }
        }
    }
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
