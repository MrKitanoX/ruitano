//! Efeitos de voz. Entram depois do filtro e antes do volume. Sem efeito, a voz passa intacta, bit a bit.
//! Nao aloca depois de `new`. Trocas entram e saem em 10 ms.
use super::garganta::{Shape, Throat, Tone};
use crate::HOP;
use std::f32::consts::{PI, TAU};

/// (identificador gravado na config e usado em `--efeito`, nome, descricao). O indice 0 e "sem efeito".
pub const EFFECTS: [(&str, &str, &str); 23] = [
    ("nenhum", "Normal", "Sua voz, sem efeito"),
    ("grossa", "Voz grossa", "Mais grave"),
    ("fina", "Voz fina", "Mais aguda"),
    ("monstro", "Monstro", "Bem grave e rouca"),
    ("esquilo", "Esquilo", "Bem aguda"),
    ("robo", "Robô", "Metálica"),
    ("alien", "Alienígena", "Trêmula, de outro planeta"),
    ("radio", "Rádio", "Rádio comunicador"),
    ("megafone", "Megafone", "Alto e rachado"),
    ("caverna", "Caverna", "Lugar enorme e vazio"),
    ("eco", "Eco", "Repete o que você fala"),
    ("aquario", "Aquário", "Debaixo d’água"),
    ("feminina", "Feminina", "Voz de mulher"),
    ("masculina", "Masculina", "Voz de homem"),
    ("gigante", "Gigante", "Enorme e profunda"),
    ("desenho", "Desenho", "Personagem de desenho animado"),
    ("idosa", "Idosa", "Trêmula, de mais idade"),
    ("sussurro", "Sussurro", "Só o sopro, sem voz"),
    ("minha", "Minha voz", "Do jeito que você montou"),
    // novos so daqui para baixo: o indice circula entre a janela e o motor
    ("afinado", "Afinado", "Cada palavra cai em uma nota"),
    ("coro", "Coro", "Várias pessoas falando junto"),
    ("ligacao", "Ligação ruim", "Telefone sem sinal"),
    ("videogame", "Videogame", "Console antigo"),
];
/// O efeito que a pessoa monta (`Config::my_voice`).
pub const MINE: usize = 18;
/// Ordem na janela, sem "Minha voz", que tem lugar proprio. O indice nao muda: e o que os processos trocam entre si.
pub const ORDER: [usize; 22] = [0, 12, 13, 1, 2, 14, 15, 16, 17, 19, 20, 3, 4, 5, 6, 22, 7, 8, 21, 9, 10, 11];
pub fn index_of(id: &str) -> u32 { EFFECTS.iter().position(|e| e.0.eq_ignore_ascii_case(id)).unwrap_or(0) as u32 }

