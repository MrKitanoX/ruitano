//! Os sons prontos: feitos por conta, aqui mesmo. Nao ha gravacao de ninguem, entao nao ha licenca para respeitar nem
//! arquivo para baixar. Mono, 48 kHz. So roda quando a pessoa pede, fora da thread de audio.
use super::efeitos::Biquad;
use std::f32::consts::TAU;

const R: f32 = 48_000.;
/// (nome, categoria, som de fundo?, como fazer)
pub const SOUNDS: [(&str, &str, bool, fn() -> Vec<f32>); 10] = [
    ("Buzina", "Memes", false, horn), ("Ba dum tss", "Memes", false, joke), ("Trombone triste", "Memes", false, sad),
    ("Grilos", "Memes", false, crickets), ("Palmas", "Memes", false, claps), ("Suspense", "Memes", false, drama),
    ("Acertou", "Jogo", false, right), ("Errou", "Jogo", false, wrong), ("Moeda", "Jogo", false, coin),
    ("Chuva", "Fundo", true, rain),
];
struct Dice(u32);
impl Dice {
    fn next(&mut self) -> f32 { self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (self.0 >> 9) as f32 / 4_194_304. - 1. }
}
fn blank(secs: f32) -> Vec<f32> { vec![0.; (secs * R) as usize] }
/// Dente de serra ate `top` Hz, somando harmonicos: nada dobra por cima de 24 kHz.
fn saw(ph: f32, hz: f32, top: f32) -> f32 { (1..=((top / hz) as usize).clamp(1, 40)).map(|k| (ph * k as f32 * TAU).sin() / k as f32).sum::<f32>() * 0.6 }
/// Sobe em `a` segundos e, no fim de `len`, desce em `r`.
fn gate(t: f32, len: f32, a: f32, r: f32) -> f32 { (t / a).min(1.).min((len - t) / r).max(0.) }
/// Poe um pedaco em cima do que ja existe, a partir de `at` segundos.
fn lay(out: &mut [f32], at: f32, len: f32, mut f: impl FnMut(f32) -> f32) {
    let from = (at * R) as usize;
    for i in 0..(len * R) as usize { if let Some(o) = out.get_mut(from + i) { *o += f(i as f32 / R) } }
}
/// Nivel de saida: pico em -2 dB.
fn level(mut x: Vec<f32>) -> Vec<f32> {
    let top = x.iter().fold(1e-6f32, |m, v| m.max(v.abs()));
    for v in &mut x { *v *= 0.8 / top; }
    x
}
fn horn() -> Vec<f32> {
    let mut y = blank(2.3);
    let mut body = [Biquad::new(300., 0.7, true), Biquad::new(5_500., 0.8, false)];
    for (at, len) in [(0., 0.14), (0.2, 0.14), (0.4, 0.14), (0.6, 1.5)] {
        let mut ph = [0f32; 4];
        lay(&mut y, at, len, |t| {
            // as trompas sao a gas: a nota chega um pouco baixa e cai quando o gas acaba
            let bend = 1. - 0.06 * (-t * 45.).exp() - if len > 1. { 0.1 * ((t - 1.05) / 0.45).max(0.) } else { 0. };
            let v: f32 = ph.iter_mut().zip([415.3, 418.5, 523.3, 622.3]).map(|(p, hz)| { let hz = hz * bend; *p = (*p + hz / R).fract(); saw(*p, hz, 9_000.) }).sum();
            (v * 1.4).tanh() * gate(t, len, 0.008, 0.05)
        });
    }
    for v in &mut y { let a = body[0].run(*v); *v = body[1].run(a); }
    level(y)
}
fn drum(y: &mut [f32], at: f32, hz: f32, d: &mut Dice) {
    let (mut ph, mut lp) = (0f32, Biquad::new(3_000., 0.7, false));
    lay(y, at, 0.35, |t| {
        ph += hz * (1. + 1.2 * (-t * 38.).exp()) / R;
        (ph * TAU).sin() * (-t * 13.).exp() * 0.9 + lp.run(d.next()) * (-t * 90.).exp() * 0.5
    });
}
fn cymbal(y: &mut [f32], at: f32, len: f32, d: &mut Dice) {
    let mut hp = [Biquad::new(5_200., 0.8, true), Biquad::new(5_200., 0.8, true)];
    lay(y, at, len, |t| {
        let ring: f32 = [3_170., 4_270., 5_330., 6_790., 8_210., 9_830.].iter().map(|f| (t * f * TAU).sin().signum()).sum::<f32>() * 0.07;
        let v = hp[0].run(d.next() * 0.55 + ring);
        hp[1].run(v) * (0.8 * (-t * 5.).exp() + 0.35 * (-t * 22.).exp()) * gate(t, len, 0.001, 0.1)
    });
}
fn joke() -> Vec<f32> {
    let (mut y, mut d) = (blank(1.9), Dice(7));
    drum(&mut y, 0.02, 185., &mut d);
    drum(&mut y, 0.22, 120., &mut d);
    drum(&mut y, 0.5, 70., &mut d);
    cymbal(&mut y, 0.5, 1.35, &mut d);
    level(y)
}
fn sad() -> Vec<f32> {
    let mut y = blank(3.4);
    for (at, len, hz) in [(0., 0.42, 233.1), (0.5, 0.42, 220.), (1., 0.42, 207.7), (1.5, 1.8, 196.)] {
        let (mut ph, last) = (0f32, len > 1.);
        // a surdina abre e fecha: "ua, ua"
        let (mut lp, mut n) = (Biquad::new(900., 2.2, false), 0u32);
        lay(&mut y, at, len, |t| {
            let shake = if last { 1. + 0.025 * (t * 5.5 * TAU).sin() * (t * 1.5).min(1.) - 0.05 * (t / len) } else { 1. - 0.02 * (t / len) };
            ph = (ph + hz * shake / R).fract();
            if n % 64 == 0 {
                let open = if last { 0.5 + 0.5 * (t * 5.5 * TAU).sin() } else { (t / len * std::f32::consts::PI).sin() };
                let z = std::mem::take(&mut lp.z);
                lp = Biquad::new(450. + 1_500. * open, 1.8, false);
                lp.z = z;
            }
            n += 1;
            lp.run(saw(ph, hz, 6_000.)) * gate(t, len, 0.03, if last { 0.5 } else { 0.08 })
        });
    }
    level(y)
}
fn crickets() -> Vec<f32> {
    let mut y = blank(4.5);
    for (first, every, hz, vol) in [(0.1, 0.62, 4_350., 1.), (0.36, 0.71, 4_720., 0.45), (0.2, 0.93, 3_980., 0.3)] {
        let mut at = first;
        while at < 4.1 {
            for k in 0..3 { lay(&mut y, at + k as f32 * 0.062, 0.045, |t| (t * hz * TAU).sin() * (t / 0.045 * std::f32::consts::PI).sin().powi(2) * (0.8 + 0.2 * (t * 260. * TAU).sin()) * vol); }
            at += every;
        }
    }
    for v in &mut y { *v *= 0.5; }
    level(y)
}
fn claps() -> Vec<f32> {
    let (mut y, mut d) = (blank(4.), Dice(99));
    // muita gente, cada um no seu ritmo e com a sua mao
    for _ in 0..46 {
        let (tone, pace, vol) = (1_250. + 650. * d.next(), 0.21 + 0.05 * d.next(), 0.55 + 0.45 * d.next().abs());
        let mut at = 0.25 * d.next().abs();
        while at < 3.7 {
            let swell = (at / 0.5).min(1.) * ((3.9 - at) / 1.5).clamp(0., 1.);
            let (mut a, mut b) = (Biquad::new(tone, 1.6, false), Biquad::new(tone * 0.7, 0.9, true));
            lay(&mut y, at, 0.05, |t| { let v = a.run(d.next()); b.run(v) * (-t * 120.).exp() * vol * swell });
            at += pace * (1. + 0.12 * d.next());
        }
    }
    level(y)
}
fn drama() -> Vec<f32> {
    let mut y = blank(4.2);
    for (at, len, root) in [(0., 0.4, 65.4f32), (0.48, 0.4, 65.4), (0.96, 3.1, 51.9)] {
        let mut ph = [0f32; 5];
        let mut lp = Biquad::new(2_600., 0.8, false);
        lay(&mut y, at, len, |t| {
            // acorde menor com o tritono, como nos filmes antigos
            let v: f32 = ph.iter_mut().zip([1., 2., 2.378, 2.828, 4.02]).map(|(p, m)| { let hz = root * m * (1. + 0.004 * (t * 6. * TAU).sin()); *p = (*p + hz / R).fract(); saw(*p, hz, 5_000.) }).sum();
            let hit = (t * 55. * TAU * (1. + (-t * 30.).exp())).sin() * (-t * 7.).exp() * 2.;
            lp.run((v * 0.7 + hit).tanh()) * gate(t, len, 0.01, if len > 1. { 2.2 } else { 0.06 })
        });
    }
    level(y)
}
fn bell(y: &mut [f32], at: f32, hz: f32, len: f32) {
    lay(y, at, len, |t| [(1., 1., 4.), (2.76, 0.35, 8.), (5.4, 0.18, 14.)].iter().map(|(m, a, d)| (t * hz * m * TAU).sin() * a * (-t * d).exp()).sum::<f32>() * gate(t, len, 0.002, 0.08));
}
fn right() -> Vec<f32> { let mut y = blank(1.4); bell(&mut y, 0., 1_046.5, 1.); bell(&mut y, 0.13, 1_318.5, 1.1); bell(&mut y, 0.26, 1_568., 1.1); level(y) }
fn wrong() -> Vec<f32> {
    let mut y = blank(0.95);
    let mut ph = [0f32; 2];
    lay(&mut y, 0., 0.85, |t| { let v: f32 = ph.iter_mut().zip([110., 116.5]).map(|(p, hz)| { *p = (*p + hz / R).fract(); saw(*p, hz, 3_800.) }).sum(); (v * 2.).tanh() * gate(t, 0.85, 0.005, 0.05) });
    level(y)
}
/// Onda quadrada de videogame, tambem sem dobrar.
fn square(ph: f32, hz: f32) -> f32 { (0..12).map(|k| (2 * k + 1) as f32).filter(|k| k * hz < 15_000.).map(|k| (ph * k * TAU).sin() / k).sum() }
fn coin() -> Vec<f32> {
    let mut y = blank(0.75);
    lay(&mut y, 0., 0.08, |t| square(t * 987.8, 987.8) * gate(t, 0.08, 0.002, 0.004));
    lay(&mut y, 0.08, 0.65, |t| square(t * 1_318.5, 1_318.5) * (-t * 5.5).exp() * gate(t, 0.65, 0.002, 0.1));
    level(y)
}
fn rain() -> Vec<f32> {
    const LEN: f32 = 12.;
    const JOIN: f32 = 1.5;
    let (mut d, mut y) = (Dice(5), blank(LEN + JOIN));
    let mut f = [Biquad::new(400., 0.7, true), Biquad::new(7_000., 0.6, false), Biquad::new(900., 0.5, false)];
    for v in &mut y { let n = d.next(); let a = f[0].run(n); *v = f[1].run(a) * 0.16 + f[2].run(n) * 0.14; }
    for _ in 0..700 {
        let (at, hz, vol) = ((d.next() * 0.5 + 0.5) * (LEN + JOIN - 0.05), 2_400. + 1_800. * d.next(), 0.1 * d.next().abs().powi(2) + 0.015);
        lay(&mut y, at, 0.03, |t| (t * hz * (1. + 6. * t) * TAU).sin() * (-t * 190.).exp() * vol * (t / 0.001).min(1.));
    }
    // o fim passa para o comeco: ao repetir, nao se ouve a emenda
    let n = (JOIN * R) as usize;
    let tail = y.split_off((LEN * R) as usize);
    for i in 0..n { let k = (i as f32 / n as f32 * std::f32::consts::FRAC_PI_2).sin_cos(); y[i] = y[i] * k.0 + tail[i] * k.1; }
    level(y)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Todos soam, nenhum estoura, estala no comeco ou no fim, nem deixa um lado puxado.
    #[test]
    fn sons_prontos() {
        for (name, _, back, f) in SOUNDS {
            let y = f();
            let rms = (y.iter().map(|v| v * v).sum::<f32>() / y.len() as f32).sqrt();
            let mean = y.iter().sum::<f32>() / y.len() as f32;
            println!("{name}: {:.1} s, media {:.1} dB, desvio {mean:.4}", y.len() as f32 / R, 20. * rms.log10());
            assert!(y.iter().all(|v| v.is_finite() && v.abs() <= 0.801) && rms > 0.02 && mean.abs() < 0.01, "{name}");
            if back { let n = y.len(); assert!((y[0] - y[n - 1]).abs() < 0.3, "{name}: a volta nao estala"); } else { assert!(y[0].abs() < 0.05 && y[y.len() - 1].abs() < 0.03, "{name}: pontas"); }
        }
    }
    /// Para ouvir: NITIDO_SAIDA=<pasta>.
    #[test]
    #[ignore = "grava arquivos em NITIDO_SAIDA"]
    fn grava_prontos() {
        for (name, _, _, f) in SOUNDS {
            let mut w = hound::WavWriter::create(std::path::Path::new(&std::env::var("NITIDO_SAIDA").unwrap()).join(format!("{name}.wav")), hound::WavSpec { channels: 1, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }).unwrap();
            for v in f() { w.write_sample((v * 32_767.) as i16).unwrap() }
            w.finalize().unwrap();
        }
    }
}
