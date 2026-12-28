use super::denoise::{level_db, Level};
use crate::HOP;
/// Teto da saida: -1 dBFS.
pub const CEILING: f32 = 0.891_250_9;
/// Atraso fixo que o `Mixer` soma (antecipacao do limitador): 2 ms.
pub const MIX_LATENCY: usize = 96;
/// Fim suave de um som cortado de repente (constante de 2 ms).
const DECLICK: f32 = 1.0 - 1.0 / (0.002 * 48_000.0);
/// Ganho 0..1 que chega ao valor pedido `MIX_LATENCY` amostras depois do pedido, sem degraus.
/// Minimo deslizante -> espera e soltura exponencial -> media movel. O ganho na hora do pico
/// nunca passa do pedido, e e exatamente 1 quando ninguem pede nada.
struct Gain { t: u32, q: [(u32, f32); W], head: usize, len: usize, env: f32, hold: u32, avg: [f32; W], sum: f64, ones: usize, rel: f32 }
const W: usize = MIX_LATENCY + 1;
/// Espera antes de soltar: 12 ms, para o ganho nao ondular dentro de um ciclo grave (distorceria).
const HOLD: u32 = 576;
/// Sem isto a soltura para perto de 1 sem chegar: o passo fica menor que a resolucao do f32.
const CRUMB: f32 = 1.5e-7;
impl Gain {
    fn new(release_s: f32) -> Self { Self { t: 0, q: [(0, 1.); W], head: 0, len: 0, env: 1., hold: 0, avg: [1.; W], sum: W as f64, ones: W, rel: 1. / (release_s * 48_000.) } }
    #[inline]
    fn step(&mut self, req: f32) -> f32 {
        if req >= 1. && self.ones >= W && self.len == 0 { return 1.; }
        self.t = self.t.wrapping_add(1);
        while self.len > 0 && self.q[(self.head + self.len - 1) % W].1 >= req { self.len -= 1; }
        if req < 1. { self.q[(self.head + self.len) % W] = (self.t, req); self.len += 1; }
        if self.len > 0 && self.t.wrapping_sub(self.q[self.head].0) >= W as u32 { self.head = (self.head + 1) % W; self.len -= 1; }
        let m = if self.len > 0 { self.q[self.head].1 } else { 1. };
        if m <= self.env { self.env = m; self.hold = HOLD; }
        else if self.hold > 0 { self.hold -= 1; }
        else { self.env = (self.env + (1. - self.env) * self.rel + CRUMB).min(m); if self.env > 0.9999 { self.env = 1.; } }
        let i = self.t as usize % W;
        self.sum += self.env as f64 - self.avg[i] as f64;
        self.avg[i] = self.env;
        self.ones = if self.env >= 1. { (self.ones + 1).min(W) } else { 0 };
        if self.ones >= W { self.avg = [1.; W]; self.sum = W as f64; }
        (self.sum / W as f64) as f32
    }
}
/// Mudo da voz e "abaixar a musica quando eu falar". Um quadro por vez, sem alocar.
pub struct Gate { open: f32, duck: f32, talk: u32 }
impl Default for Gate { fn default() -> Self { Self { open: 1., duck: 1., talk: 0 } } }
impl Gate {
    /// Silencia `f` em 5 ms se `muted`; devolve por quanto multiplicar o som do aplicativo.
    pub fn process(&mut self, f: &mut [f32; HOP], muted: bool, duck: bool) -> f32 {
        let goal = if muted { 0. } else { 1. };
        if self.open != 1. || goal != 1. { for v in f.iter_mut() { self.open += (goal - self.open).clamp(-1. / 240., 1. / 240.); *v *= self.open } }
        // Falando = voz ja filtrada acima de -42 dBFS; segura 0,7 s para nao subir entre as palavras.
        let level = (f.iter().map(|v| v * v).sum::<f32>() / HOP as f32).sqrt();
        self.talk = if !duck || muted { 0 } else if level > 0.008 { 70 } else { self.talk.saturating_sub(1) };
        self.duck += if self.talk > 0 { (0.28 - self.duck) * 0.15 } else { (1. - self.duck) * 0.025 };
        if self.duck > 0.999 { self.duck = 1. }
        self.duck
    }
}

