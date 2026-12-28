//! "P e S mais suaves": segura o sopro do P e do B no microfone e o chiado do S. Entra depois do filtro de ruido e
//! antes do timbre. Sem atraso. So age enquanto o som estoura: nas vogais a voz passa quase igual, e desligado passa
//! bit a bit. Nao aloca.
use crate::HOP;
use std::f32::consts::TAU;

/// Corte maximo: o que sobra dos graves do sopro (duas passadas) e dos agudos do chiado.
const BLOW: f32 = 0.95;
const HISS: f32 = 0.68;
/// Abaixo disto (energia, -52 dBFS) nao ha fala: fica parado.
const QUIET: f32 = 6e-6;

#[derive(Default)]
struct One { k: f32, y: f32 }
impl One {
    fn new(hz: f32) -> Self { Self { k: 1. - (-TAU * hz / 48_000.).exp(), y: 0. } }
    #[inline]
    fn low(&mut self, x: f32) -> f32 { self.y += (x - self.y) * self.k; self.y }
}
pub struct Soft {
    /// separa o sopro (abaixo de ~70 Hz) para medir, e o que se tira dele
    feel: [One; 2], cut: [One; 2],
    /// separa o chiado (acima de ~5 kHz)
    hiss: [One; 2], shelf: One,
    e: [f32; 3], // energia: sopro, chiado, tudo
    blow: f32, ess: f32, mix: f32,
}
impl Default for Soft { fn default() -> Self { Self::new() } }
impl Soft {
    pub fn new() -> Self {
        Self { feel: [One::new(70.), One::new(70.)], cut: [One::new(130.), One::new(130.)], hiss: [One::new(5000.), One::new(5000.)], shelf: One::new(4200.), e: [0.; 3], blow: 0., ess: 0., mix: 0. }
    }
    pub fn process(&mut self, f: &mut [f32; HOP], on: bool) {
        let goal = on as u32 as f32;
        if !on && self.mix == 0. { return }
        for v in f.iter_mut() {
            self.mix += (goal - self.mix) * (1. / 960.); // 20 ms: ligar e desligar nao estala
            let x = *v;
            let low = { let a = self.feel[0].low(x); self.feel[1].low(a) };
            let high = { let a = x - self.hiss[0].low(x); a - self.hiss[1].low(a) };
            // sobe em ~2 ms e desce em ~15 ms: pega o estouro logo no comeco e nao ondula dentro de um ciclo
            for (e, s) in self.e.iter_mut().zip([low, high, x]) { let p = s * s; *e += (p - *e) * if p > *e { 0.01 } else { 0.0014 }; }
            let all = self.e[2].max(1e-12);
            let live = self.e[2] > QUIET;
            // Numa vogal grave o sopro e menos de 1/5 da energia; num P ele e quase tudo. O S e quase so agudo, mas
            // estes filtros simples deixam passar so uns 20% da energia dele; de uma vogal, menos de 3%.
            let blow = if live { ((self.e[0] / all - 0.3) / 0.3).clamp(0., 1.) * BLOW } else { 0. };
            let ess = if live { ((self.e[1] / all - 0.07) / 0.1).clamp(0., 1.) * HISS } else { 0. };
            self.blow += (blow - self.blow) * if blow > self.blow { 1. / 96. } else { 1. / 1920. };
            self.ess += (ess - self.ess) * if ess > self.ess { 1. / 96. } else { 1. / 1440. };
            let mut y = x;
            for c in &mut self.cut { y -= c.low(y) * self.blow; }
            y -= (y - self.shelf.low(y)) * self.ess;
            *v = x + (y - x) * self.mix;
        }
        if !on && self.mix < 1e-3 { *self = Self::new(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::denoise::level_db;
    fn run(x: &[f32], on: bool) -> Vec<f32> { let mut s = Soft::new(); x.chunks_exact(HOP).flat_map(|c| { let mut b: [f32; HOP] = c.try_into().unwrap(); s.process(&mut b, on); b }).collect() }
    fn vowel(hz: f32) -> Vec<f32> { (0..48_000).map(|i| (1..24).map(|k| (i as f32 / 48_000. * hz * k as f32 * TAU).sin() / (k as f32).powf(1.2)).sum::<f32>() * 0.1).collect() }
    #[test]
    fn so_mexe_no_estouro() {
        for hz in [95., 130., 220.] {
            let v = vowel(hz);
            assert_eq!(run(&v, false), v, "desligado passa bit a bit");
            let y = run(&v, true);
            let d = level_db(&y[9600..]) - level_db(&v[9600..]);
            println!("vogal em {hz} Hz: {d:+.2} dB");
            assert!(d.abs() < 0.5);
        }
        // sopro de um P: 35 Hz, forte
        let p: Vec<f32> = (0..48_000).map(|i| (i as f32 / 48_000. * 35. * TAU).sin() * 0.5).collect();
        // S: ruido so nos agudos
        let (mut r, mut a, mut b) = (7u32, One::new(6000.), One::new(6000.));
        let s: Vec<f32> = (0..48_000).map(|_| { r = r.wrapping_mul(1664525).wrapping_add(1013904223); let x = (r >> 8) as f32 / (1 << 23) as f32 - 1.; let y = x - a.low(x); (y - b.low(y)) * 0.25 }).collect();
        let cut = |x: &[f32]| level_db(&run(x, true)[2400..]) - level_db(&x[2400..]);
        println!("sopro {:+.1} dB, chiado {:+.1} dB", cut(&p), cut(&s));
        assert!(cut(&p) < -9. && (-11. ..-4.).contains(&cut(&s)));
        // sem estalo ao ligar no meio, e sem mexer em silencio
        let mut z = Soft::new();
        let mut f = [0f32; HOP];
        z.process(&mut f, true);
        assert_eq!(f, [0.; HOP]);
    }
}