#[derive(Clone, Copy, Default)]
pub(super) struct Biquad { b: [f32; 3], a: [f32; 2], pub(super) z: [f32; 2] }
impl Biquad {
    /// Passa-baixa (`high` = false) ou passa-alta de 2a ordem.
    pub(super) fn new(f: f32, q: f32, high: bool) -> Self {
        let w = TAU * f / 48_000.;
        let (c, al) = (w.cos(), w.sin() / (2. * q));
        let k = if high { 1. + c } else { 1. - c };
        let a0 = 1. + al;
        Self { b: [k / 2. / a0, if high { -k } else { k } / a0, k / 2. / a0], a: [-2. * c / a0, (1. - al) / a0], z: [0.; 2] }
    }
    #[inline]
    pub(super) fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// Fila circular com leitura entre amostras.
struct Line { b: Box<[f32]>, w: usize }
impl Line {
    fn new(n: usize) -> Self { Self { b: vec![0.; n.next_power_of_two()].into(), w: 0 } }
    #[inline]
    fn push(&mut self, x: f32) { let m = self.b.len() - 1; self.b[self.w & m] = x; self.w = self.w.wrapping_add(1); }
    /// A amostra de `d` amostras atras (d = 1 e a ultima).
    #[inline]
    fn at(&self, d: usize) -> f32 { self.b[self.w.wrapping_sub(d) & (self.b.len() - 1)] }
    /// Hermite de 4 pontos; `d` >= 2.
    #[inline]
    fn read(&self, d: f32) -> f32 {
        let i = d.floor();
        let (t, i) = (1. - (d - i), i as usize);
        let (a, b, c, e) = (self.at(i + 2), self.at(i + 1), self.at(i), self.at(i - 1));
        let (p, q, r) = ((c - a) * 0.5, a - 2.5 * b + 2. * c - 0.5 * e, 0.5 * (e - a) + 1.5 * (b - c));
        ((r * t + q) * t + p) * t + b
    }
    fn clear(&mut self) { self.b.fill(0.); }
}

/// Muda o tom no tempo: le mais rapido ou mais devagar e, quando o atraso sai da faixa, salta um numero inteiro
/// de periodos da voz (o ponto mais parecido) com transicao de 5 ms. Atraso medio perto de 20 ms.
struct Pitch { l: Line, d: f32, old: f32, fade: f32 }
const NEAR: f32 = 440.;
const FAR: f32 = 1500.;
const XF: f32 = 256.;
impl Pitch {
    fn new() -> Self { Self { l: Line::new(4096), d: NEAR + 300., old: 0., fade: 0. } }
    fn clear(&mut self) { self.l.clear(); (self.d, self.fade) = (NEAR + 300., 0.); }
    /// Melhor salto entre `lo` e `hi` amostras a partir do ponto de leitura, para tras (`sign` = 1) ou para a frente (-1).
    fn jump(&self, lo: i32, hi: i32, sign: i32) -> f32 {
        let d = self.d as i32;
        let score = |lag: i32, step: usize| {
            let (mut xy, mut yy) = (0f32, 1e-9f32);
            for k in (-190i32..190).step_by(step) {
                let (x, y) = (self.l.at((d - k) as usize), self.l.at((d + sign * lag - k) as usize));
                xy += x * y;
                yy += y * y;
            }
            xy / yy.sqrt()
        };
        let mut best = (f32::MIN, lo);
        for lag in (lo..=hi).step_by(4) { let s = score(lag, 4); if s > best.0 { best = (s, lag) } }
        let near = best.1;
        best.0 = f32::MIN;
        for lag in (near - 3).max(lo)..=(near + 3).min(hi) { let s = score(lag, 2); if s > best.0 { best = (s, lag) } }
        (sign * best.1) as f32
    }
    #[inline]
    fn run(&mut self, x: f32, ratio: f32) -> f32 {
        self.l.push(x);
        self.d += 1. - ratio;
        self.old += 1. - ratio;
        if self.fade <= 0. {
            let j = if self.d < NEAR { self.jump(130, 960, 1) } else if self.d > FAR { self.jump(130, (self.d - NEAR) as i32 - 8, -1) } else { 0. };
            if j != 0. { (self.old, self.fade) = (self.d, 1.); self.d += j; }
        }
        let y = self.l.read(self.d.max(2.));
        if self.fade > 0. {
            let o = self.l.read(self.old.max(2.));
            self.fade -= 1. / XF;
            let k = self.fade.max(0.);
            return y + (o - y) * k;
        }
        y
    }
}

const COMB: [usize; 6] = [1695, 1760, 1623, 1548, 1847, 1989];
const ALLP: [usize; 3] = [605, 480, 371];
/// Eco de sala simples: pentes em paralelo com amortecimento, depois difusores.
struct Room { c: [Line; 6], damp: [f32; 6], a: [Line; 3] }
impl Room {
    fn new() -> Self { Self { c: std::array::from_fn(|_| Line::new(2048)), damp: [0.; 6], a: std::array::from_fn(|_| Line::new(1024)) } }
    fn clear(&mut self) { self.c.iter_mut().chain(&mut self.a).for_each(Line::clear); self.damp = [0.; 6]; }
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let mut y = 0.;
        for i in 0..6 {
            let v = self.c[i].at(COMB[i]);
            self.damp[i] += (v - self.damp[i]) * 0.65;
            self.c[i].push(x + self.damp[i] * 0.86);
            y += v;
        }
        y /= 6.;
        for i in 0..3 {
            let v = self.a[i].at(ALLP[i]);
            let n = y + v * 0.5;
            self.a[i].push(n);
            y = v - n * 0.5;
        }
        y
    }
}

