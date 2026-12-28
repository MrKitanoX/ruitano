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
/// Daqui para cima os agudos passam inteiros: sao quase so sopro, e sopro recortado em pedacos vira chiado aspero.
const SPLIT: f32 = 4_500.;
/// Atraso dos agudos e dos trechos sem tom, perto do atraso da voz.
const LATE: usize = 600;
const HIGH: f32 = 0.8;
/// Semelhanca entre periodos para comecar a ouvir um tom, e para continuar nele: trocar a toda hora chia.
const HOLD: [f32; 2] = [0.6, 0.45];
/// Quanto a leitura prefere o ultimo tom, o tom medio da pessoa e os periodos curtos.
const PULL: [f32; 3] = [0.25, 0.1, 0.05];

#[derive(Clone, Copy)]
pub enum Tone { /** puxa cada momento da fala para a nota mais perto; 1 = toda a distancia */ Notes(f32), /** multiplica o tom */ By(f32), /** leva o tom medio de quem fala ate esta altura (Hz), dentro da faixa de multiplicacao */ To(f32, f32, f32) }
#[derive(Clone, Copy)]
pub struct Shape { pub tone: Tone, /** > 1 = garganta menor */ pub size: f32, /** tremor, 0..1 */ pub shake: f32, /** sem cordas vocais: so sopro */ pub whisper: bool }

