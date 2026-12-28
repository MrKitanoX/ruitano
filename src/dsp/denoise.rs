use crate::HOP;
use df::nativo::Dfn3;
/// Atraso fixo do filtro, em amostras (30 ms). Vale em `process` e em `bypass`.
pub const LATENCY: usize = 3 * HOP;
/// Quadros que o modelo roda, calado, antes de entrar no som depois de acordar ou de falhar.
const WARM: u32 = 30;
/// Quadros em intensidade 0 / bypass antes de parar de rodar o modelo (1 s: mexer no controle nao o derruba).
const IDLE: u32 = 100;
/// Suavizacao da intensidade (15 ms) e do conserto de saltos (2 ms), por amostra.
const GLIDE: f32 = 1.0 / (0.015 * 48_000.0);
const DECLICK: f32 = 1.0 - 1.0 / (0.002 * 48_000.0);
/// Teto da entrada (+6 dBFS). Acima de `JUNK` nao e voz estourada, e lixo de driver: vira silencio.
const MAX_IN: f32 = 2.0;
const JUNK: f32 = 16.0;
/// DeepFilterNet3 com TODOS os estagios sempre ligados. Os limiares padrao da biblioteca pulam
/// estagios em trechos ruidosos e engolem a voz (STOI 0,892 contra 0,979 medido). Nao voltar atras.
/// `Dfn3` e a versao sem o tract, que so tem esse modo: equivale a `with_thresholds(-100, 100, 100)`.
///
/// O modelo sempre filtra por inteiro; a intensidade e a mistura com o som original atrasado do
/// mesmo tanto, por amostra. E a mesma conta do `atten_lim` da biblioteca, mas sem degrau entre
/// quadros e sem o furo dela em 0 dB (la o som sai 30 ms adiantado).
pub struct Denoiser {
    tail: Tail,
    m: Dfn3,
    /// Ultimos 3 quadros de entrada: o som original alinhado com a saida do modelo.
    hist: [[f32; HOP]; 3],
    at: usize,
    /// Fracao do som original na saida (1 = sem filtro).
    dry: f32,
    first: bool,
    warm: u32,
    idle: u32,
    last_out: f32,
    #[cfg(test)]
    fail: bool,
}
/// Energia media em dBFS.
pub fn level_db(x: &[f32]) -> f32 { 10. * (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).max(1e-12).log10() }
/// Nivel (dBFS) da fala de quem usa o microfone, aprendido dos trechos fortes. Aprende em ~0,1 s; depois anda
/// devagar (sobe em ~0,5 s, desce em ~3 s de fala), para o ganho nao balancar entre silabas. O que fica 25 dB abaixo (respiro, vozes ao longe) nao conta, so deixa o nivel cair devagar, para
/// quem gritou e depois sussurra.
pub struct Level(f32);
impl Level {
    pub const UNKNOWN: f32 = -60.;
    pub fn new() -> Self { Self(Self::UNKNOWN) }
    pub fn now(&self) -> f32 { self.0 }
    pub fn feed(&mut self, e: f32) -> f32 {
        if e > -55. && e > self.0 - 25. { self.0 += (e - self.0) * if e > self.0 + 10. { 0.1 } else if e > self.0 { 0.02 } else { 0.0033 } }
        else if self.0 > -40. { self.0 -= 0.005 }
        self.0
    }
}
/// Depois do modelo: abaixa so o que sobra entre as falas (tecla, respiro, vozes ao longe). Enquanto ha voz o
/// ganho e exatamente 1 e o som sai bit a bit como o modelo entregou. Sem atraso proprio.
struct Tail { level: Level, cut: f32, hold: u32 }
/// Pedacos de 2,5 ms.
const PIECE: usize = 120;
/// Abaixo da voz por este tanto (dB) comeca o corte. Medido em `mede_sobras`: com 18 a fala fraca perde 0,1 dB e
/// as teclas nas pausas caem 7 dB; com 14, ou com espera menor que 100 ms, a fala fraca ja perde de 0,4 a 0,8 dB.
const UNDER: f32 = 18.;
/// Corte maximo na intensidade 1; proporcional abaixo dela.
const CUT: f32 = 36.;
/// dB de corte por dB abaixo do limiar.
const SLOPE: f32 = 2.5;
const TAIL_HOLD: u32 = 40; // 100 ms
const CLOSE: f32 = 0.4; // dB por pedaco = 160 dB/s
impl Tail {
    fn new() -> Self { Self { level: Level::new(), cut: 0., hold: 0 } }
    /// `wet` = saida pura do modelo; `out` = o que vai para a call.
    fn run(&mut self, wet: &[f32; HOP], out: &mut [f32; HOP], max: f32) {
        let floor = self.level.feed(level_db(wet)) - UNDER;
        let mut want: [f32; HOP / PIECE] = std::array::from_fn(|k| (SLOPE * (floor - level_db(&wet[k * PIECE..][..PIECE]))).clamp(0., max));
        // Abre um pedaco antes de a fala chegar.
        for k in 0..want.len() - 1 { want[k] = want[k].min(want[k + 1]) }
        for (w, o) in want.iter().zip(out.chunks_exact_mut(PIECE)) {
            let was = self.cut;
            if *w <= was { self.cut = *w; self.hold = TAIL_HOLD }
            else if self.hold > 0 { self.hold -= 1 }
            else { self.cut = (was + CLOSE).min(*w) }
            if was == 0. && self.cut == 0. { continue }
            let (a, b) = (10f32.powf(-was / 20.), 10f32.powf(-self.cut / 20.));
            for (i, v) in o.iter_mut().enumerate() { *v *= a + (b - a) * (i + 1) as f32 / PIECE as f32 }
        }
    }
}
/// Intensidade 0..1 -> fracao do som original que fica. 0 = tudo (0 dB); 0,5 = -21 dB;
/// 0,7 = -30 dB; 0,9 = -45 dB; 1 = nada. Quase reta em dB, que e como o ouvido mede.
pub fn dry_fraction(intensity: f32) -> f32 {
    let i = if intensity.is_finite() { intensity.clamp(0., 1.) } else { 0.7 };
    if i <= 0. { 1. } else if i >= 1. { 0. } else { (10f32.powf(-2. * i) - 0.01) / 0.99 }
}
impl Denoiser {
    pub fn new() -> Self {
        Self {
            m: Dfn3::new().expect("modelo DFN3"), tail: Tail::new(),
            hist: [[0.; HOP]; 3], at: 0, dry: 1., first: true, warm: WARM, idle: 0, last_out: 0.,
            #[cfg(test)]
            fail: false,
        }
    }
    /// Intensidade 0..1 = quanto ruido tirar (ver `dry_fraction`). Atraso: `LATENCY`.
    pub fn process(&mut self, frame: &mut [f32; HOP], intensity: f32) {
        let i = if intensity.is_finite() { intensity.clamp(0., 1.) } else { 0.7 };
        self.run(frame, dry_fraction(i), CUT * i)
    }
    /// Filtro desligado: som original com o MESMO atraso. Alternar com `process` a qualquer quadro
    /// faz a transicao sozinho (cerca de 50 ms). Depois de 1 s aqui o modelo para de gastar CPU; ao
    /// voltar, ele aquece 300 ms com o som original ainda passando.
    pub fn bypass(&mut self, frame: &mut [f32; HOP]) { self.run(frame, 1., 0.) }
    /// Esquece tudo (troca de microfone). Igual a um `new()`, sem recarregar o modelo.
    pub fn reset(&mut self) {
        self.reset_model();
        self.tail = Tail::new();
        self.hist = [[0.; HOP]; 3];
        (self.at, self.dry, self.first, self.warm, self.idle, self.last_out) = (0, 1., true, WARM, 0, 0.);
    }
    fn reset_model(&mut self) { self.m.reset(); }
    fn model(&mut self, x: &[f32; HOP], y: &mut [f32; HOP]) -> bool {
        #[cfg(test)]
        if self.fail { y.fill(f32::NAN); }
        #[cfg(test)]
        if self.fail { return false; }
        self.m.process(x, y);
        y.iter().all(|v| v.abs() < JUNK) // NaN tambem reprova
    }
    fn run(&mut self, frame: &mut [f32; HOP], target: f32, cut: f32) {
        for v in frame.iter_mut() { *v = if v.abs() < JUNK { v.clamp(-MAX_IN, MAX_IN) } else { 0. }; }
        let inp = *frame;
        let orig = std::mem::replace(&mut self.hist[self.at], inp);
        self.at = (self.at + 1) % 3;
        if self.first { self.first = false; self.dry = target; }
        let was_asleep = self.idle >= IDLE;
        self.idle = if target >= 1. && self.dry >= 1. { (self.idle + 1).min(IDLE) } else { 0 };
        let mut jump = false;
        if self.idle >= IDLE {
            *frame = orig;
        } else {
            if was_asleep { self.reset_model(); self.warm = 0; }
            if self.model(&inp, frame) {
                self.warm = (self.warm + 1).min(WARM);
            } else {
                // Falhou: a voz continua, sem filtro, ate o modelo reaquecer do zero.
                self.reset_model();
                self.warm = 0;
                *frame = orig;
                jump = self.dry < 1.;
                self.dry = 1.;
            }
        }
        let goal = if self.warm < WARM { 1. } else { target };
        let wet = *frame;
        let mut d = self.dry;
        for (w, o) in frame.iter_mut().zip(&orig) {
            d += (goal - d) * GLIDE;
            *w = o + (*w - o) * (1. - d);
        }
        self.dry = if (d - goal).abs() < 1e-4 { goal } /* menos que isso o f32 nao alcanca */ else { d };
        self.tail.run(&wet, frame, if goal >= 1. { 0. } else { cut });
        if jump {
            let mut off = self.last_out - frame[0];
            for v in frame.iter_mut() { *v += off; off *= DECLICK; }
        }
        self.last_out = frame[HOP - 1];
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    pub struct Rng(u32);
    impl Rng { fn next(&mut self) -> f32 { self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223); self.0 as f32 / u32::MAX as f32 - 0.5 } }
    fn pw(x: &[f32]) -> f64 { x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64 }
    fn db(x: f64) -> f64 { 10. * x.max(1e-20).log10() }
    /// "Voz" sintetica: harmonicos com silabas, mais chiado.
    fn voz(n: usize, noise: f32) -> Vec<f32> {
        let mut r = Rng(7);
        let mut ph = 0f32;
        (0..n).map(|i| {
            let t = i as f32 / 48000.;
            ph += (130. + 25. * (t * 5.).sin()) / 48000.;
            ph -= ph.floor();
            let env = (t * 3.5 * std::f32::consts::PI).sin().max(0.);
            let mut s = 0.;
            for k in 1..20 { s += (ph * k as f32 * std::f32::consts::TAU).sin() / (1. + (k as f32 - 5.).abs()); }
            s * env * 0.08 + r.next() * noise
        }).collect()
    }
    fn go(x: &[f32], mut f: impl FnMut(usize, &mut [f32; HOP])) -> Vec<f32> {
        x.chunks_exact(HOP).enumerate().flat_map(|(k, c)| { let mut b: [f32; HOP] = c.try_into().unwrap(); f(k, &mut b); b }).collect()
    }
    /// Maior segunda diferenca: um estalo aparece aqui como um pico.
    fn d2(x: &[f32]) -> f32 { x.windows(3).map(|w| (w[0] - 2. * w[1] + w[2]).abs()).fold(0., f32::max) }
    #[test]
    fn remove_chiado() {
        let mut r = Rng(1);
        let x: Vec<f32> = (0..300 * HOP).map(|_| r.next() * 0.05).collect();
        let mut last = 1.;
        for i in [0., 0.25, 0.5, 0.7, 0.9, 1.] {
            let mut d = Denoiser::new();
            let y = go(&x, |_, f| d.process(f, i));
            let red = db(pw(&x[200 * HOP..])) - db(pw(&y[200 * HOP..]));
            println!("intensidade {i}: reducao {red:.1} dB");
            assert!(red > last - 1.1);
            last = red;
            if i == 0. { assert_eq!(y[LATENCY..], x[..x.len() - LATENCY]); }
            if i == 0.7 { assert!(red > 26.); }
        }
        assert!(last > 35.);
    }
    #[test]
    fn atraso_igual_no_modelo_e_no_bypass() {
        let x = voz(300 * HOP, 0.);
        let mut d = Denoiser::new();
        let y = go(&x, |_, f| d.process(f, 1.));
        let best = (LATENCY - 60..LATENCY + 60).max_by(|&a, &b| {
            let c = |l: usize| y[100 * HOP + l..].iter().zip(&x[100 * HOP..]).map(|(p, q)| p * q).sum::<f32>();
            c(a).total_cmp(&c(b))
        }).unwrap();
        println!("atraso do modelo {best}");
        assert!(best.abs_diff(LATENCY) <= 1);
        let mut d = Denoiser::new();
        let y = go(&x, |_, f| d.bypass(f));
        assert_eq!(y[LATENCY..], x[..x.len() - LATENCY]);
    }
    #[test]
    fn trocas_sem_estalo() {
        let x = voz(600 * HOP, 0.002);
        let base = d2(&x);
        let mut d = Denoiser::new();
        let y = go(&x, |k, f| match k { 0..=99 => d.process(f, 1.), 100..=299 => d.bypass(f), 300..=399 => d.process(f, 1.), _ => d.process(f, if k % 2 == 0 { 0.1 } else { 1. }) });
        println!("maior degrau: entrada {base:.5}, saida {:.5}", d2(&y));
        assert!(d2(&y) < base * 1.15);
        assert_eq!(y[230 * HOP..299 * HOP], x[227 * HOP..296 * HOP]);
    }
    #[test]
    fn entrada_invalida_nao_envenena() {
        let x = voz(500 * HOP, 0.01);
        let mut bad = x.clone();
        for (k, v) in bad[100 * HOP..110 * HOP].iter_mut().enumerate() { *v = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, -1e30][k % 5]; }
        let (mut a, mut b) = (Denoiser::new(), Denoiser::new());
        let (ya, yb) = (go(&x, |_, f| a.process(f, 1.)), go(&bad, |_, f| b.process(f, 1.)));
        assert!(yb.iter().all(|v| v.is_finite() && v.abs() < 8.));
        let e: Vec<f32> = ya.iter().zip(&yb).map(|(p, q)| p - q).collect();
        let r = db(pw(&ya[400 * HOP..])) - db(pw(&e[400 * HOP..]));
        println!("3 s depois do lixo, diferenca para a saida limpa: -{r:.1} dB");
        assert!(r > 20.);
    }
    #[test]
    fn falha_do_modelo_passa_a_voz() {
        let x = voz(400 * HOP, 0.005);
        let mut d = Denoiser::new();
        let y = go(&x, |k, f| { d.fail = (150..160).contains(&k); d.process(f, 1.) });
        assert!(y.iter().all(|v| v.is_finite()));
        assert!(d2(&y) < d2(&x) * 1.15, "{} {}", d2(&y), d2(&x));
        assert_eq!(y[152 * HOP..185 * HOP], x[149 * HOP..182 * HOP]);
        assert!(pw(&y[395 * HOP..]) < pw(&x[395 * HOP..]) * 1.5);
    }
    #[test]
    fn reset_igual_a_novo() {
        let x = voz(120 * HOP, 0.01);
        let mut d = Denoiser::new();
        let a = go(&x, |_, f| d.process(f, 0.7));
        let t = std::time::Instant::now();
        d.reset();
        println!("reset {:?}", t.elapsed());
        assert_eq!(a, go(&x, |_, f| d.process(f, 0.7)));
    }
    /// CPU sem AVX2 ou sem AVX-512 tem de dar o mesmo som.
    #[test]
    fn igual_em_qualquer_cpu() {
        let mut r = Rng(5);
        let x: Vec<f32> = voz(200 * HOP, 0.).iter().map(|v| v + r.next() * 0.02).collect();
        let y: Vec<Vec<f32>> = [9, 1, 0].iter().map(|&l| { let mut d = Denoiser::new(); d.m.limit_isa(l); go(&x, |_, f| d.process(f, 1.)) }).collect();
        for o in &y[1..] {
            let e: Vec<f32> = o.iter().zip(&y[0]).map(|(a, b)| a - b).collect();
            let r = db(pw(&e)) - db(pw(&y[0]));
            println!("diferenca {r:.1} dB");
            assert!(r < -90.);
        }
    }
    /// Silencio digital longo desliga a rede; a fala seguinte volta inteira e sem som velho.
    /// Som baixissimo (-90 dBFS) nao e silencio.
    #[test]
    fn silencio_nao_corta_a_volta() {
        let v = voz(300 * HOP, 0.004);
        let mut x = v.clone();
        x.extend(vec![0.; 1000 * HOP]);
        x.extend(&v);
        let mut d = Denoiser::new();
        let y = go(&x, |_, f| d.process(f, 1.));
        assert!(y[310 * HOP..1300 * HOP].iter().all(|v| v.abs() < 1e-6), "som velho no silencio");
        // A primeira silaba depois do silencio (250 ms) tem a energia da original.
        let (a, b) = (&y[1300 * HOP + LATENCY..][..25 * HOP], &v[..25 * HOP]);
        let g = db(pw(a)) - db(pw(b));
        println!("primeira silaba depois do silencio: {g:.2} dB");
        assert!(g.abs() < 1.5);
        let mut d = Denoiser::new();
        let baixo: Vec<f32> = voz(600 * HOP, 0.).iter().map(|v| v * 3e-4).collect();
        let y = go(&baixo, |_, f| d.process(f, 1.));
        let g = db(pw(&y[400 * HOP..])) - db(pw(&baixo[400 * HOP..]));
        println!("voz a {:.0} dBFS: {g:.1} dB", db(pw(&baixo)));
        assert!(y[400 * HOP..].iter().any(|v| *v != 0.));
    }
    /// A sobra depois da fala abaixa; a fala em si sai bit a bit igual, e quem passa a falar baixo volta inteiro.
    #[test]
    fn sobras_entre_falas() {
        let v = voz(300 * HOP, 0.);
        let mut r = Rng(4);
        let mut x = v.clone();
        x.extend((0..300 * HOP).map(|_| r.next() * 0.002));
        x.extend(v.iter().map(|s| s * 0.15)); // a mesma voz 16 dB mais baixa
        let mut t = Tail::new();
        let y = go(&x, |_, f| { let w = *f; t.run(&w, f, CUT) });
        assert_eq!(y[..HOP * 10], x[..HOP * 10]);
        let g = |a: usize, b: usize| db(pw(&y[a * HOP..b * HOP])) - db(pw(&x[a * HOP..b * HOP]));
        println!("fala {:.3} dB, sobra {:.1} dB, voz baixa {:.3} dB", g(0, 300), g(450, 590), g(602, 900));
        assert!(g(0, 300) > -0.02 && g(450, 590) < -12. && g(602, 900) > -0.1);
        assert!(d2(&y) <= d2(&x) * 1.05);
    }
    fn fala() -> Vec<f32> {
        hound::WavReader::open(std::env::var("NITIDO_WAV").unwrap()).unwrap().samples::<i16>().map(|s| s.unwrap() as f32 / 65536.).collect()
    }
    fn arquivo(n: &str) -> Vec<f32> {
        hound::WavReader::open(std::path::Path::new(&std::env::var("NITIDO_DADOS").unwrap()).join(n)).unwrap().samples::<i16>().map(|s| s.unwrap() as f32 / 32768.).collect()
    }
    /// Etapa `Tail` ligada contra desligada, com o mesmo modelo: o que muda nas pausas e o que muda na voz.
    /// NITIDO_DADOS=tools/qualidade/dados
    #[test]
    #[ignore = "precisa dos .wav de tools/qualidade"]
    fn mede_sobras() {
        let mut v = arquivo("fala.wav");
        let g = 0.35 / v.iter().fold(0f32, |m, s| m.max(s.abs()));
        v.iter_mut().for_each(|s| *s *= g);
        v.extend(vec![0.; 480_000]); // 10 s so ouvindo a call
        let half = v.clone();
        v.extend(half.iter().map(|s| s * 0.25)); // a mesma fala 12 dB mais baixa logo depois
        let (a, b) = (arquivo("fundo1.wav"), arquivo("fundo2.wav"));
        let gente: Vec<f32> = (0..v.len()).map(|i| a[i % a.len()] + b[(i + 30_000) % b.len()]).collect();
        let mut r = Rng(3);
        let mut e = 0f32;
        let teclas: Vec<f32> = (0..v.len()).map(|i| { if i % 9_000 < 2 { e = 1. } e *= 0.997; r.next() * e }).collect();
        let chiado: Vec<f32> = (0..v.len()).map(|_| r.next()).collect();
        for (nome, n, snr) in [("limpa", &gente, 200.), ("chiado", &chiado, 10.), ("chiado", &chiado, 20.), ("vozes", &gente, 15.), ("vozes", &gente, 25.), ("teclas", &teclas, 10.), ("teclas", &teclas, 20.)] {
            let k = ((pw(&v) / pw(n)) as f32).sqrt() * 10f32.powf(-snr / 20.);
            let x: Vec<f32> = v.iter().zip(n).map(|(a, b)| a + b * k).collect();
            for i in [0.7, 1.] {
                let run = |on: bool| { let mut d = Denoiser::new(); go(&x, |_, f| { if !on { d.tail = Tail::new() } d.process(f, i) }) };
                let (y1, y0) = (run(true), run(false));
                let top = [0, 1].map(|h| level_db(&v[h * half.len()..][..half.len()]) + 3.);
                // (quadros, energia sem, energia com, quadros mudados mais de 1 dB) por faixa: fala, fala fraca, pausa
                let mut f = [(0u32, 0f64, 0f64, 0u32); 3];
                for q in 300..v.len() / HOP - 4 {
                    let c = level_db(&v[q * HOP..][..HOP]) - top[(q * HOP / half.len()).min(1)];
                    let k = if c > -20. { 0 } else if c > -35. { 1 } else if c < -60. { 2 } else { continue };
                    let at = q * HOP + LATENCY;
                    let (p0, p1) = (pw(&y0[at..at + HOP]), pw(&y1[at..at + HOP]));
                    f[k].0 += 1; f[k].1 += p0; f[k].2 += p1; f[k].3 += ((db(p0) - db(p1)).abs() > 1.) as u32;
                }
                println!("{nome} SNR {snr} int {i}: fala {:+.2} dB ({}/{} quadros), fala fraca {:+.2} dB ({}/{}), pausas {:.1} -> {:.1} dBFS", db(f[0].2 / f[0].1), f[0].3, f[0].0, db(f[1].2 / f[1].1), f[1].3, f[1].0, db(f[2].1 / f[2].0 as f64), db(f[2].2 / f[2].0 as f64));
            }
        }
    }
    /// Quanto o modelo recem-zerado demora para igualar um que ja vinha rodando (justifica WARM).
    #[test]
    #[ignore]
    fn aquecimento() {
        let mut r = Rng(9);
        let x: Vec<f32> = fala().iter().map(|v| v + r.next() * 0.02).collect();
        let (mut a, mut b) = (Denoiser::new(), Denoiser::new());
        let ya = go(&x, |_, f| a.process(f, 1.));
        let yb = go(&x[200 * HOP..], |_, f| b.process(f, 1.));
        for w in [0usize, 5, 10, 20, 30, 40, 50, 70, 100, 200] {
            let (p, q) = (&ya[(200 + w) * HOP..(210 + w) * HOP], &yb[w * HOP..(10 + w) * HOP]);
            let e: Vec<f32> = p.iter().zip(q).map(|(a, b)| a - b).collect();
            println!("quadro {w}: erro {:.1} dB", db(pw(&e)) - db(pw(p)));
        }
    }
    /// Medicao com fala de verdade: NITIDO_WAV=fala.wav (48 kHz mono, limpa).
    #[test]
    #[ignore]
    fn mede_fala() {
        let v = fala();
        let mut rng = Rng(3);
        let mut lp = 0f32;
        let mut nz: Vec<f32> = (0..v.len()).map(|_| { let w = rng.next(); lp += (w - lp) * 0.02; lp * 6. + w * 0.3 }).collect();
        for snr in [5., 15.] {
            let g = ((pw(&v) / pw(&nz)) as f32).sqrt() * 10f32.powf(-snr / 20.);
            nz.iter_mut().for_each(|n| *n *= g);
            let x: Vec<f32> = v.iter().zip(&nz).map(|(a, b)| a + b).collect();
            for i in [0., 0.3, 0.5, 0.6, 0.7, 0.8, 0.9, 1.] {
                let mut d = Denoiser::new();
                let t = std::time::Instant::now();
                let y = go(&x, |_, f| d.process(f, i));
                let ms = t.elapsed().as_secs_f64() * 1e3 / (x.len() / HOP) as f64;
                let (y, c) = (&y[LATENCY..], &v[..y.len() - LATENCY]);
                let a = y.iter().zip(c).map(|(p, q)| *p as f64 * *q as f64).sum::<f64>() / c.iter().map(|q| (*q as f64).powi(2)).sum::<f64>();
                let e: Vec<f32> = y.iter().zip(c).map(|(p, q)| p - a as f32 * q).collect();
                println!("SNR {snr} int {i}: SI-SDR {:.1} dB, ganho da voz {:.2} dB, {ms:.2} ms/quadro", db(a * a * pw(c)) - db(pw(&e)), 20. * a.log10());
            }
        }
    }
}