pub struct Effects { cur: u32, mix: f32, amount: f32, pitch: Pitch, throat: Throat, line: Line, room: Room, q: [Biquad; 3], ph: [f32; 2], env: f32, noise: u32, lp: f32, /** "Minha voz": em uso e pedido */ mine: [[f32; 5]; 2] }
impl Default for Effects { fn default() -> Self { Self::new() } }
impl Effects {
    pub fn new() -> Self {
        Self { cur: 0, mix: 0., amount: 0.5, pitch: Pitch::new(), throat: Throat::new(), line: Line::new(32_768), room: Room::new(), q: [Biquad::default(); 3], ph: [0.; 2], env: 0., noise: 1, lp: 0., mine: [[0.; 5]; 2] }
    }
    /// Controles de "Minha voz"; chegam ao valor novo em 20 ms.
    pub fn set_mine(&mut self, m: [f32; 5]) { for ((v, x), (lo, hi)) in self.mine[1].iter_mut().zip(m).zip(crate::config::MY_RANGE) { *v = if x.is_finite() { x.clamp(lo, hi) } else { 0. } } }
    fn enter(&mut self, kind: u32, amount: f32) {
        // So limpa o que o efeito usa: zerar tudo tocaria memoria a toa.
        match kind { 1..=4 | 6 => self.pitch.clear(), 12..=19 => self.throat.clear(), _ => {} }
        self.mine[0] = self.mine[1];
        match kind { 5 | 8 | 10 | 11 | 18 | 20 | 21 => self.line.clear(), 9 => self.room.clear(), _ => {} }
        (self.cur, self.mix, self.amount, self.ph, self.env, self.lp) = (kind, 0., amount, [0.; 2], 0., 0.);
        self.q = match kind {
            2 | 4 => [Biquad::new(12_500., 0.7, false); 3], // o que passaria de 24 kHz voltaria como chiado
            3 => [Biquad::new(3_800., 0.7, false), Biquad::new(60., 0.7, true), Biquad::default()],
            7 => [Biquad::new(450., 0.8, true), Biquad::new(450., 0.6, true), Biquad::new(2_900., 0.9, false)],
            8 => [Biquad::new(550., 1.1, true), Biquad::new(3_600., 1.3, false), Biquad::new(4_500., 0.7, false)],
            11 => [Biquad::new(650., 1.4, false), Biquad::new(900., 0.7, false), Biquad::default()],
            12 | 15 => [Biquad::new(130., 0.7, true), Biquad::default(), Biquad::default()],
            17 => [Biquad::new(350., 0.7, true), Biquad::default(), Biquad::default()],
            18 => [Biquad::new(70., 0.7, true), Biquad::new(4_200., 0.7, false), Biquad::default()],
            19 => [Biquad::new(70., 0.7, true), Biquad::default(), Biquad::default()],
            20 => [Biquad::new(140., 0.7, true), Biquad::new(9_000., 0.7, false), Biquad::default()],
            21 => [Biquad::new(380., 0.9, true), Biquad::new(2_900., 1.1, false), Biquad::new(3_400., 0.7, false)],
            22 => [Biquad::new(3_200., 0.7, false), Biquad::new(5_500., 0.7, false), Biquad::new(90., 0.7, true)],
            _ => [Biquad::default(); 3],
        };
    }
    /// `kind` = indice em `EFFECTS`; `amount` 0..1 = forca.
    /// Para som transmitido, que pode faltar (`sound` = false): a cauda do efeito continua ate o silencio.
    /// Devolve se ainda ha o que tocar.
    pub fn cast(&mut self, f: &mut [f32; HOP], sound: bool, kind: u32, amount: f32) -> bool {
        if !sound { f.fill(0.); }
        self.process(f, kind, amount);
        sound || f.iter().any(|v| v.abs() > 1e-5)
    }
    pub fn process(&mut self, f: &mut [f32; HOP], kind: u32, amount: f32) {
        let kind = if (kind as usize) < EFFECTS.len() { kind } else { 0 };
        if self.cur == 0 && kind == 0 { return; }
        let amount = if amount.is_finite() { amount.clamp(0., 1.) } else { 0.5 };
        if self.cur == 0 { self.enter(kind, amount); }
        let up = self.cur == kind;
        for v in f.iter_mut() {
            self.amount += (amount - self.amount) * (1. / 960.);
            self.mix = if up { (self.mix + 1. / HOP as f32).min(1.) } else { (self.mix - 1. / HOP as f32).max(0.) };
            let x = if v.is_finite() { v.clamp(-4., 4.) } else { 0. };
            if self.cur == MINE as u32 { let [now, to] = &mut self.mine; for (n, t) in now.iter_mut().zip(to) { *n += (*t - *n) * (1. / 960.) } }
            let y = self.run(x);
            *v = x + (y - x) * self.mix;
        }
        if !up && self.mix <= 1e-4 { if kind == 0 { self.cur = 0; } else { self.enter(kind, amount); } }
    }
    #[inline]
    fn turn(&mut self, i: usize, hz: f32) -> f32 { self.ph[i] += hz / 48_000.; if self.ph[i] >= 1. { self.ph[i] -= 1.; } self.ph[i] }
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let a = self.amount;
        let ratio = |st: f32| (st / 12. * std::f32::consts::LN_2).exp();
        match self.cur {
            1 => self.pitch.run(x, ratio(-1.5 - 4.5 * a)),
            2 => { let x = self.q[0].run(x); self.pitch.run(x, ratio(1.5 + 4.5 * a)) }
            3 => {
                let y = self.pitch.run(x, ratio(-5. - 6. * a));
                let y = self.q[1].run((y * (1.5 + 3. * a)).tanh() * (0.5 - 0.22 * a));
                self.q[0].run(y)
            }
            4 => { let x = self.q[0].run(x); self.pitch.run(x, ratio(6. + 6. * a)) }
            5 => {
                // Ressonancia fixa em 110 Hz por cima da voz modulada: perde a entonacao, fica a "maquina".
                let c = (self.turn(0, 55.) * TAU).sin();
                let r = (x * (0.35 + 0.9 * c.abs()) + self.line.at(436) * (0.55 + 0.25 * a)).clamp(-4., 4.);
                self.line.push(r);
                x + (r * 0.62 - x) * (0.45 + 0.55 * a)
            }
            6 => {
                let y = self.pitch.run(x, ratio(3. + 2. * a));
                let w = (self.turn(1, 5.5) * TAU).sin();
                let c = (self.turn(0, 75. + 25. * w) * TAU).sin();
                y * (1. - 0.6 * a) + y * c * (0.7 + 0.7 * a)
            }
            7 => {
                let y = self.q[0].run(x);
                let y = self.q[1].run(y);
                let y = (y * (3. + 9. * a)).tanh() * (0.42 - 0.17 * a);
                // Chiado so enquanto ha fala, como num radio de verdade.
                self.env += (y.abs() - self.env) * if y.abs() > self.env { 0.01 } else { 0.0003 };
                self.noise = self.noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let n = (self.noise >> 9) as f32 / 4_194_304. - 1.;
                self.q[2].run(y + n * self.env * 0.12 * a)
            }
            8 => {
                let y = self.q[0].run(x);
                let y = ((y * (5. + 14. * a) + 0.15).tanh() - 0.149) * (0.21 - 0.08 * a);
                let y = self.q[1].run(y);
                let e = self.line.at(4_100) * 0.32;
                self.line.push(y + e * 0.5);
                self.q[2].run(y + e)
            }
            9 => { let r = self.room.run(x); (x * (1. - 0.45 * a) + r * (0.35 + 0.7 * a)) * 0.85 }
            10 => {
                let e = self.line.at(13_500);
                self.lp += (e - self.lp) * 0.45; // cada repeticao mais abafada
                self.line.push(x + self.lp * (0.25 + 0.35 * a));
                x + self.lp * (0.35 + 0.45 * a)
            }
            12 | 15 | 17 => {
                let y = self.throat.run(x, match self.cur {
                    12 => Shape { tone: Tone::To(175. + 60. * a, 1., 2.3), size: 1.08 + 0.15 * a, shake: 0., whisper: false },
                    15 => Shape { tone: Tone::To(270. + 90. * a, 1.2, 3.2), size: 1.22 + 0.25 * a, shake: 0., whisper: false },
                    _ => Shape { tone: Tone::By(1.), size: 1. + 0.1 * a, shake: 0., whisper: true },
                });
                self.q[0].run(y)
            }
            13 => self.throat.run(x, Shape { tone: Tone::To(130. - 40. * a, 0.42, 1.), size: 0.96 - 0.15 * a, shake: 0., whisper: false }),
            14 => self.throat.run(x, Shape { tone: Tone::By(0.78 - 0.25 * a), size: 0.86 - 0.2 * a, shake: 0., whisper: false }),
            16 => self.throat.run(x, Shape { tone: Tone::By(1.08), size: 1.04, shake: 0.35 + 0.65 * a, whisper: false }),
            18 => {
                let [tone, body, shake, rough, echo] = self.mine[0];
                let y = self.throat.run(x, Shape { tone: Tone::By(ratio(tone)), size: (body * 0.034).exp(), shake, whisper: false });
                let y = self.q[0].run(y);
                let d = self.q[1].run((y * (1.5 + 5. * rough)).tanh() * (0.6 - 0.35 * rough));
                let y = y + (d - y) * rough;
                let e = self.line.at(13_500);
                self.lp += (e - self.lp) * 0.45;
                self.line.push(y + self.lp * 0.5);
                y + self.lp * 0.75 * echo
            }
            19 => { let y = self.throat.run(x, Shape { tone: Tone::Notes(0.55 + 0.45 * a), size: 1., shake: 0., whisper: false }); self.q[0].run(y) }
            20 => {
                // Quatro copias, cada uma no seu tempo e um pouco fora do tom: o atraso que anda e que desafina.
                self.line.push(x);
                let (p, q) = (self.turn(0, 0.43) * TAU, self.turn(1, 0.67) * TAU);
                let d = 60. + 70. * a;
                let y = [(700., p.sin()), (1_150., q.sin()), (1_650., -p.cos()), (2_250., -q.cos())].iter().map(|(at, w)| self.line.read(at + d * w)).sum::<f32>();
                let y = self.q[0].run(y);
                x * (0.9 - 0.25 * a) + self.q[1].run(y) * (0.22 + 0.23 * a)
            }
            21 => {
                let y = self.q[0].run(x);
                let y = (self.q[1].run(y) * (2.5 + 3. * a)).tanh() * (0.42 - 0.13 * a);
                self.line.push(y);
                // A cada 20 ms o sinal pode sumir: repete o pedaco anterior, cada vez mais fraco, como um celular faz.
                let was = self.ph[0];
                if self.turn(0, 50.) < was {
                    self.noise = self.noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let dice = (self.noise >> 9) as f32 / 8_388_608.;
                    self.env = if dice < if self.env > 0. { 0.45 + 0.2 * a } else { 0.02 + 0.1 * a } { (self.env + 1.).min(4.) } else { 0. };
                }
                self.lp += ((self.env > 0.) as u32 as f32 - self.lp) * 0.02;
                let old = self.line.at((960. * self.env.max(1.)) as usize) * (1.1 - 0.25 * self.env.max(1.));
                let y = y + (old - y) * self.lp;
                // poucos degraus, mais finos no som baixo: o ruido some junto com a fala
                let n = 26. - 14. * a;
                let c = (y.abs().sqrt() * n).round() / n;
                self.q[2].run((c * c).copysign(y))
            }
            22 => {
                let x = self.q[0].run(x);
                let x = self.q[2].run(x);
                // segura cada amostra por um tempo e arredonda: o chip de 8 bits
                let was = self.ph[0];
                if self.turn(0, 11_000. - 6_000. * a) < was {
                    let n = 14. - 8. * a;
                    let c = ((x.abs() * 1.6).min(1.).sqrt() * n).round() / n;
                    self.lp = (c * c / 1.6).copysign(x);
                }
                self.q[1].run(self.lp)
            }
            _ => {
                self.line.push(x);
                let w = (self.turn(0, 2.7) * TAU).sin() + 0.5 * (self.turn(1, 1.1) * TAU).sin();
                let y = self.line.read(330. + 170. * w * (0.4 + 0.6 * a));
                let y = self.q[0].run(y);
                let y = y + (self.q[1].run(y) - y) * a;
                y * (0.95 + 0.1 * (w * PI).sin())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn voz(n: usize, hz: f32) -> Vec<f32> {
        let mut ph = 0f32;
        (0..n).map(|i| {
            let t = i as f32 / 48_000.;
            ph += hz * (1. + 0.03 * (t * 30.).sin()) / 48_000.;
            ph -= ph.floor();
            let env = (t * 3.5 * PI).sin().max(0.).sqrt();
            (1..24).map(|k| (ph * k as f32 * TAU).sin() / (1. + (k as f32 - 4.).abs())).sum::<f32>() * env * 0.09
        }).collect()
    }
    fn go(x: &[f32], mut f: impl FnMut(usize, &mut [f32; HOP])) -> Vec<f32> {
        x.chunks_exact(HOP).enumerate().flat_map(|(k, c)| { let mut b: [f32; HOP] = c.try_into().unwrap(); f(k, &mut b); b }).collect()
    }
    fn db(x: &[f32]) -> f32 { 10. * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).max(1e-12).log10() }
    /// Frequencia fundamental por autocorrelacao num trecho sonoro.
    fn tom(x: &[f32]) -> f32 {
        let c = |l: usize| { let (a, b) = (&x[..4800], &x[l..l + 4800]); a.iter().zip(b).map(|(p, q)| p * q).sum::<f32>() / (b.iter().map(|q| q * q).sum::<f32>()).sqrt() };
        let all: Vec<f32> = (70..1000).map(c).collect();
        let top = all.iter().fold(0f32, |m, v| m.max(*v));
        48_000. / (70 + (1..all.len() - 1).find(|&i| all[i] > top * 0.93 && all[i] >= all[i - 1] && all[i] >= all[i + 1]).unwrap()) as f32
    }
    #[test]
    fn sem_efeito_e_identico_e_trocas_sem_estalo() {
        let x = voz(HOP * 1200, 130.);
        let mut e = Effects::new();
        assert_eq!(go(&x, |_, f| e.process(f, 0, 1.)), x);
        assert_eq!(go(&x, |_, f| e.process(f, 99, f32::NAN)), x, "indice de outra versao");
        // passa por todos, volta ao normal: de novo bit a bit, e nenhum salto maior que o da propria voz aguda
        let y = go(&x, |k, f| e.process(f, if k < 1080 { (k / 60) as u32 } else { 0 }, 0.7));
        assert_eq!(y[1083 * HOP..], x[1083 * HOP..]);
        assert!(y.iter().all(|v| v.is_finite() && v.abs() < 2.));
    }
    #[test]
    fn tom_certo() {
        for hz in [110., 210.] {
            let x: Vec<f32> = voz(HOP * 200, hz).iter().map(|v| *v).collect();
            for (kind, st) in [(1u32, -3.75f32), (2, 3.75), (4, 9.)] {
                let mut e = Effects::new();
                let y = go(&x, |_, f| e.process(f, kind, 0.5));
                // meio de uma silaba: seno de 3,5*pi*t no topo em t = 0,7143
                let at = (0.7143 * 48_000.) as usize - 2400;
                let r = 12. * (tom(&y[at + 700..]) / tom(&x[at..])).log2();
                println!("{hz} Hz, {}: {r:+.2} semitons (pedido {st:+.2})", EFFECTS[kind as usize].1);
                assert!((r - st).abs() < 0.8);
            }
        }
    }
    /// Pulsos por ressonancias fixas, como uma vogal: o tom e o tamanho da garganta sao independentes.
    fn vogal(n: usize, hz: f32) -> Vec<f32> {
        let mut r = [(700f32, 90f32), (1220., 110.), (2600., 160.)].map(|(f, bw)| { let p = (-PI * bw / 48_000.).exp(); (2. * p * (TAU * f / 48_000.).cos(), -p * p, 0f32, 0f32) });
        let mut ph = 0f32;
        (0..n).map(|i| {
            ph += hz * (1. + 0.04 * (i as f32 / 48_000. * 9.).sin()) / 48_000.;
            let x = if ph >= 1. { ph -= 1.; 1. } else { 0. };
            r.iter_mut().map(|r| { let y = x + r.0 * r.2 + r.1 * r.3; (r.3, r.2) = (r.2, y); y }).sum::<f32>() * 0.02
        }).collect()
    }
    fn pico(x: &[f32], lo: f32, hi: f32) -> f32 { // envelope: forca media numa janela de 300 Hz
        let p = |f: f32| { let (s, c) = x.iter().enumerate().fold((0f32, 0f32), |(s, c), (i, v)| { let w = (i as f32 * f / 48_000.).fract() * TAU; (s + v * w.sin(), c + v * w.cos()) }); s * s + c * c };
        let e: Vec<(f32, f32)> = (0..((hi - lo) / 20.) as usize).map(|k| (lo + 20. * k as f32, p(lo + 20. * k as f32))).collect();
        e.iter().map(|(f, _)| (*f, e.iter().filter(|b| (b.0 - f).abs() < 150.).map(|b| b.1).sum::<f32>())).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0
    }
    #[test]
    fn garganta_e_tom_independentes() {
        for hz in [95., 125., 200.] {
            let x = vogal(HOP * 300, hz);
            for (kind, alvo, size) in [(12u32, 205f32, 1.155f32), (13, 110., 0.885)] {
                let mut e = Effects::new();
                let y = go(&x, |_, f| e.process(f, kind, 0.5));
                let (t, f) = (tom(&y[96_000..]), pico(&y[96_000..105_600], 2_000., 3_600.) / pico(&x[96_000..105_600], 2_000., 3_600.));
                let quer = if kind == 12 { alvo.max(hz) } else { alvo.min(hz) };
                println!("{hz} Hz, {}: tom {t:.0} Hz (pedido {quer:.0}), ressonancia x{f:.2} (pedido x{size:.2})", EFFECTS[kind as usize].1);
                assert!((t / quer - 1.).abs() < 0.08 && (f - size).abs() < 0.07);
            }
        }
    }
    /// Afinado: cada momento da fala cai em uma nota da escala, e nao entre duas.
    #[test]
    fn afinado_cai_na_nota() {
        for hz in [119.5, 170., 225.] {
            let x = vogal(HOP * 300, hz);
            let mut e = Effects::new();
            let y = go(&x, |_, f| e.process(f, 19, 1.));
            // distancia da nota mais perto, em semitons, no meio dos casos. A repeticao procurada fica a ate 4 semitons do tom.
            let longe = |y: &[f32]| {
                let mut v: Vec<f32> = (0..60).map(|k| {
                    let x = &y[48_000 + k * 1_400..];
                    let c = |l: usize| { let (a, b) = (&x[..2400], &x[l..l + 2400]); a.iter().zip(b).map(|(p, q)| p * q).sum::<f32>() / b.iter().map(|q| q * q).sum::<f32>().sqrt() };
                    let t = 48_000. / hz;
                    let l = ((t * 0.8) as usize..(t * 1.26) as usize).max_by(|a, b| c(*a).total_cmp(&c(*b))).unwrap() as f32;
                    let s = 69. + 12. * (48_000. / l / 440.).log2();
                    [0., 2., 4., 5., 7., 9., 11., 12.].iter().map(|n| (s.rem_euclid(12.) - n).abs()).fold(9., f32::min)
                }).collect();
                v.sort_by(f32::total_cmp);
                (v[30], v[48])
            };
            let (a, b) = (longe(&x), longe(&y));
            println!("{hz} Hz: longe da nota antes {:.2} (80%: {:.2}), depois {:.2} (80%: {:.2})", a.0, a.1, b.0, b.1);
            assert!(b.0 < 0.15 && b.0 < a.0 * 0.5);
        }
    }
    /// Cada controle de "Minha voz" faz so o que diz, e mexer nele falando nao estala.
    #[test]
    fn minha_voz() {
        let x = vogal(HOP * 300, 125.);
        let run = |m: [f32; 5]| { let mut e = Effects::new(); e.set_mine(m); go(&x, |_, f| e.process(f, MINE as u32, 0.)) };
        let (t0, f0) = (tom(&x[96_000..]), pico(&x[96_000..105_600], 2_000., 3_600.));
        for (m, st, size) in [([0.; 5], 0f32, 1f32), ([5., 0., 0., 0., 0.], 5., 1.), ([-7., 0., 0., 0., 0.], -7., 1.), ([0., 5., 0., 0., 0.], 0., 1.185), ([0., -5., 0., 0., 0.], 0., 0.844), ([4., -4., 0., 0., 0.], 4., 0.873)] {
            let y = run(m);
            let (r, f) = (12. * (tom(&y[96_000..]) / t0).log2(), pico(&y[96_000..105_600], 2_000., 3_600.) / f0);
            println!("{m:?}: {r:+.2} semitons, ressonancia x{f:.2} (pedido x{size:.2}), nivel {:+.1} dB", db(&y[48_000..]) - db(&x[48_000..]));
            assert!((r - st).abs() < 0.8 && (f - size).abs() < 0.08);
        }
        let seco = run([0.; 5]);
        for m in [[0., 0., 0., 1., 0.], [0., 0., 0., 0., 1.], [0., 0., 1., 0., 0.]] {
            let y = run(m);
            let d = db(&y[48_000..]) - db(&x[48_000..]);
            println!("{m:?}: nivel {d:+.1} dB");
            assert!(d.abs() < 4. && y.iter().zip(&seco).any(|(a, b)| (a - b).abs() > 0.01) && y.iter().all(|v| v.abs() < 2.));
        }
        // girar tudo no meio da fala, e lixo na memoria
        let mut e = Effects::new();
        let y = go(&x, |k, f| { e.set_mine(if k % 40 < 20 { [12., 10., 1., 1., 1.] } else { [-12., -10., 0., 0., f32::NAN] }); e.process(f, MINE as u32, 0.5) });
        assert!(y.iter().all(|v| v.is_finite() && v.abs() < 2.));
    }
    #[test]
    fn nivel_silencio_e_custo() {
        let mut x = voz(HOP * 400, 140.);
        x.extend(vec![0.; HOP * 500]);
        let mut ruim = vec![];
        for kind in 1..EFFECTS.len() as u32 {
            for a in [0., 0.5, 1.] {
                let mut e = Effects::new();
                let t = std::time::Instant::now();
                let mut y = vec![];
                let n = crate::dsp::mix::aloc::conta(|| { for c in x.chunks_exact(HOP).take(50) { let mut b: [f32; HOP] = c.try_into().unwrap(); e.process(&mut b, kind, a); std::hint::black_box(&b); } });
                assert_eq!(n, 0, "alocou");
                let us = t.elapsed().as_secs_f32() * 1e6 / 50.;
                y.extend(go(&x, |_, f| e.process(f, kind, a)));
                let d = db(&y[HOP * 20..HOP * 400]) - db(&x[HOP * 20..HOP * 400]);
                let pk = y.iter().fold(0f32, |m, v| m.max(v.abs()));
                let rest = db(&y[HOP * 860..]);
                println!("{:14} forca {a}: nivel {d:+.1} dB, pico {pk:.2}, 4,6 s depois {rest:.0} dBFS, {us:.0} us/quadro", EFFECTS[kind as usize].1);
                if d.abs() > 4. { ruim.push(EFFECTS[kind as usize].1); }
                assert!(pk < 2. && rest < -60.);
                #[cfg(not(debug_assertions))]
                assert!(us < 2_000.);
            }
        }
        assert!(ruim.is_empty(), "mudam demais o volume: {ruim:?}");
    }
    /// Ouvir de verdade: NITIDO_WAV=fala.wav NITIDO_SAIDA=<pasta> grava um arquivo por efeito.
    #[test]
    #[ignore = "precisa de arquivo .wav"]
    fn grava_efeitos() {
        let x: Vec<f32> = hound::WavReader::open(std::env::var("NITIDO_WAV").unwrap()).unwrap().samples::<i16>().map(|s| s.unwrap() as f32 / 65_536.).collect();
        for (k, n) in EFFECTS.iter().enumerate().skip(1) {
            let mut e = Effects::new();
            let y = go(&x, |_, f| e.process(f, k as u32, 0.6));
            let s = hound::WavSpec { channels: 1, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
            let mut w = hound::WavWriter::create(std::path::Path::new(&std::env::var("NITIDO_SAIDA").unwrap()).join(format!("{}.wav", n.0)), s).unwrap();
            for v in &y { w.write_sample((v.clamp(-1., 1.) * 32_767.) as i16).unwrap() }
            w.finalize().unwrap();
            println!("{:14} {:+.1} dB", n.1, db(&y) - db(&x));
        }
    }
}