pub struct Throat {
    /// A voz inteira; o corpo dela, que e recortado; e os agudos, que nao sao.
    x: Box<[f32]>, lo: Box<[f32]>, hi: Box<[f32]>, cut: [Biquad; 4], n: usize,
    d: Box<[f32]>, dn: usize, lp: [Biquad; 2],
    out: Box<[f32]>,
    /// Periodo em amostras; 0 = sem tom.
    t: f32, last: [f32; 3],
    /// log2 do tom medio de quem fala, e quantas medidas ja entraram.
    base: f32, seen: u32,
    /// Ponto atual da voz, entre amostras: arredondar aqui vira chiado. E o passo que levou ate ele (0 = ainda nao ha).
    mark: f64, back: f64, next: f64, ratio: f32, ph: f32, rnd: u32,
    /// Forca media da voz antes e depois (~0,4 s): o volume sai igual ao que entrou.
    force: [f32; 2],
    /// nota em que a voz esta presa (0 = nenhuma), em semitons
    note: f32,
}
/// A nota da escala maior mais perto de `s` semitons; fica na de antes ate a voz passar bem do meio do caminho.
fn nearest(s: f32, held: f32) -> f32 {
    const MAJOR: [f32; 7] = [0., 2., 4., 5., 7., 9., 11.];
    let oct = (s / 12.).floor() * 12.;
    let best = (-1..=1).flat_map(|o| MAJOR.map(|m| oct + o as f32 * 12. + m)).min_by(|a, b| (a - s).abs().total_cmp(&(b - s).abs())).unwrap_or(s);
    if held != 0. && (held - s).abs() < (best - s).abs() + 0.45 { held } else { best }
}
impl Throat {
    pub fn new() -> Self {
        Self { x: vec![0.; N].into(), lo: vec![0.; N].into(), hi: vec![0.; N].into(), cut: Self::split(), n: N, d: vec![0.; 512].into(), dn: 512, lp: [Biquad::new(1_100., 0.7, false); 2], out: vec![0.; N].into(),
            t: 0., last: [0.; 3], base: 0., seen: 0, mark: N as f64, back: 0., next: N as f64, ratio: 1., ph: 0., rnd: 1, force: [0.; 2], note: 0. }
    }
    fn split() -> [Biquad; 4] { [false, false, true, true].map(|high| Biquad::new(SPLIT, 0.7071, high)) }
    /// Recomeca, mas lembra o tom de quem fala.
    pub fn clear(&mut self) {
        self.x.fill(0.); self.lo.fill(0.); self.hi.fill(0.); self.cut = Self::split(); self.d.fill(0.); self.out.fill(0.);
        self.lp = [Biquad::new(1_100., 0.7, false); 2];
        (self.n, self.dn, self.t, self.last, self.mark, self.next, self.ph) = (N, 512, 0., [0.; 3], N as f64, N as f64, 0.);
        self.back = 0.;
        self.force = [0.; 2];
        self.note = 0.;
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
        if top < HOLD[(self.t > 0.) as usize] { return 0. }
        let peak = |l: usize| c[l] >= c[l - 1] && c[l] >= c[l + 1];
        // Sem historia: o primeiro pico quase tao alto quanto o maior, pois os seguintes sao multiplos do periodo.
        // Com historia: a voz nao pula de altura, entao vale o pico perto do ultimo tom e do tom de sempre desta pessoa.
        let far = |l: usize, p: f32| (l as f32 * DEC as f32 / p).log2().abs();
        let usual = 48_000. / self.base.exp2();
        let note = |l: usize| c[l] - PULL[0] * far(l, self.t) - PULL[1] * far(l, usual) - PULL[2] * (l as f32).log2();
        let l = if self.t > 0. { (LAGS.0..=LAGS.1).filter(|&l| peak(l) && c[l] > 0.7 * top).max_by(|a, b| note(*a).total_cmp(&note(*b))) }
            else { (LAGS.0..=LAGS.1).find(|&l| c[l] > 0.88 * top && peak(l)) };
        let Some(l) = l else { return 0. };
        let bend = c[l - 1] - 2. * c[l] + c[l + 1];
        (l as f32 + if bend < -1e-6 { 0.5 * (c[l - 1] - c[l + 1]) / bend } else { 0. }) * DEC as f32
    }
    fn hear(&mut self) {
        let p = self.listen();
        self.last = [self.last[1], self.last[2], p];
        let m = self.last;
        let mid = m[0].max(m[1]).min(m[0].min(m[1]).max(m[2]));
        let was = self.t;
        if mid == 0. {
            self.t = 0.;
            return
        }
        self.t = mid;
        if was == 0. {
            // Comeco de um trecho com tom: ancora no ponto mais forte, onde as cordas vocais fecham.
            let from = self.n - (2. * mid) as usize;
            self.mark = (from..from + mid as usize).max_by(|a, b| self.x[a & M].abs().total_cmp(&self.x[b & M].abs())).unwrap_or(from) as f64;
            self.back = 0.;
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
            for k in (-t..t / 2).step_by(by) {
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
    fn grain(&mut self, center: f64, half: f32, size: f32, gain: f32) {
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
            let g = |k: usize| self.lo[i.wrapping_add(k).wrapping_sub(1) & M];
            let (e, b, d, f) = (g(0), g(1), g(2), g(3));
            let y = ((((0.5 * (f - e) + 1.5 * (b - d)) * t + e - 2.5 * b + 2. * d - 0.5 * f) * t) + (d - e) * 0.5) * t + b;
            self.out[(start + j) & M] += y * 0.5 * (1. + c) * gain;
            (c, s) = (c * cos - s * sin, s * cos + c * sin);
        }
    }
    pub fn run(&mut self, x: f32, k: Shape) -> f32 {
        self.x[self.n & M] = x;
        let l = self.cut[0].run(x);
        self.lo[self.n & M] = self.cut[1].run(l);
        let h = self.cut[2].run(x);
        self.hi[self.n & M] = self.cut[3].run(h);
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
                self.grain((self.n - 150) as f64, 110., k.size, g * 0.64);
                self.next += (19. + 15. * self.dice()) as f64;
            } else if self.t > 0. {
                let (now, t) = (self.n as f64, self.t as f64);
                if now - self.mark > 5. * t { (self.mark, self.back) = (now - 2. * t, 0.); }
                while self.mark + 2. * t + 4. < now { self.back = self.step().max(40.); self.mark += self.back; }
                let want = match k.tone {
                    Tone::By(r) => r, Tone::To(hz, lo, hi) => (hz / self.base.exp2()).clamp(lo, hi),
                    Tone::Notes(pull) => {
                        let s = 69. + 12. * (48_000. / if self.back > 0. { self.back as f32 } else { self.t } / 440.).log2();
                        self.note = nearest(s, self.note);
                        ((self.note - s) * pull / 12.).exp2()
                    }
                };
                // para prender na nota, a correcao tem que chegar junto com a fala
                self.ratio += (want - self.ratio) * if matches!(k.tone, Tone::Notes(_)) { 0.6 } else { 0.2 };
                let w = (self.ph * TAU).sin();
                let r = self.ratio * (1. + k.shake * (0.07 * w + 0.025 * self.dice()));
                let g = (k.size / r).sqrt() * (1. + 0.35 * k.shake * w);
                // Espaco e largura saem do passo medido na onda: com o do detector, as emendas nao casam e a voz arranha.
                let p = if self.back > 0. { self.back } else { t };
                self.grain(self.mark, p as f32, k.size, g);
                self.next += p / r as f64;
            } else {
                // Pedacos que se encaixam exatamente: a soma e o proprio som, so atrasado.
                self.grain(self.next - (LATE as f64 - HISS as f64), HISS, 1., 1.);
                self.next += HISS as f64;
            }
        }
        let y = std::mem::take(&mut self.out[(self.n - 1) & M]) + self.hi[(self.n - 1 - LATE) & M] * HIGH * k.size.min(1.);
        for (f, v) in self.force.iter_mut().zip([x, y]) { *f += (v * v - *f) * (1. / 19_200.); }
        y * ((self.force[0] + 1e-7) / (self.force[1] + 1e-7)).sqrt().clamp(0.5, 2.)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    /// Picote: quanto o volume dos agudos treme entre 80 e 500 Hz, em relacao a eles mesmos. Num sopro natural da uns 0,3.
    fn picote(x: &[f32]) -> f32 {
        let mut f = [Biquad::new(3_000., 0.7, true), Biquad::new(3_000., 0.7, true), Biquad::new(500., 0.7, false), Biquad::new(80., 0.7, true)];
        let (mut ac, mut dc) = (0f64, 1e-12f64);
        for (i, v) in x.iter().enumerate() {
            let h = f[0].run(*v); let h = f[1].run(h);
            let e = f[2].run(h.abs()); let a = f[3].run(e);
            if i > 9_600 { ac += (a * a) as f64; dc += (e * e) as f64; }
        }
        (ac / dc).sqrt() as f32
    }
    /// Sopro (s, f, respiro) sai tao liso quanto entrou, em todas as vozes novas: recortado, vira chiado aspero.
    #[test]
    fn agudos_sem_picote() {
        use crate::{dsp::efeitos::Effects, HOP};
        let mut z = Throat::new();
        let x: Vec<f32> = (0..HOP * 300).map(|_| z.dice() * 0.1).collect();
        for k in 12..18u32 {
            let mut e = Effects::new();
            let y: Vec<f32> = x.chunks_exact(HOP).flat_map(|c| { let mut b: [f32; HOP] = c.try_into().unwrap(); e.process(&mut b, k, 0.6); b }).collect();
            let (a, b) = (picote(&x), picote(&y));
            assert!(b < a * 1.2, "voz {k}: {a:.3} -> {b:.3}");
        }
    }
    /// O mesmo com uma vogal: a saida tem que ser a propria voz, sem nada criado nas emendas.
    #[test]
    fn sem_mudar_sai_igual() {
        for hz in [95f32, 130., 210.] {
            let mut r = [(500f32, 80f32), (1500., 110.), (2500., 160.)].map(|(f, bw)| { let p = (-PI * bw / 48_000.).exp(); (2. * p * (TAU * f / 48_000.).cos(), -p * p, 0f32, 0f32) });
            let (mut t, mut z, mut ph) = (Throat::new(), Throat::new(), 0f32);
            let (x, y): (Vec<f32>, Vec<f32>) = (0..96_000).map(|i| {
                ph += hz * (1. + 0.1 * (i as f32 / 48_000. * 5.).sin()) / 48_000.;
                let e = if ph >= 1. { ph -= 1.; 1. } else { 0. };
                let x = r.iter_mut().map(|r| { let y = e + r.0 * r.2 + r.1 * r.3; (r.3, r.2) = (r.2, y); y }).sum::<f32>() * 0.01 + z.dice() * 0.0005;
                (x, t.run(x, Shape { tone: Tone::By(1.), size: 1., shake: 0., whisper: false }))
            }).unzip();
            let mut c: Vec<f32> = (24_000..90_000).step_by(960).map(|i| {
                let b = &y[i..i + 960];
                (300..2_200).step_by(4).map(|l| { let a = &x[i - l..i + 960 - l]; let (xy, xx, yy) = a.iter().zip(b).fold((0., 1e-9, 1e-9), |(p, q, r), (a, b)| (p + a * b, q + a * a, r + b * b)); xy / f32::sqrt(xx * yy) }).fold(0f32, f32::max)
            }).collect();
            c.sort_by(f32::total_cmp);
            println!("{hz} Hz: semelhanca mediana {:.3}, 10% piores {:.3}", c[c.len() / 2], c[c.len() / 10]);
            assert!(c[c.len() / 2] > 0.95 && c[c.len() / 10] > 0.9);
        }
    }
    /// Sem mudar tom nem garganta, a saida deveria ser a entrada atrasada: a diferenca e o que o efeito estraga.
    #[test]
    #[ignore = "precisa de arquivo .wav"]
    fn mede_sem_mudar() {
        use crate::HOP;
        let fala: Vec<f32> = hound::WavReader::open(std::env::var("NITIDO_WAV").unwrap()).unwrap().samples::<i16>().map(|s| s.unwrap() as f32 / 65_536.).take(48_000 * 12).collect();
        let mut z = Throat::new();
        let mut den = crate::dsp::denoise::Denoiser::new();
        let x: Vec<f32> = fala.chunks_exact(HOP).flat_map(|c| { let mut b: [f32; HOP] = std::array::from_fn(|i| c[i] * 0.3 + z.dice() * 0.002); den.process(&mut b, 0.8); b }).collect();
        let mut t = Throat::new();
        let (y, p): (Vec<f32>, Vec<f32>) = x.iter().map(|v| (t.run(*v, Shape { tone: Tone::By(1.), size: 1., shake: 0., whisper: false }), t.t)).unzip();
        // espectro em 48 faixas de 100 a 4400 Hz, janela de 20 ms
        let fs: Vec<f32> = (0..48).map(|k| 100. + 90. * k as f32).collect();
        let esp = |x: &[f32]| -> Vec<f32> { fs.iter().map(|f| {
            let (ds, dc) = (TAU * f / 48_000.).sin_cos(); let (mut c, mut s, mut a, mut b) = (1f32, 0f32, 0f32, 0f32);
            for (i, v) in x.iter().enumerate() { let w = v * (0.5 - 0.5 * (TAU * i as f32 / x.len() as f32).cos()); a += w * c; b += w * s; (c, s) = (c * dc - s * ds, s * dc + c * ds); }
            10. * (a * a + b * b + 1e-7).log10() }).collect() };
        let mut soma = [[0f32; 3]; 4];
        for i in (9_600..x.len() - 960).step_by(960) {
            let e = esp(&y[i..i + 960]);
            let forte = x[i - 1500..i + 960].iter().map(|v| v * v).sum::<f32>() / 2460.;
            if forte < 1e-7 { continue }
            let q = &p[i - 1200..i + 960];
            let (v, u) = (q.iter().all(|t| *t > 0.), q.iter().all(|t| *t == 0.));
            let m = q.iter().fold((9e9f32, 0f32), |(a, b), t| (a.min(*t), b.max(*t)));
            let k = if u { 1 } else if !v { 2 } else if m.1 / m.0 > 1.2 { 3 } else { 0 };
            // melhor atraso: so interessa o que nenhum atraso explica
            let (d, sobra) = (300..1500).step_by(75).map(|l| { let r = esp(&x[i - l..i + 960 - l]); let n = r.len() as f32; let d: f32 = e.iter().zip(&r).map(|(a, b)| (a - b).abs()).sum::<f32>() / n; let s: f32 = e.iter().zip(&r).map(|(a, b)| (a - b).max(0.)).sum::<f32>() / n; (d, s) }).min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
            soma[k][0] += 1.; soma[k][1] += d; soma[k][2] += sobra;
        }
        for (n, s) in ["voz firme", "sem tom", "passagem", "salto de tom"].iter().zip(soma) { println!("{n:13} {:4} quadros, erro {:.2} dB, ruido a mais {:.2} dB", s[0], s[1] / s[0], s[2] / s[0]); }
    }
    #[test]
    #[ignore = "precisa de arquivo .wav"]
    fn mede_picote() {
        use crate::{dsp::efeitos::{Effects, EFFECTS}, HOP};
        let fala: Vec<f32> = hound::WavReader::open(std::env::var("NITIDO_WAV").unwrap()).unwrap().samples::<i16>().map(|s| s.unwrap() as f32 / 65_536.).collect();
        let mut z = Throat::new();
        let sopro: Vec<f32> = (0..HOP * 300).map(|_| z.dice() * 0.1).collect();
        println!("original: sopro {:.3}, fala {:.3}", picote(&sopro), picote(&fala));
        for k in [1u32, 2, 3, 4, 12, 13, 14, 15, 16, 17] {
            let r = [&sopro, &fala].map(|x| { let mut e = Effects::new(); let y: Vec<f32> = x.chunks_exact(HOP).flat_map(|c| { let mut b: [f32; HOP] = c.try_into().unwrap(); e.process(&mut b, k, 0.6); b }).collect(); picote(&y) });
            println!("{:10} sopro {:.3}, fala {:.3}", EFFECTS[k as usize].1, r[0], r[1]);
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
        for k in (1..5u32).chain([6]).chain(12..18) {
            let mut e = Effects::new();
            let y: Vec<f32> = x.chunks_exact(HOP).flat_map(|c| { let mut b: [f32; HOP] = c.try_into().unwrap(); e.process(&mut b, k, 0.6); b }).collect();
            let (a, b, c, d) = tons(&y);
            println!("{:10} tom {a:.0} / {b:.0} / {c:.0} Hz, com tom {:.0}%, pico {:.2}", EFFECTS[k as usize].1, d * 100., y.iter().fold(0f32, |m, v| m.max(v.abs())));
        }
    }
}