/// Clareza da voz aumentada: menos ronco e abafado, mais consoante. `k` 0 = nada (bit a bit), 1 = tudo. Sem atraso.
struct Clear { #[cfg(test)] off: bool, k: f32, rumble: f32, mud: Band, bite: Band }
/// Passa-faixa de 2a ordem com ganho 1 no centro (RBJ).
struct Band { b: f32, a1: f32, a2: f32, x: [f32; 2], y: [f32; 2] }
impl Band {
    fn new(hz: f32, q: f32) -> Self {
        let (s, c) = (std::f32::consts::TAU * hz / 48_000.).sin_cos();
        let al = s / (2. * q);
        Self { b: al / (1. + al), a1: -2. * c / (1. + al), a2: (1. - al) / (1. + al), x: [0.; 2], y: [0.; 2] }
    }
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b * (x - self.x[1]) - self.a1 * self.y[0] - self.a2 * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}
impl Clear {
    fn new() -> Self { Self { #[cfg(test)] off: false, k: 0., rumble: 0., mud: Band::new(260., 0.8), bite: Band::new(3300., 0.7) } }
    fn run(&mut self, f: &mut [f32; HOP], goal: f32) {
        if self.k == 0. && goal == 0. { return; }
        #[cfg(test)]
        if self.off { return; }
        for v in f.iter_mut() {
            self.k += (goal - self.k) * (1. / 960.); // 20 ms
            let x = *v;
            self.rumble += (x - self.rumble) * 0.0065; // 50 Hz
            // -1,5 dB em 260 Hz e +4 dB em 3,3 kHz
            *v = x + self.k * (0.58 * self.bite.run(x) - 0.16 * self.mud.run(x) - self.rumble);
        }
        if (self.k - goal).abs() < 3e-4 { self.k = goal; if goal == 0. { *self = Self::new(); } }
    }
}
/// Volume da voz pedido pelo usuario. Em 1 a voz passa intacta, bit a bit; abaixo de 1, so abaixa.
///
/// Acima de 1 o controle diz quao perto de `LOUD` (voz alta de call) a fala fica, seja qual for o microfone: um
/// ganho fixo deixava baixa a voz de um microfone fraco mesmo no maximo. O pedido em dB e o minimo que se ganha
/// enquanto couber. Junto, as silabas fracas sobem mais que as fortes e a voz ganha clareza (`Clear`).
/// Uma etapa lenta segura as silabas fortes antes do limitador: ele, rapido, sozinho mexeria no ganho a cada ciclo
/// da voz (aspereza). Ela nunca desce abaixo do volume original. Nas pausas o aumento sai, e o ruido nao sobe junto.
struct Volume { /** ruido de fundo do volume automatico (dBFS): desce logo, sobe 2 dB por segundo */ floor: f32, gain: f32, ease: f32, hold: u32, ease_to: f32, step: f32, level: Level, open: f32, wait: u32, /** energia (dB) que sobe na hora e desce em ~60 ms: nao acompanha cada ciclo da voz */ env: f32 }
/// Onde a fala media (dBFS) fica com o controle no fim.
const LOUD: f32 = -14.;
/// Volume automatico: a altura em que a fala fica (dBFS), e o maximo que uma voz forte desce (dB).
const STEADY: f32 = -18.;
/// O valor do controle que leva uma fala desta altura (dBFS) ate a mesma do volume automatico: a conta de `plan` ao contrario.
pub fn volume_for(l: f32) -> f32 {
    let need = STEADY - l;
    let v = if need > 0. { crate::config::VOICE_MAX.powf((need / (LOUD - l).max(20. * crate::config::VOICE_MAX.log10())).min(1.)) } else { 10f32.powf(need / 20.) };
    let v = (v * 20.).round() / 20.;
    if (v - 1.).abs() < 0.12 { 1. } else { v.clamp(crate::config::VOICE_MIN, crate::config::VOICE_MAX) }
}
const DOWN: f32 = -15.;
/// Voz que ja chega forte ainda ganha isto (dB) no fim do controle; os picos ficam com a etapa lenta.
const PUSH: f32 = 4.;
/// Aumento maximo (dB). Nivel abaixo de `FAINT` pode nem ser voz: o maximo cai ate o que foi pedido.
const MOST: f32 = 30.;
const FAINT: f32 = -46.;
/// Quanto as silabas fracas sobem alem das fortes (dB).
const LIFT: f32 = 7.;
/// Onde os picos param (-2,5 dBFS): abaixo do teto, para o limitador so pegar os ataques.
const EASE_TOP: f32 = 0.75;
const EASE_HOLD: u32 = 9600; // 200 ms: atravessa o intervalo entre silabas
const EASE_REL: f32 = 1. / (0.6 * 48_000.);
/// Quanto do controle esta em uso acima de 1: 0 em 100%, 1 no maximo.
fn reach(asked: f32) -> f32 { (asked.max(1.).ln() / crate::config::VOICE_MAX.ln()).min(1.) }
impl Volume {
    fn new() -> Self { Self { floor: -52., gain: 1., ease: 1., hold: 0, ease_to: 1., step: 0., level: Level::new(), open: 1., wait: 0, env: -100. } }
    /// Ganho deste quadro.
    fn plan(&mut self, x: &[f32; HOP], asked: f32) -> f32 {
        let e = level_db(x);
        let l = self.level.feed(e);
        self.env = if e > self.env { e } else { self.env + (e - self.env) * 0.15 };
        if asked <= 1. { self.open = 1.; return asked; }
        let want = ((e - l + 38.) / 8.).clamp(0., 1.);
        if want >= self.open { self.open = want; self.wait = 30; } // 300 ms: atravessa o espaco entre palavras
        else if self.wait > 0 { self.wait -= 1; }
        else { self.open = (self.open - 0.025).max(want); } // fecha em 0,4 s
        let (t, ask, room) = (reach(asked), 20. * asked.log10(), (LOUD - l).max(0.));
        let most = (MOST - 2. * (FAINT - l).max(0.)).max(ask);
        let db = ask.max(room * t).min(room.max(PUSH * t)).min(most);
        // Silaba fraca: ate LIFT dB a mais; o que ja e quase pausa nao entra.
        let lift = t * ((l - 3. - self.env) * 0.5).clamp(0., LIFT) * ((self.env - l + 32.) / 8.).clamp(0., 1.);
        10f32.powf((db * self.open + lift) / 20.)
    }
    #[inline]
    fn run(&mut self, x: f32, goal: f32) -> f32 {
        if self.gain == 1. && goal == 1. && self.ease == 1. { return x; }
        self.gain += (goal - self.gain) * if goal > self.gain { 1. / 480. } else { 1. / 240. }; // 10 e 5 ms
        if self.ease > self.ease_to { self.ease = (self.ease - self.step).max(self.ease_to); }
        else if self.hold > 0 { self.hold -= 1; }
        else { self.ease += (1. - self.ease) * EASE_REL + CRUMB; if self.ease > 0.9999 { self.ease = 1.; } self.ease_to = self.ease; }
        // Volume baixando: a reducao antiga nao pode passar do que o volume novo permite.
        // O alvo sobe junto: abaixo do piso a reducao nunca chegaria nele, nunca soltaria, e anularia o aumento todo.
        let floor = (1. / self.gain).min(1.);
        self.ease = self.ease.max(floor);
        self.ease_to = self.ease_to.max(floor);
        x * self.gain * self.ease
    }
    /// Volume automatico: leva a fala ate `STEADY`, para cima ou para baixo. Silencio puro (mudo, tecla solta) nao
    /// muda o que ja se sabe da voz: sem isto a volta viria alta demais. O ruido da pausa tambem nao: com o filtro
    /// desligado ele passaria por voz baixa e subiria ate a altura dela.
    fn steady(&mut self, x: &[f32; HOP]) -> f32 {
        let e = level_db(x);
        self.floor = if e < self.floor { self.floor + (e.max(-75.) - self.floor) * 0.3 } else { (self.floor + 0.02).min(e) }.max(-75.);
        let talks = e > self.floor + 9.;
        let l = if talks { self.level.feed(e) } else { self.level.now() };
        self.env = if e > self.env { e } else { self.env + (e - self.env) * 0.15 };
        let want = if talks { ((e - l + 38.) / 8.).clamp(0., 1.) } else { 0. };
        if want >= self.open { self.open = want; self.wait = 30; } else if self.wait > 0 { self.wait -= 1; } else { self.open = (self.open - 0.025).max(want); }
        let db = (STEADY - l).clamp(DOWN, (MOST - 2. * (FAINT - l).max(0.)).max(0.));
        // o fim da frase, que quase sempre cai, sobe um pouco mais; o que ja e quase pausa nao
        let lift = self.open * ((l - 4. - self.env) * 0.5).clamp(0., 5.) * ((self.env - l + 30.) / 8.).clamp(0., 1.);
        10f32.powf((if db > 0. { db * self.open } else { db } + lift) / 20.)
    }
    /// O pico do quadro inteiro decide a reducao, que entra em rampa de 5 ms: nada de mexer no ganho a cada ciclo.
    fn peaks(&mut self, x: &[f32; HOP], goal: f32) {
        // So o ganho de destino: o resto da silaba fraca anterior dura 5 ms e e do limitador.
        let g = goal;
        let p = x.iter().fold(0f32, |m, v| m.max(v.abs())) * g;
        if g <= 1. || p <= EASE_TOP { return; }
        let need = (EASE_TOP / p).max(1. / g);
        if need < self.ease { self.ease_to = need; self.step = (self.ease - need) / 240.; }
        if need <= self.ease * 1.05 { self.hold = EASE_HOLD; }
    }
    /// Uma vez por quadro: encosta no alvo, que o f32 sozinho nao alcanca.
    fn settle(&mut self, goal: f32) { if (self.gain - goal).abs() < 3e-4 { self.gain = goal; } }
}
/// Soma o audio do app (SEM filtro) a voz e limita o pico em -1 dBFS sem distorcer.
/// A voz tem prioridade: se a soma passa do teto, so o app abaixa. A voz so e limitada quando
/// ela sozinha passa do teto. Abaixo do teto o sinal sai intacto, `MIX_LATENCY` amostras depois.
pub struct Mixer { /** volume automatico: `voice_gain` nao conta */ pub auto: bool, vol: Volume, clear: Clear, voice: Gain, app: Gain, dv: [f32; MIX_LATENCY], da: [f32; MIX_LATENCY], at: usize, gain: f32, last_app: f32, tail: f32, had_app: bool }
#[inline]
fn clean(v: f32) -> f32 { if v.is_finite() { v.clamp(-16., 16.) } else { 0. } }
impl Mixer {
    pub fn new() -> Self {
        Self { auto: false, vol: Volume::new(), clear: Clear::new(), voice: Gain::new(0.08), app: Gain::new(0.15), dv: [0.; MIX_LATENCY], da: [0.; MIX_LATENCY], at: 0, gain: 0., last_app: 0., tail: 0., had_app: false }
    }
    /// `app_gain` e linear (0..4) e suavizado. Passar `None` corta o app com um fim de 2 ms;
    /// quando ele volta, o volume sobe do zero. `voice_gain` e linear, so da voz, suavizado (20 ms).
    pub fn process(&mut self, voice: &mut [f32; HOP], voice_gain: f32, app: Option<&[f32; HOP]>, app_gain: f32) { self.process_with(voice, voice_gain, app, app_gain, None) }
    /// `pads`: os sons do usuario, ja com volume e transicoes. Entram junto do app e tambem cedem lugar a voz.
    pub fn process_with(&mut self, voice: &mut [f32; HOP], voice_gain: f32, app: Option<&[f32; HOP]>, app_gain: f32, pads: Option<&[f32; HOP]>) {
        let loud = if self.auto { 1. } else if voice_gain.is_finite() { voice_gain.clamp(0., 4.) } else { 1. };
        let goal = if app.is_some() && app_gain.is_finite() { app_gain.clamp(0., 4.) } else { 0. };
        if app.is_none() {
            if self.had_app { self.tail = self.last_app; }
            self.gain = 0.;
        }
        self.had_app = app.is_some();
        let mut now = *voice;
        for v in &mut now { *v = clean(*v) }
        let k = reach(loud) * self.vol.open;
        self.clear.run(&mut now, if k < 0.01 { 0. } else { k });
        let loud = if self.auto { self.vol.steady(&now) } else { self.vol.plan(&now, loud) };
        self.vol.peaks(&now, loud);
        for (i, v) in voice.iter_mut().enumerate() {
            self.gain += (goal - self.gain) * (1. / 960.); // 20 ms
            let mut a = app.map_or(0., |b| clean(b[i])) * self.gain;
            self.last_app = a;
            if self.tail != 0. {
                self.tail *= DECLICK;
                if self.tail.abs() < 1e-6 { self.tail = 0.; }
                a += self.tail;
            }
            if let Some(p) = pads { a += clean(p[i]); }
            let x = self.vol.run(now[i], loud);
            let need_v = if x.abs() > CEILING { CEILING / x.abs() } else { 1. };
            let vl = x.clamp(-CEILING, CEILING);
            let need_a = if (vl + a).abs() > CEILING { ((CEILING - vl * a.signum()) / a.abs()).clamp(0., 1.) } else { 1. };
            let (gv, ga) = (self.voice.step(need_v), self.app.step(need_a));
            let ov = std::mem::replace(&mut self.dv[self.at], x);
            let oa = std::mem::replace(&mut self.da[self.at], a);
            self.at = (self.at + 1) % MIX_LATENCY;
            // O clamp so pega arredondamento, ou app acima do teto enquanto a voz esta sendo limitada.
            *v = (ov * gv + oa * ga).clamp(-CEILING, CEILING);
        }
        if (self.gain - goal).abs() < 1e-4 { self.gain = goal; }
        self.vol.settle(loud);
    }
}
const TAPS: usize = 32;
const PH: usize = 256;
/// Transicoes (entrada, saida, salto): 5 ms.
const FADE: usize = 240;
/// Reserva extra maxima que a fila aprende sozinha: 80 ms.
const MAX_EXTRA: usize = 3840;
/// Controle de deriva: 2a ordem, amortecimento critico, 0,08 rad/s. Com 500 ppm o nivel desvia
/// ~110 amostras e volta em ~1 min. Correcao maxima 1500 ppm (2,6 centesimos de semitom).
const KP: f64 = 2. * 0.08 / 48_000.;
const KI: f64 = 0.08 * 0.08 / 48_000. * 0.01;
const MAX_CORR: f64 = 1500e-6;
/// FIFO entre relogios diferentes (mic, cabo, app). Corrige deriva reamostrando de leve,
/// sem estalos; `pull` sempre entrega HOP amostras (silencio com fade se faltar).
///
/// Latencia somada = nivel medio da fila logo antes do `pull` = `target` (minimo 544). Esse nivel
/// inclui as 480 amostras do proprio quadro e as 16 do interpolador, entao a folga contra
/// atraso de entrega e `target - 497`. Se faltar audio por entrega irregular, a fila aprende: sobe a
/// reserva 5 ms por falta (ate 80 ms) e devolve aos poucos quando sobra folga por 30 s.
/// Uso na mesma thread do consumidor (juntar com `ring` entre threads). Nao aloca depois de `new`.
pub struct DriftFifo {
    buf: Box<[f32]>, // escrita em dobro: qualquer janela de TAPS e contigua
    mask: usize,
    sinc: Box<[[f32; TAPS]]>,
    w: usize,
    r: usize,
    frac: f64,
    target: usize,
    extra: usize,
    playing: bool,
    fade_in: bool,
    stall: u32,
    started: bool,
    err: f64,
    integ: f64,
    corr: f64,
    tail: [f32; FADE],
    has_tail: bool,
    win: (u32, usize),
    slow: (u32, usize),
    faults: u32,
    /// `pull_at`: o nivel inclui a idade do ultimo bloco
    aged: bool,
}
fn fade(i: usize) -> f32 { let s = ((i as f32 + 0.5) / FADE as f32 * std::f32::consts::FRAC_PI_2).sin(); s * s }
#[inline]
fn dot(x: &[f32; TAPS], sinc: &[[f32; TAPS]], frac: f64) -> f32 {
    let p = frac * PH as f64;
    let i = (p as usize).min(PH - 1);
    let f = (p - i as f64) as f32;
    let (a, b) = (&sinc[i], &sinc[i + 1]);
    let mut s = [0f32; 8];
    for c in 0..TAPS / 8 { for l in 0..8 { let k = c * 8 + l; s[l] += x[k] * (a[k] + f * (b[k] - a[k])); } }
    (s[0] + s[4]) + (s[1] + s[5]) + ((s[2] + s[6]) + (s[3] + s[7]))
}
/// Sinc com janela de Kaiser (beta 9), 256 fases com interpolacao linear; ganho DC 1 em cada fase.
fn table() -> Box<[[f32; TAPS]]> {
    let i0 = |x: f64| { let (mut s, mut t) = (1., 1.); for k in 1..40 { t *= (x / 2. / k as f64).powi(2); s += t; } s };
    (0..=PH).map(|p| {
        let mut h = [0f64; TAPS];
        for (k, v) in h.iter_mut().enumerate() {
            let t = k as f64 - (TAPS / 2 - 1) as f64 - p as f64 / PH as f64;
            let s = if t.abs() < 1e-12 { 1. } else { (std::f64::consts::PI * t).sin() / (std::f64::consts::PI * t) };
            let u = t / (TAPS / 2) as f64;
            *v = s * i0(9. * (1. - u * u).max(0.).sqrt()) / i0(9.);
        }
        let g: f64 = h.iter().sum();
        h.map(|v| (v / g) as f32)
    }).collect()
}
impl DriftFifo {
    pub fn new(target_latency_samples: usize) -> Self {
        let target = target_latency_samples.max(HOP + 2 * TAPS);
        let cap = ((target + MAX_EXTRA + 1024) * 4).next_power_of_two();
        Self {
            buf: vec![0.; cap * 2].into(), mask: cap - 1, sinc: table(), w: 0, r: 0, frac: 0., target, extra: 0,
            playing: false, fade_in: false, stall: 0, started: false, err: 0., integ: 0., corr: 0.,
            tail: [0.; FADE], has_tail: false, win: (0, usize::MAX), slow: (0, usize::MAX), faults: 0, aged: false,
        }
    }
    fn goal(&self) -> usize { self.target + self.extra }
    pub fn push(&mut self, s: &[f32]) {
        let cap = self.mask + 1;
        let cut = s.len().saturating_sub(cap / 4); // bloco absurdo: o comeco nem entra
        let s = &s[cut..];
        let over = cut > 0 || self.available() + s.len() > cap - 1024;
        if over { self.keep_tail(); }
        for v in s {
            let i = self.w & self.mask;
            let v = if v.is_finite() { *v } else { 0. };
            self.buf[i] = v;
            self.buf[i + cap] = v;
            self.w = self.w.wrapping_add(1);
        }
        if over { // consumidor parado: fica so com o mais novo
            self.r = self.w.wrapping_sub(self.goal());
            self.win = (0, usize::MAX);
            self.faults += 1;
        }
    }
    /// Guarda os proximos 5 ms a partir de onde a leitura esta, para sumirem em fade no proximo
    /// `pull`. Se a fila acabar antes, continua com o som espelhado no tempo (sem salto de valor).
    fn keep_tail(&mut self) {
        if !self.playing || self.has_tail { return; }
        let mut x = [0f32; FADE + TAPS + 8];
        for (i, v) in x.iter_mut().enumerate() {
            let mut back = self.w.wrapping_sub(self.r) as isize + (TAPS / 2 - 1) as isize - i as isize; // 1 = ultima escrita
            if back < 1 { back = 2 - back; }
            *v = self.buf[self.w.wrapping_sub(back as usize) & self.mask];
        }
        for (i, v) in self.tail.iter_mut().enumerate() {
            let p = self.frac + i as f64 * (1. + self.corr);
            let k = p as usize;
            *v = dot(x[k..k + TAPS].try_into().unwrap(), &self.sinc, p - k as f64) * (1. - fade(i));
        }
        self.has_tail = true;
    }
    fn mix_tail(&mut self, out: &mut [f32; HOP]) {
        if self.has_tail { for (o, t) in out.iter_mut().zip(&self.tail) { *o += t; } }
        self.has_tail = false;
    }
    /// `true` = quadro com som de verdade; `false` = silencio (ou o fade que leva a ele).
    pub fn pull(&mut self, out: &mut [f32; HOP]) -> bool { self.aged = false; self.take(out, 0) }
    /// Como `pull`, para quem sabe ha quantas amostras chegou o ultimo bloco (negativo: chegou depois da hora em que
    /// a saida pediu). O alvo passa a valer para nivel + idade, o atraso de verdade: so pelo nivel, a posicao
    /// casual entre os blocos do microfone e os da saida somava de 0 a 10 ms.
    pub fn pull_at(&mut self, out: &mut [f32; HOP], age: isize) -> bool { self.aged = true; self.take(out, age.clamp(-(2 * HOP as isize), 2 * HOP as isize)) }
    /// Ha som para um `pull_at` agora? Senao, vale esperar o bloco que esta para chegar.
    pub fn ready(&self, age: isize) -> bool {
        let (have, goal) = (self.available() as isize, self.goal() as isize);
        if self.playing { have as usize >= HOP + TAPS / 2 + 2 } else { have + age >= goal && goal - age >= (HOP + TAPS / 2 + 2) as isize }
    }
    fn take(&mut self, out: &mut [f32; HOP], age: isize) -> bool {
        if !self.playing {
            self.stall = self.stall.saturating_add(1);
            // Voltou logo: foi entrega irregular, nao pausa da fonte. Pede mais reserva.
            if self.started && self.stall <= 12 && self.ready(age) {
                self.extra = (self.extra + HOP / 2).min(MAX_EXTRA);
                self.started = false;
            }
            if !self.ready(age) { out.fill(0.); self.mix_tail(out); return false; }
            // Comeca ja no alvo: o que sobrasse do ultimo bloco (ate 10 ms) levaria um minuto para sair.
            self.r = self.w.wrapping_sub((self.goal() as isize - age) as usize);
            (self.frac, self.err) = (0., 0.);
            (self.playing, self.fade_in, self.started) = (true, true, true);
            (self.win, self.slow) = ((0, usize::MAX), (0, usize::MAX));
        }
        let level = self.available();
        let late = (level as isize + age).max(0) as usize;
        self.err += ((late as f64 - self.frac - self.goal() as f64) - self.err) * 0.01;
        self.corr = (KP * self.err + self.integ).clamp(-MAX_CORR, MAX_CORR);
        if self.corr.abs() < MAX_CORR { self.integ += KI * self.err; }
        let step = 1. + self.corr;
        let need = (self.frac + (HOP - 1) as f64 * step) as usize + TAPS / 2 + 1;
        if level < need {
            self.keep_tail();
            out.fill(0.);
            self.mix_tail(out);
            self.r = self.r.wrapping_add(level.min(FADE));
            (self.playing, self.stall) = (false, 0);
            self.faults += 1;
            return false;
        }
        self.win = (self.win.0 + 1, self.win.1.min(late));
        self.slow = (self.slow.0 + 1, self.slow.1.min(if self.aged { late } else { level - need }));
        if self.win.0 >= 32 {
            // Sobra mais de 20 ms ha 320 ms: nem a rajada explica. Pula para o alvo com fade cruzado. Sabendo a
            // idade do bloco nao ha rajada na conta, e 5 ms ja sao sobra.
            let jump = self.win.1.saturating_sub(self.goal()).min(level - need);
            if jump > if self.aged { HOP / 2 } else { 2 * HOP } {
                self.keep_tail();
                self.r = self.r.wrapping_add(jump);
                (self.err, self.fade_in) = (0., true);
                self.faults += !self.aged as u32;
            }
            self.win = (0, usize::MAX);
        }
        if self.slow.0 >= 3000 {
            // Com a idade, o minimo diz direto o pior atraso de entrega em 30 s: menos de 2 ms, a reserva sobra.
            if self.aged { if self.slow.1 + 96 > self.goal() { self.extra = self.extra.saturating_sub(48); } }
            else if self.slow.1 > HOP { self.extra = self.extra.saturating_sub(120); }
            self.slow = (0, usize::MAX);
        }
        for (i, o) in out.iter_mut().enumerate() {
            let p = self.frac + i as f64 * step;
            let k = p as usize;
            let at = self.r.wrapping_add(k).wrapping_sub(TAPS / 2 - 1) & self.mask;
            *o = dot(self.buf[at..at + TAPS].try_into().unwrap(), &self.sinc, p - k as f64);
        }
        let p = self.frac + HOP as f64 * step;
        self.r = self.r.wrapping_add(p as usize);
        self.frac = p.fract();
        if self.fade_in || self.has_tail {
            for (i, o) in out[..FADE].iter_mut().enumerate() { *o *= fade(i); }
            self.fade_in = false;
        }
        self.mix_tail(out);
        true
    }
    /// Amostras na fila agora (= latencia, em amostras, do que sair no proximo `pull`).
    pub fn available(&self) -> usize { self.w.wrapping_sub(self.r) }
    /// Alvo atual, com a reserva aprendida.
    pub fn target(&self) -> usize { self.goal() }
    /// Correcao de relogio em uso, em ppm (positivo = a fonte e mais rapida).
    pub fn drift_ppm(&self) -> f32 { (self.corr * 1e6) as f32 }
    /// Faltas + sobras tratadas desde `new`. Fonte que para de mandar conta uma vez.
    pub fn faults(&self) -> u32 { self.faults }
    /// Esvazia e esquece a deriva (troca de dispositivo). Corta seco: chamar com a saida em silencio.
    pub fn clear(&mut self) {
        self.buf.fill(0.);
        (self.w, self.r, self.frac, self.extra, self.faults, self.stall) = (0, 0, 0., 0, 0, 0);
        (self.playing, self.fade_in, self.started, self.has_tail) = (false, false, false, false);
        (self.err, self.integ, self.corr) = (0., 0., 0.);
        (self.win, self.slow) = ((0, usize::MAX), (0, usize::MAX));
    }
}
/// Alocador que conta alocacoes por thread. So existe em `cargo test`; os outros modulos podem usar `conta`.
#[cfg(test)]
pub(crate) mod aloc {
    use std::{alloc::{GlobalAlloc, Layout, System}, cell::Cell};
    thread_local!(static N: Cell<u64> = const { Cell::new(0) });
    struct Conta;
    fn mais() { let _ = N.try_with(|n| n.set(n.get() + 1)); }
    unsafe impl GlobalAlloc for Conta {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 { mais(); System.alloc(l) }
        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 { mais(); System.alloc_zeroed(l) }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 { mais(); System.realloc(p, l, n) }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) { mais(); System.dealloc(p, l) }
    }
    #[global_allocator]
    static A: Conta = Conta;
    /// Alocacoes + liberacoes feitas por `f` nesta thread.
    pub fn conta(f: impl FnOnce()) -> u64 { let a = N.with(|n| n.get()); f(); N.with(|n| n.get()) - a }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;
    fn sine(f: f64, a: f64, n: usize) -> Vec<f32> { (0..n).map(|i| ((i as f64 * f / 48000. * TAU).sin() * a) as f32).collect() }
    fn mix(v: &[f32], a: Option<&[f32]>, g: f32) -> Vec<f32> {
        let mut m = Mixer::new();
        (0..v.len() / HOP).flat_map(|k| { let r = k * HOP..(k + 1) * HOP; let mut b: [f32; HOP] = v[r.clone()].try_into().unwrap(); m.process(&mut b, 1., a.map(|a| a[r].try_into().unwrap()), g); b }).collect()
    }
    /// Residuo (dB) depois de tirar o seno de frequencia `f` (minimos quadrados, com DC).
    fn residuo(x: &[f32], f: f64) -> f64 {
        let n = x.len() as f64;
        let (mut c, mut s) = (0., 0.);
        for (i, v) in x.iter().enumerate() { let p = i as f64 * f / 48000. * TAU; c += *v as f64 * p.cos(); s += *v as f64 * p.sin(); }
        let (c, s) = (c * 2. / n, s * 2. / n);
        let e: f64 = x.iter().enumerate().map(|(i, v)| { let p = i as f64 * f / 48000. * TAU; (*v as f64 - c * p.cos() - s * p.sin()).powi(2) }).sum::<f64>() / n;
        10. * (e / ((c * c + s * s) / 2.)).log10()
    }
    struct Rng(u32);
    impl Rng { fn next(&mut self) -> f32 { self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223); (self.0 >> 8) as f32 / (1 << 24) as f32 } }
    #[test]
    fn limitador_intacto_abaixo_do_teto() {
        let v = sine(200., 0.89, 48000);
        let y = mix(&v, None, 1.);
        assert_eq!(y[MIX_LATENCY..], v[..v.len() - MIX_LATENCY]);
        let (v, a) = (sine(200., 0.5, 48000), sine(333., 0.38, 48000));
        let y = mix(&v, Some(&a), 1.);
        let e = (24000..47000).map(|i| (y[i + MIX_LATENCY] - v[i] - a[i]).abs()).fold(0., f32::max);
        println!("erro da soma abaixo do teto {e:e}");
        assert!(e < 2e-5);
    }
    #[test]
    fn limitador_nunca_passa_do_teto() {
        let mut r = Rng(5);
        let n = 480 * 2000;
        let mut amp = (0., 0.);
        let (mut v, mut a) = (vec![], vec![]);
        for i in 0..n {
            if i % 700 == 0 { amp = (r.next().powi(3) * 6., r.next().powi(3) * 6.); }
            v.push((r.next() * 2. - 1.) * amp.0);
            a.push((r.next() * 2. - 1.) * amp.1);
        }
        v[5000] = f32::NAN; a[9000] = f32::INFINITY; v[9100] = 1e30;
        let y = mix(&v, Some(&a), 2.);
        let p = y.iter().fold(0f32, |m, x| m.max(x.abs()));
        println!("pico {:.4} dBFS", 20. * p.log10());
        assert!(y.iter().all(|x| x.is_finite()) && p <= CEILING);
    }
    #[test]
    fn limitador_transparente() {
        for f in [60., 100., 1000.] {
            let y = mix(&sine(f, 1.78, 96000), None, 1.);
            let d = residuo(&y[48000..96000], f);
            println!("voz +6 dB acima do teto, {f} Hz: distorcao {d:.1} dB");
            assert!(d < -40.);
        }
    }
    #[test]
    fn volume_da_voz() {
        let go = |m: &mut Mixer, x: &[f32], g: &dyn Fn(usize) -> f32| -> Vec<f32> { x.chunks_exact(HOP).enumerate().flat_map(|(k, c)| { let mut b: [f32; HOP] = c.try_into().unwrap(); m.process(&mut b, g(k), None, 0.); b }).collect() };
        // Sobe a 4 com a etapa lenta trabalhando, volta a 1: de novo bit a bit, e sem degrau no caminho.
        let x = sine(200., 0.4, 48_000 * 20);
        let y = go(&mut Mixer::new(), &x, &|k| if (100..400).contains(&k) { 4. } else { 1. });
        let at = 48_000 * 15;
        assert_eq!(y[at + MIX_LATENCY..], x[at..x.len() - MIX_LATENCY]);
        let d = y.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max);
        println!("maior degrau {d:.4} (seno no teto: {:.4})", CEILING as f64 * TAU * 200. / 48000.);
        assert!(d < 0.03);
        // Abaixar e exato. Aumentar da pelo menos o pedido, ou chega perto do teto.
        for (a, g) in [(0.05, 4f32), (0.05, 0.5), (0.8, 2.), (0.8, 4.)] {
            let y = go(&mut Mixer::new(), &sine(200., a, 96_000), &|_| g);
            let p = y[48_000..].iter().fold(0f32, |m, v| m.max(v.abs()));
            println!("pico {a} com volume {g}: {p:.4}");
            assert!(if g < 1. { (p - a as f32 * g).abs() < 1e-3 * g } else if a < 0.1 { p > a as f32 * g * 0.95 } else { p > 0.7 && p <= CEILING });
        }
        // Ruido em rajadas a +12 dB, com lixo no meio: nunca passa do teto.
        let mut r = Rng(9);
        let mut amp = 0.;
        let mut x: Vec<f32> = (0..HOP * 1000).map(|i| { if i % 900 == 0 { amp = r.next().powi(3) * 2.; } (r.next() * 2. - 1.) * amp }).collect();
        x[7000] = f32::NAN;
        let y = go(&mut Mixer::new(), &x, &|k| [4., 0.5, 2., f32::NAN][k / 7 % 4]);
        assert!(y.iter().all(|v| v.is_finite() && v.abs() <= CEILING));
        // O volume da voz nao mexe no som do app.
        let a: [f32; HOP] = [0.1; HOP];
        let mut m = Mixer::new();
        let mut b = [0.; HOP];
        for _ in 0..50 { b = [0.; HOP]; m.process(&mut b, 4., Some(&a), 1.); }
        assert!((b[479] - 0.1).abs() < 1e-3);
    }
    #[test]
    fn mudo_e_musica_que_abaixa() {
        let mut g = Gate::default();
        let tone = |k: usize, a: f32| -> [f32; HOP] { std::array::from_fn(|i| (((k * HOP + i) as f64 / 48_000. * 200. * TAU).sin() as f32) * a) };
        let mut f = tone(0, 0.2);
        assert!(g.process(&mut f, false, false) == 1. && f == tone(0, 0.2), "sem nada ligado a voz passa identica");
        let mut out = vec![];
        for k in 0..6 { let mut f = tone(k, 0.2); g.process(&mut f, k >= 2 && k < 4, false); out.extend(f); }
        assert!(out[3 * HOP..4 * HOP].iter().all(|v| *v == 0.), "mudo e zero");
        assert_eq!(out[5 * HOP..], tone(5, 0.2), "volta identica");
        assert!(out.windows(2).all(|w| (w[1] - w[0]).abs() < 0.008), "sem estalo");
        let mut run = |n: usize, a: f32, muted: bool| { let mut d = 0.; for k in 0..n { d = g.process(&mut tone(k, a), muted, true) } d };
        assert!(run(30, 0.1, false) < 0.3, "falando: a musica cai em 0,3 s");
        assert!(run(50, 0., false) < 0.3, "pausa entre palavras nao sobe");
        assert!(run(300, 0., false) == 1., "calado: volta inteira");
        assert!(run(100, 0.1, true) == 1., "mudo nao abaixa a musica");
    }
    /// Volume alto: a fala baixa sobe o que foi pedido, a ja forte sobe pouco, e o ruido da pausa nao sobe junto.
    /// Longe, normal ou gritando: a fala sai na mesma altura; a pausa nao sobe, e o silencio nao faz a volta sair alta.
    #[test]
    fn volume_automatico_iguala() {
        let fala = |amp: f32, n: usize| -> Vec<f32> { (0..n).map(|i| { let t = i as f32 / 48_000.; let env = (t * 3.5 * std::f32::consts::PI).sin().max(0.).sqrt(); (1..9).map(|k| (t * 140. * k as f32 * std::f32::consts::TAU).sin() / k as f32).sum::<f32>() * env * amp }).collect() };
        let run = |m: &mut Mixer, x: &[f32]| -> Vec<f32> { x.chunks_exact(HOP).flat_map(|c| { let mut b: [f32; HOP] = c.try_into().unwrap(); m.process(&mut b, 4., None, 0.); b }).collect() };
        let nivel = |v: &[f32]| { let mut l: Vec<f32> = v.chunks_exact(HOP).map(level_db).collect(); l.sort_by(f32::total_cmp); l[l.len() * 3 / 4] };
        let mut out = vec![];
        for amp in [0.012f32, 0.05, 0.2, 0.55] {
            let mut m = Mixer::new();
            m.auto = true;
            let x = fala(amp, 48_000 * 8);
            let y = run(&mut m, &x);
            out.push(nivel(&y[48_000 * 4..]));
            println!("entrou {:.1} dBFS, saiu {:.1} dBFS", nivel(&x[48_000 * 4..]), out.last().unwrap());
            let before = level_db(&y[48_000 * 5..48_000 * 8]);
            // um minuto com a tecla solta, e de volta
            run(&mut m, &vec![0.; 48_000 * 60]);
            let back = level_db(&run(&mut m, &fala(amp, 48_000 * 2))[..48_000 * 2]);
            assert!((back - before).abs() < 2., "voltou em {back:.1}, estava em {before:.1}");
            // chiado fraco na pausa: nao sobe
            let hiss: Vec<f32> = (0..48_000 * 3).map(|i| ((i * 7919 % 1013) as f32 / 506. - 1.) * amp * 0.004).collect();
            let z = run(&mut m, &hiss);
            assert!(level_db(&z[96_000..]) < level_db(&hiss[96_000..]) + 1.);
        }
        // ventilador com o filtro desligado, 20 dB abaixo da voz: antes ele subia aos poucos ate a altura dela
        let fan = |n: usize| -> Vec<f32> { let mut r = Rng(9); (0..n).map(|_| r.next() * 0.0097).collect() };
        let mut m = Mixer::new();
        m.auto = true;
        let ruido = level_db(&fan(48_000));
        let mix: Vec<f32> = fala(0.05, 48_000 * 6).iter().zip(fan(48_000 * 6)).map(|(a, b)| a + b).collect();
        let voz = nivel(&run(&mut m, &mix)[96_000..]);
        let z = run(&mut m, &fan(48_000 * 15));
        let (cedo, tarde) = (level_db(&z[48_000..96_000]), level_db(&z[48_000 * 14..]));
        println!("com ventilador: voz {voz:.1}; ruido entrou {ruido:.1}, saiu {cedo:.1} e, 15 s depois, {tarde:.1}");
        assert!((voz - STEADY).abs() < 5. && cedo < ruido + 1.5 && tarde < ruido + 1.5);
        let (lo, hi) = out.iter().fold((0f32, -99f32), |(a, b), v| (a.min(*v), b.max(*v)));
        assert!(hi - lo < 4., "{out:?}");
        assert!(out.iter().all(|v| (*v - STEADY).abs() < 5.), "{out:?}");
    }
    #[test]
    fn volume_nao_sobe_o_ruido() {
        let mut r = Rng(3);
        for (a, ganho) in [(0.05, 11.9), (0.3, 2.)] {
            let fala = sine(200., a, 48_000 * 3);
            let mut x = fala.clone();
            x.extend((0..48_000 * 3).map(|_| (r.next() - 0.5) * a as f32 * 0.004));
            let mut m = Mixer::new();
            let y: Vec<f32> = x.chunks_exact(HOP).flat_map(|c| { let mut b: [f32; HOP] = c.try_into().unwrap(); m.process(&mut b, 4., None, 0.); b }).collect();
            let g = |t: std::ops::Range<usize>| { let e = |v: &[f32]| v[t.clone()].iter().map(|s| (*s as f64).powi(2)).sum::<f64>(); 10. * (e(&y) / e(&x)).log10() };
            let (f, p) = (g(48_000..140_000), g(48_000 * 5..48_000 * 6));
            println!("fala com pico {a}: {f:+.1} dB; pausa {p:+.1} dB");
            assert!(f >= ganho && p < 0.5 && p > -0.5);
        }
    }
    /// No maximo, a fala chega ao mesmo volume alto com microfone fraco ou forte; no meio do controle, no meio do caminho.
    #[test]
    fn volume_alcanca_microfone_fraco() {
        // Silabas de 200 ms com pausas, como fala.
        let fala = |a: f64| -> Vec<f32> { (0..48_000 * 6).map(|i| { let t = i as f64 / 48_000.; let env = (t * 3.5 * TAU / 2.).sin().max(0.); ((1..9).map(|h| (t * 160. * h as f64 * TAU).sin() / h as f64).sum::<f64>() * env * a) as f32 }).collect() };
        let nivel = |x: &[f32]| { let mut v: Vec<f32> = x[48_000 * 2..].chunks_exact(HOP).map(level_db).collect(); v.sort_by(f32::total_cmp); v[v.len() * 3 / 4] };
        for a in [0.008, 0.03, 0.12] {
            let x = fala(a);
            let run = |g: f32| -> Vec<f32> { let mut m = Mixer::new(); x.chunks_exact(HOP).flat_map(|c| { let mut b: [f32; HOP] = c.try_into().unwrap(); m.process(&mut b, g, None, 0.); b }).collect() };
            let (n, meio, max) = (nivel(&x), nivel(&run(2.)), nivel(&run(4.)));
            println!("fala a {n:.1} dBFS: em 200% {meio:.1}, em 400% {max:.1}");
            assert!((-20. ..-9.).contains(&max) && meio > n + 2. && max > meio);
        }
    }
    /// Fala aumentada. Devolve (pico, distorcao em dB, reducao media / p95 / maxima em dB, balanco em dB).
    /// Distorcao: o que sobra depois de descontar um ganho por trecho de 20 ms, que o ouvido le como volume.
    /// Balanco: quanto a reducao muda de um trecho de 50 ms com voz para o seguinte.
    fn mede(x: &[f32], g: f32, com: bool) -> (f32, f64, [f64; 3], f64) {
        let mut m = Mixer::new();
        let mut y = vec![];
        for c in x.chunks_exact(HOP) {
            let mut b: [f32; HOP] = c.try_into().unwrap();
            m.clear.off = true; // a clareza muda o timbre de proposito
            if com { m.process(&mut b, g, None, 0.) } else { for v in &mut b { *v *= g } m.process(&mut b, 1., None, 0.) }
            y.extend(b);
        }
        let y = &y[MIX_LATENCY..];
        let x: Vec<f64> = x[..y.len()].iter().map(|v| (v * g) as f64).collect();
        let alto = x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64;
        let (mut e, mut t) = (0., 0.);
        for k in (0..x.len() - 960).step_by(480).skip(4) {
            let w = |i: usize| 0.5 - 0.5 * (i as f64 / 960. * TAU).cos();
            let (mut a, mut b) = (0., 1e-12);
            for i in 0..960 { a += w(i) * x[k + i] * y[k + i] as f64; b += w(i) * x[k + i] * x[k + i]; }
            let q = a / b;
            for i in 0..960 { e += w(i) * (y[k + i] as f64 - q * x[k + i]).powi(2); t += w(i) * (q * x[k + i]).powi(2); }
        }
        let mut red: Vec<f64> = vec![];
        let (mut sw, mut prev) = (vec![], None);
        for (a, b) in x.chunks_exact(2400).zip(y.chunks_exact(2400)).skip(1) {
            let (p, o): (f64, f64) = (a.iter().map(|v| v * v).sum(), b.iter().map(|v| (*v as f64).powi(2)).sum());
            if p / 2400. < alto * 0.05 { prev = None; continue; }
            let d = 10. * (p / o).log10();
            if let Some(q) = prev { sw.push((d - q as f64).abs()); }
            prev = Some(d);
            red.push(d);
        }
        let med = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
        let bal = med(&sw);
        let m = med(&red);
        red.sort_by(f64::total_cmp);
        (y.iter().fold(0., |a, v| a.max(v.abs())), 10. * (e / t).log10(), [m, red[red.len() * 95 / 100], red[red.len() - 1]], bal)
    }
    /// Fala de arquivo: `NITIDO_FALA=<wav mono 48 kHz 16 bits>`.
    #[test]
    #[ignore = "precisa de arquivo .wav"]
    fn volume_em_fala_real() {
        let mut w = hound::WavReader::open(std::env::var("NITIDO_FALA").unwrap()).unwrap();
        let x: Vec<f32> = w.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.).collect();
        let pk = x.iter().fold(0f32, |a, v| a.max(v.abs()));
        for db in [-30f32, -12., -3.] {
            let x: Vec<f32> = x.iter().map(|v| v / pk * 10f32.powf(db / 20.)).collect();
            for g in [1f32, 1.9953, 3.9811] {
                let nivel = |v: &[f32]| { let mut l: Vec<f32> = v.chunks_exact(HOP).map(level_db).collect(); l.sort_by(f32::total_cmp); (l[l.len() * 4 / 10], l[l.len() * 9 / 10]) };
                let mut m = Mixer::new();
                let y: Vec<f32> = x.chunks_exact(HOP).flat_map(|c| { let mut b: [f32; HOP] = c.try_into().unwrap(); m.process(&mut b, g, None, 0.); b }).collect();
                let (a, b) = (nivel(&x), nivel(&y));
                println!("   nivel com clareza: trechos fracos {:.1} -> {:.1} dBFS, fortes {:.1} -> {:.1} dBFS", a.0, b.0, a.1, b.1);
                for com in [false, true] {
                    let (p, d, r, b) = mede(&x, g, com);
                    println!("pico {db} dBFS, volume {:+.0} dB, {}: pico {:.2} dBFS, distorcao {d:.1} dB, reducao media {:.1} p95 {:.1} max {:.1} dB, balanco {b:.2} dB", 20. * g.log10(), if com { "duas etapas" } else { "so limitador" }, 20. * p.log10(), r[0], r[1], r[2]);
                }
            }
        }
    }
    #[test]
    fn app_nao_bombeia_a_voz() {
        let (v, a) = (sine(200., 0.6, 96000), sine(3000., 1., 96000));
        let y = mix(&v, Some(&a), 2.);
        let amp = |f: f64| { let (mut c, mut s) = (0., 0.); for i in 48000..96000 { let p = i as f64 * f / 48000. * TAU; c += y[i] as f64 * p.cos(); s += y[i] as f64 * p.sin(); } (c * c + s * s).sqrt() / 24000. };
        println!("voz 0,6 com app no dobro do maximo: voz sai {:.4}, app {:.3}", amp(200.), amp(3000.));
        assert!((amp(200.) - 0.6).abs() < 0.01);
    }
    #[test]
    fn app_entra_e_sai_sem_estalo() {
        let a: [f32; HOP] = std::array::from_fn(|i| ((i as f64 * 100. / 48000. * TAU).cos() * 0.5) as f32);
        let mut m = Mixer::new();
        let mut y = vec![];
        for k in 0..60 { let mut b = [0.; HOP]; m.process(&mut b, 1., (k % 20 < 10).then_some(&a), if k % 2 == 0 { 0.5 } else { 1.5 }); y.extend(b); }
        let d = y.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max);
        println!("maior degrau {d:.4}");
        assert!(d < 0.02);
    }
    #[test]
    fn reamostrador_num_seno() {
        for (f, lim) in [(100., -90.), (1000., -90.), (5000., -85.), (10000., -80.), (16000., -75.), (19000., -65.)] {
            let mut q = DriftFifo::new(960);
            q.push(&sine(f, 0.5, 3840));
            q.pull(&mut [0.; HOP]);
            (q.r, q.frac) = (100, 0.);
            let mut o = [0.; HOP];
            // Janela longa em pedacos, com passo fixo de +500 ppm, direto no interpolador.
            let mut y = vec![];
            for i in 0..3000 { let p = 100. + i as f64 * 1.0005; let k = p as usize; y.push(dot(q.buf[k - 15..k + 17].try_into().unwrap(), &q.sinc, p - k as f64)); }
            let e: f64 = y.iter().enumerate().map(|(i, v)| (*v as f64 - ((100. + i as f64 * 1.0005) * f / 48000. * TAU).sin() * 0.5).powi(2)).sum::<f64>() / y.len() as f64;
            let d = 10. * (e / 0.125).log10();
            println!("{f} Hz a +500 ppm: THD+N {d:.1} dB");
            assert!(d < lim);
            q.pull(&mut o);
        }
    }
    /// Fonte com relogio `ppm` e blocos de `sizes`; devolve (saida, niveis antes de cada pull).
    fn simula(q: &mut DriftFifo, ppm: f64, sizes: &[usize], secs: usize, f: f64) -> (Vec<f32>, Vec<usize>) {
        let (mut sent, mut k, mut y, mut lv) = (0usize, 0usize, vec![], vec![]);
        for n in 0..secs * 100 {
            let due = (n + 1) as f64 * 480. * (1. + ppm * 1e-6);
            while (sent + sizes[k % sizes.len()]) as f64 <= due {
                let s: Vec<f32> = (sent..sent + sizes[k % sizes.len()]).map(|i| ((i as f64 * f / 48000. * TAU).sin() * 0.5) as f32).collect();
                q.push(&s);
                sent += s.len();
                k += 1;
            }
            lv.push(q.available());
            let mut o = [0.; HOP];
            q.pull(&mut o);
            y.extend(o);
        }
        (y, lv)
    }
    #[test]
    fn deriva_longa() {
        let casos: [(f64, &[usize]); 7] = [(500., &[480]), (-500., &[480]), (0., &[480]), (50., &[480]), (300., &[441, 448, 512]), (-500., &[128]), (-300., &[960, 480, 1056, 96])];
        for (ppm, sizes) in casos {
            let mut q = DriftFifo::new(1440);
            let (y, lv) = simula(&mut q, ppm, sizes, 600, 1000.);
            let fim = &lv[30000..];
            let m = fim.iter().sum::<usize>() as f64 / fim.len() as f64;
            let worst = y[48000..].chunks_exact(4800).map(|c| c.windows(3).map(|w| (w[0] as f64 + w[2] as f64 - 2. * (TAU / 48.).cos() * w[1] as f64).abs()).fold(0., f64::max)).fold(0., f64::max);
            println!("{ppm} ppm {sizes:?}: nivel medio {m:.0} (min {} max {}), correcao {:.0} ppm, faltas {}, maior desvio do seno {worst:.6}", fim.iter().min().unwrap(), fim.iter().max().unwrap(), q.drift_ppm(), q.faults());
            assert_eq!(q.faults(), 0);
            assert!((m - 1440.).abs() < 60.);
            assert!(worst < 2e-4);
        }
    }
    /// A saida da call: blocos do microfone irregulares, saida em qualquer posicao entre eles, relogios diferentes.
    #[test]
    fn atraso_fixo_em_qualquer_fase() {
        for (ppm, fase) in [(0., 5.), (0., 100.), (0., 200.), (0., 300.), (0., 470.), (150., 50.), (-150., 400.), (500., 0.)] {
            let (alvo, espera) = (833usize, 288.);
            let mut q = DriftFifo::new(alvo);
            let mut r = Rng(11);
            let chega = |k: usize, r: &mut Rng| (k + 1) as f64 * 480. * (1. - ppm * 1e-6) + if k % 50 == 7 { 110. } else { r.next() as f64 * 40. };
            let (mut k, mut prox, mut veio) = (0, 480., 0.);
            let (mut faltas, mut lv) = (0, vec![]);
            for n in 0..30_000usize {
                let grade = (n + 2) as f64 * 480. + fase;
                loop {
                    let falta = !q.ready((grade - veio) as isize);
                    if prox <= grade || falta && prox <= grade + espera { q.push(&[0.1; HOP]); veio = prox; k += 1; prox = chega(k, &mut r); } else { break }
                }
                let idade = (grade - veio) as isize;
                let antes = q.available() as isize + idade;
                let ok = q.pull_at(&mut [0.; HOP], idade);
                if n > 50 { faltas += !ok as u32; lv.push(antes as f64) }
            }
            let fim = &lv[20_000..];
            let m = fim.iter().sum::<f64>() / fim.len() as f64;
            println!("{ppm} ppm, fase {fase}: atraso {m:.0}, faltas {faltas}, alvo {}", q.target());
            assert!(faltas == 0 && (m - alvo as f64).abs() < 60.);
        }
    }
    #[test]
    fn latencia_medida() {
        for alvo in [600usize, 960, 1440, 2400] {
            let mut q = DriftFifo::new(alvo);
            let (mut out, mut pk) = (vec![], 0usize);
            for n in 0..1000 {
                // Blocos de 160 dentro do quadro, um pulso isolado no quadro 900.
                for b in 0..3 { let mut s = [0.; 160]; if n == 900 && b == 0 { s[0] = 1.; pk = n * 480; } q.push(&s); }
                let mut o = [0.; HOP];
                q.pull(&mut o);
                out.extend(o);
            }
            let at = (0..out.len()).max_by(|&a, &b| out[a].total_cmp(&out[b])).unwrap();
            // O quadro n sai depois de a entrada n ter chegado inteira: +480.
            println!("alvo {alvo}: latencia medida {} amostras", at + 480 - pk);
            assert!((at + 480 - pk).abs_diff(alvo) < 150);
        }
    }
    #[test]
    fn falta_e_volta_sem_estalo() {
        let mut q = DriftFifo::new(960);
        let mut y = vec![];
        let (mut i, mut faltou) = (0usize, 0);
        for n in 0..3000 {
            let para = n % 300 > 200 && n % 300 < 240 || n % 97 == 0;
            if !para { let s: [f32; HOP] = std::array::from_fn(|k| (((i + k) as f64 * 300. / 48000. * TAU).sin() * 0.5) as f32); q.push(&s); }
            i += HOP;
            let mut o = [0.; HOP];
            faltou += !q.pull(&mut o) as u32;
            y.extend(o);
        }
        let d = y.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max);
        println!("maior degrau {d:.4} (o proprio seno faz 0.0196); quadros sem som {faltou}, faltas {}, alvo aprendido {}", q.faults(), q.target());
        assert!(d < 0.045);
    }
    #[test]
    fn sobra_controlada() {
        let mut q = DriftFifo::new(960);
        let mut y = vec![];
        let mut i = 0usize;
        let mut envia = |q: &mut DriftFifo, n: usize| { let s: Vec<f32> = (i..i + n).map(|k| ((k as f64 * 300. / 48000. * TAU).sin() * 0.5) as f32).collect(); i += n; q.push(&s) };
        for n in 0..1000 {
            envia(&mut q, HOP);
            if n == 300 { envia(&mut q, 6000); }
            if n == 600 { for _ in 0..50 { envia(&mut q, 4096); } }
            if n == 800 { envia(&mut q, 500_000); }
            let mut o = [0.; HOP];
            q.pull(&mut o);
            if n == 370 || n == 670 || n == 870 { println!("quadro {n}: nivel {}", q.available()); assert!(q.available() < 960 + HOP); }
            y.extend(o);
        }
        let d = y.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max);
        println!("maior degrau {d:.4}");
        assert!(d < 0.045);
    }
    #[test]
    fn rajada_grande_aprende_reserva() {
        let mut q = DriftFifo::new(960);
        let (y, _) = simula(&mut q, 100., &[1920], 120, 500.);
        let antes = q.faults();
        simula(&mut q, 100., &[1920], 120, 500.);
        println!("rajada de 40 ms com alvo de 20 ms: faltas {antes}, depois {}, alvo {}", q.faults() - antes, q.target());
        assert!(y.iter().all(|v| v.is_finite()));
        assert!(q.faults() - antes <= 2);
    }
    #[test]
    fn zero_alocacao() {
        let (mut q, mut m) = (DriftFifo::new(960), Mixer::new());
        let s = vec![0.9f32; 5000];
        let big = vec![0.9f32; 200_000];
        let n = aloc::conta(|| {
            for k in 0..5000usize {
                q.push(&s[..k * 37 % 1000]);
                if k == 2000 { q.push(&big); }
                if k == 3000 { q.clear(); }
                let mut o = [0.; HOP];
                let ok = q.pull(&mut o);
                let mut v = [0.8; HOP];
                m.process(&mut v, 1. + (k % 3) as f32, ok.then_some(&o), 1.5);
            }
        });
        assert_eq!(n, 0);
        assert!(aloc::conta(|| drop(std::hint::black_box(vec![1u8; 10]))) == 2);
    }
    #[test]
    fn custo() {
        let mut q = DriftFifo::new(960);
        let mut m = Mixer::new();
        let s = [0.9f32; HOP];
        let (mut a, mut b) = (0., 0.);
        for _ in 0..20000 {
            let mut o = [0.; HOP];
            let t = std::time::Instant::now();
            q.push(&s); q.pull(&mut o);
            a += t.elapsed().as_secs_f64();
            let mut v = s;
            let t = std::time::Instant::now();
            m.process(&mut v, 1., Some(&o), 1.);
            b += t.elapsed().as_secs_f64();
        }
        println!("por quadro: fifo {:.1} us, mixer limitando {:.1} us", a * 50., b * 50.);
    }
}
