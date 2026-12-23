//! Cancelamento de eco: AEC3 do WebRTC (crate `sonora-aec3`) em volta de um caminho direto intacto.
//!
//! O AEC3 trabalha em blocos de 64 amostras a 16 kHz, com 3 bandas (0-8, 8-16 e 16-24 kHz) e escala
//! de inteiro de 16 bits (±32768). O crate não traz o banco de filtros, então ele está aqui.
//!
//! Em vez de entregar a voz remontada pelas bandas, somamos ao microfone apenas a **diferença** que o
//! AEC3 fez: `saída = mic atrasado + síntese(processado − original)`. Quando ele não mexe em nada, a
//! voz sai idêntica à entrada, só atrasada.
//!
//! # Para o motor
//! - `process()` atrasa o microfone em [`LATENCY`] amostras (cerca de 7 ms). Com o eco desligado, não
//!   chame `process()`: ligar ou desligar muda a latência, então faça uma transição curta.
//! - `reference` é o loopback da saída padrão, em mono e na escala ±1, capturado no mesmo período do
//!   `mic`. O que importa é quanto o eco chega ao `mic` DEPOIS de passar pela `reference`: a faixa
//!   aceita é de 5 a [`MAX_ECHO_DELAY_MS`] ms. Nunca atrase a referência além do microfone: eco que chega
//!   antes dela não pode ser cancelado. Na dúvida, atrase o microfone, não a referência.
//! - O atraso exato é estimado aqui, mas precisa ser estável: não descarte nem repita quadros de um só
//!   lado. Se o loopback não entregar nada (nada tocando), passe zeros.
//! - Se o atraso der um salto (troca de dispositivo, falha no stream), chame `reset()`: reaprender do
//!   zero leva cerca de 2 s, contra vários segundos de eco esperando a correção sozinha. Ele aloca
//!   (cerca de 0,15 ms), então não é para cada quadro.
//! - Os dois relógios precisam andar juntos (DriftFifo): a deriva que sobrar deve ficar abaixo de 50 ppm.
use crate::{HOP, SR};
use sonora_aec3::{
    block::Block, block_processor::BlockProcessor, common::BLOCK_SIZE, config::EchoCanceller3Config,
};

/// Atraso que `process()` acrescenta ao microfone, em amostras de 48 kHz:
/// banco de filtros (47) + ajuste de quadro para bloco (32 × 3) + sobreposição do supressor (64 × 3).
pub const LATENCY: usize = (TAPS - 1) + (FIFO_LAG + BLOCK_SIZE) * BANDS;
/// Maior atraso referência → microfone aceito, em ms (medido nos testes).
pub const MAX_ECHO_DELAY_MS: usize = 400;

const BANDS: usize = 3;
const TAPS: usize = 48;
/// Amostras por banda em um quadro.
const FRAME: usize = HOP / BANDS;
/// 160 não é múltiplo de 64: a sobra máxima entre quadros é de 32 amostras.
const FIFO_LAG: usize = 32;
const BLOCK_MS: usize = 4;
/// Fundo de escala dentro do AEC3. O √3 compensa o ganho das bandas do banco ortonormal, para que
/// ±1 no microfone vire ±32768 em cada banda (e não estoure o limite do supressor).
const SCALE: f32 = 32768.0 / 1.732_050_8;
/// Abaixo disso (−90 dBFS) a referência conta como silêncio.
const SILENCE: f32 = 1.0;
/// Blocos de 4 ms de referência muda antes de dispensar o AEC3. Precisa cobrir toda a memória dele
/// (0,71 s), para que retomar equivalha a ter ficado em silêncio.
const IDLE_BLOCKS: u32 = 250;

/// Metade do protótipo simétrico do banco cosseno-modulado (pseudo-QMF, 3 bandas, 48 coeficientes).
/// Erro de reconstrução abaixo de −100 dB e rejeição acima de 80 dB fora da banda vizinha.
#[allow(clippy::excessive_precision)]
const PROTO: [f32; TAPS / 2] = [
    -1.558678938e-05, -3.860205110e-05, -6.599480074e-05, -8.533839109e-05,
    -1.231112528e-04, -2.171771008e-04, -3.416431498e-04, -3.076148994e-04,
    2.534044314e-04, 1.676294363e-03, 3.842313401e-03, 5.740203396e-03,
    5.431764107e-03, 7.793002734e-04, -9.075274436e-03, -2.205956314e-02,
    -3.237383012e-02, -3.148067596e-02, -1.108699398e-02, 3.280446054e-02,
    9.659675391e-02, 1.684413800e-01, 2.311187489e-01, 2.676924289e-01,
];

type Bands = [[f32; FRAME]; BANDS];

fn filters() -> [[f32; TAPS]; BANDS] {
    use std::f64::consts::PI;
    let mut h = [[0.0; TAPS]; BANDS];
    for (k, h) in h.iter_mut().enumerate() {
        let phase = if k % 2 == 0 { PI / 4.0 } else { -PI / 4.0 };
        for (n, c) in h.iter_mut().enumerate() {
            let t = n as f64 - (TAPS - 1) as f64 / 2.0;
            let p = PROTO[n.min(TAPS - 1 - n)] as f64;
            *c = (6f64.sqrt() * p * (PI / 3.0 * (k as f64 + 0.5) * t + phase).cos()) as f32;
        }
    }
    h
}

/// Somas parciais em 8 colunas: uma soma só, em ordem, impede o compilador de usar SIMD.
#[inline]
fn dot(a: &[f32; TAPS], b: &[f32; TAPS]) -> f32 {
    let mut s = [0.0f32; 8];
    for c in 0..TAPS / 8 {
        for l in 0..8 {
            s[l] += a[c * 8 + l] * b[c * 8 + l];
        }
    }
    (s[0] + s[4]) + (s[1] + s[5]) + ((s[2] + s[6]) + (s[3] + s[7]))
}

/// Divide 48 kHz em 3 bandas de 16 kHz. Os filtros já ficam invertidos no tempo.
struct Analysis {
    rev: [[f32; TAPS]; BANDS],
    buf: [f32; TAPS - 1 + HOP],
}
impl Analysis {
    fn new() -> Self {
        let mut rev = filters();
        rev.iter_mut().for_each(|h| h.reverse());
        Self { rev, buf: [0.0; TAPS - 1 + HOP] }
    }
    fn process(&mut self, x: &[f32; HOP], out: &mut Bands) {
        self.buf[TAPS - 1..].copy_from_slice(x);
        for (h, out) in self.rev.iter().zip(out) {
            for (m, o) in out.iter_mut().enumerate() {
                *o = dot(h, self.buf[m * BANDS..][..TAPS].try_into().unwrap()) * SCALE;
            }
        }
        self.buf.copy_within(HOP.., 0);
    }
}

/// Junta as 3 bandas. Análise + síntese atrasam TAPS − 1 amostras.
struct Synthesis {
    /// Filtros de síntese (os de análise invertidos no tempo).
    f: [[f32; TAPS]; BANDS],
    acc: [f32; TAPS - 1 + HOP],
}
impl Synthesis {
    fn new() -> Self {
        let mut f = filters();
        f.iter_mut().for_each(|h| h.reverse());
        Self { f, acc: [0.0; TAPS - 1 + HOP] }
    }
    /// Soma as bandas a `out`.
    fn add(&mut self, bands: &Bands, out: &mut [f32; HOP]) {
        for (f, band) in self.f.iter().zip(bands) {
            for (m, &v) in band.iter().enumerate() {
                let v = v / SCALE;
                for (a, c) in self.acc[m * BANDS..].iter_mut().zip(f) {
                    *a += v * c;
                }
            }
        }
        for (o, a) in out.iter_mut().zip(&self.acc) {
            *o += a;
        }
        self.acc.copy_within(HOP.., 0);
        self.acc[TAPS - 1..].fill(0.0);
    }
}

/// Tira o nível contínuo (1ª ordem, 5 Hz: inaudível) e valores inválidos, que envenenariam os filtros.
#[derive(Default)]
struct Clean {
    x1: f32,
    y1: f32,
}
impl Clean {
    fn run(&mut self, src: &[f32; HOP], dst: &mut [f32; HOP]) {
        const R: f32 = 1.0 - 2.0 * std::f32::consts::PI * 5.0 / SR as f32;
        for (d, &x) in dst.iter_mut().zip(src) {
            let x = if x.is_finite() { x.clamp(-4.0, 4.0) } else { 0.0 };
            let y = x - self.x1 + R * self.y1;
            self.x1 = x;
            self.y1 = if y.abs() < 1e-15 { 0.0 } else { y };
            *d = self.y1;
        }
    }
}

/// Decide quanto da supressão do AEC3 usar.
///
/// O AEC3 tira o eco em duas etapas: um filtro linear, que subtrai o eco e quase não toca na voz, e um
/// supressor espectral, que limpa o resto mas engole a voz local quando os dois falam juntos. Aqui o
/// supressor só atua enquanto o que sobrou do filtro linear parece ser resto de eco.
///
/// "Parecer eco" é ter a energia que a referência explica. A fração que escapa é aprendida em cada
/// faixa de frequência de dois jeitos: por um quantil baixo de sobra/referência (que ignora os trechos
/// com voz local) e pela correlação entre os envelopes (eco que mudou). A voz local não acompanha a
/// referência, então quase não entra na conta.
struct NearVoice {
    zones: [Zone; ZONES],
    /// Energia da referência por bloco e faixa, para alinhar com o atraso do eco.
    history: [[f32; ZONES]; HISTORY],
    pos: usize,
    delay: usize,
    hold: u32,
    amount: f32,
    /// Confiança no filtro linear: cai a 0 enquanto ele piora o som (eco que acabou de mudar).
    trust: f32,
}
struct Zone {
    /// Passa-faixa (b0, a1, a2) e memórias da sobra, da referência e do microfone.
    coef: [f32; 3],
    mem: [[f32; 4]; 3],
    /// Energias suavizadas.
    rest: f32,
    rest_slow: f32,
    mic_slow: f32,
    far: f32,
    far_slow: f32,
    /// Referência recente, com a queda da reverberação.
    tail: f32,
    /// Ruído de fundo na sobra.
    floor: f32,
    /// Quantis de sobra/referência e microfone/referência, em dB.
    leak_db: f32,
    echo_db: f32,
    seen: f32,
    /// Médias móveis das amplitudes: sobra, referência, seus quadrados e o produto.
    mean: [f32; 5],
}
const ZONES: usize = 5;
/// Centro das faixas, em Hz, e o peso de cada uma: os agudos têm menos energia, mas importam igual.
const CENTER: [f64; ZONES] = [300.0, 700.0, 1400.0, 2600.0, 4800.0];
const WEIGHT: [f32; ZONES] = [0.3, 1.0, 2.0, 4.0, 6.0];
/// Mais que o maior atraso que o AEC3 estima, em blocos de 4 ms.
const HISTORY: usize = 192;
/// Queda da reverberação por bloco (0,6 dB a cada 4 ms).
const TAIL: f32 = 0.87;
/// Energia mínima da referência para aprender (cerca de −66 dBFS).
const ACTIVE: f32 = 256.0;
/// Memória da correlação: cerca de 0,6 s.
const CORR_RATE: f32 = 1.0 / 150.0;
/// Quantil seguido e seu passo em dB por bloco.
const QUANTILE: f32 = 0.25;
const STEP_DB: f32 = 0.03;
/// Sobra dividida pelo resto de eco esperado: abaixo de LO é eco, acima de HI é voz (potência).
/// Aumentar os dois tira mais eco e engole mais voz.
const VOICE_LO: f32 = 5.0;
const VOICE_HI: f32 = 15.0;
/// 200 ms de espera e 40 ms de rampa ao voltar a suprimir.
const HOLD_BLOCKS: u32 = 50;
const RELEASE: f32 = 0.1;

fn quantile(q: &mut f32, value: f32, step: f32) {
    *q += if value < *q { QUANTILE - 1.0 } else { QUANTILE } * step;
    *q = q.clamp(-40.0, 0.0);
}

impl Zone {
    fn new(center: f64) -> Self {
        // Biquad passa-faixa com Q = 1,2 a 16 kHz.
        let w = 2.0 * std::f64::consts::PI * center / 16000.0;
        let alpha = w.sin() / 2.4;
        let a0 = 1.0 + alpha;
        Self {
            coef: [(alpha / a0) as f32, (-2.0 * w.cos() / a0) as f32, ((1.0 - alpha) / a0) as f32],
            mem: [[0.0; 4]; 3],
            rest: 0.0,
            rest_slow: 0.0,
            mic_slow: 0.0,
            far: 0.0,
            far_slow: 0.0,
            tail: 0.0,
            floor: 0.0,
            leak_db: 0.0,
            echo_db: 0.0,
            seen: 0.0,
            mean: [0.0; 5],
        }
    }

    /// Energia do bloco nesta faixa.
    fn energy(&mut self, which: usize, x: &[f32]) -> f32 {
        let [b0, a1, a2] = self.coef;
        let [mut x1, mut x2, mut y1, mut y2] = self.mem[which];
        let mut sum = 0.0;
        for &x in x {
            let y = b0 * (x - x2) - a1 * y1 - a2 * y2;
            (x2, x1) = (x1, x);
            (y2, y1) = (y1, y);
            sum += y * y;
        }
        self.mem[which] = [x1, x2, y1, y2];
        // Escala de 16 bits: 1,0 é um degrau de quantização.
        sum / x.len() as f32 + 1.0
    }

    /// Devolve (sobra acima do ruído, resto de eco esperado).
    fn update(&mut self, rest: f32, mic: f32, far: f32) -> (f32, f32) {
        self.rest += 0.4 * (rest - self.rest);
        self.rest_slow += 0.1 * (rest - self.rest_slow);
        self.mic_slow += 0.1 * (mic - self.mic_slow);
        self.far += 0.4 * (far - self.far);
        self.far_slow += 0.1 * (far - self.far_slow);
        self.tail = self.far.max(self.tail * TAIL);
        self.floor = if self.floor == 0.0 { rest } else { self.rest_slow.min(self.floor * 1.001) };
        if self.far_slow > ACTIVE {
            self.seen += 1.0;
            let step = (20.0 / self.seen).max(STEP_DB);
            quantile(&mut self.leak_db, 10.0 * (self.rest_slow / self.far_slow).log10(), step);
            quantile(&mut self.echo_db, 10.0 * (self.mic_slow / self.far_slow).log10(), step);
        }
        if self.tail > ACTIVE {
            let (e, x) = (self.rest.sqrt(), self.tail.sqrt());
            for (m, v) in self.mean.iter_mut().zip([e, x, e * e, x * x, e * x]) {
                *m += CORR_RATE * (v - *m);
            }
        }
        let [e, x, ee, xx, ex] = self.mean;
        let (cov, var_e, var_x) = (ex - e * x, ee - e * e, xx - x * x);
        let mut leak = 10f32.powf(self.leak_db / 10.0);
        if cov > 0.0 && var_x > 1.0 {
            let corr = cov / (var_e * var_x).max(1e-9).sqrt();
            let slope = (cov / var_x).min(1.0);
            leak = leak.max(slope * slope * ((corr - 0.35) / 0.3).clamp(0.0, 1.0));
        }
        ((self.rest - 2.0 * self.floor).max(0.0), leak * self.tail + 1.0)
    }
}

impl NearVoice {
    fn new() -> Self {
        Self {
            zones: CENTER.map(Zone::new),
            history: [[0.0; ZONES]; HISTORY],
            pos: 0,
            delay: 0,
            hold: 0,
            amount: 1.0,
            trust: 1.0,
        }
    }

    /// Bandas graves do microfone, do filtro linear (`rest`) e da referência; `delay`: atraso do eco em
    /// blocos. Atualiza `amount` (uso do supressor: 1 = só eco ou silêncio, 0 = voz local) e `trust`.
    fn update(&mut self, mic: &[f32], rest: &[f32], far: &[f32], delay: usize) {
        if delay != self.delay {
            self.delay = delay;
            // O AEC3 zera o filtro linear quando o atraso muda. Se havia eco sendo cancelado (e não um
            // fone, onde o filtro não tira nada), por um instante ele volta inteiro.
            let had_echo = |z: &Zone| z.echo_db - z.leak_db > 6.0;
            if self.zones.iter().filter(|z| had_echo(z)).count() >= 3 {
                self.hold = 0;
                for z in &mut self.zones {
                    z.leak_db = z.leak_db.max(z.echo_db);
                    z.seen = 10.0;
                }
            }
        }
        self.pos = (self.pos + 1) % HISTORY;
        let at = |d: usize| (self.pos + HISTORY - d.min(HISTORY - 1)) % HISTORY;
        let (now, later) = (at(delay), at(delay + 1));
        let (mut voice, mut echo) = (0.0, 0.0);
        let (mut before, mut after) = (0.0, 0.0);
        for (z, zone) in self.zones.iter_mut().enumerate() {
            self.history[self.pos][z] = zone.energy(1, far);
            let far = self.history[now][z].max(self.history[later][z]);
            let (rest, mic) = (zone.energy(0, rest), zone.energy(2, mic));
            let (v, e) = zone.update(rest, mic, far);
            voice += v * WEIGHT[z];
            echo += e * WEIGHT[z];
            before += zone.mic_slow * WEIGHT[z];
            after += zone.rest_slow * WEIGHT[z];
        }
        let step = if after > 1.3 * before { -0.25 } else { 0.25 };
        self.trust = (self.trust + step).clamp(0.0, 1.0);

        let target = ((VOICE_HI - voice / echo) / (VOICE_HI - VOICE_LO)).clamp(0.0, 1.0);
        if target <= self.amount {
            self.amount = target;
            if target < 1.0 {
                self.hold = HOLD_BLOCKS;
            }
        } else if self.hold > 0 {
            self.hold -= 1;
        } else {
            self.amount = (self.amount + RELEASE).min(target);
        }
    }
}

pub struct EchoCanceller {
    aec: BlockProcessor,
    clean_mic: Clean,
    clean_ref: Clean,
    split_mic: Analysis,
    split_ref: Analysis,
    join: Synthesis,
    /// Microfone limpo, atrasado de LATENCY.
    dry: [f32; LATENCY + HOP],
    mic_bands: Bands,
    ref_bands: Bands,
    mic_block: Block,
    ref_block: Block,
    /// Bloco anterior do microfone: o supressor devolve cada bloco com um bloco de atraso.
    prev: [[f32; BLOCK_SIZE]; BANDS],
    /// Quanto dos blocos já foi preenchido.
    fill: usize,
    /// Fila da diferença feita pelo AEC3.
    diff: [[f32; FIFO_LAG + FRAME]; BANDS],
    diff_len: usize,
    quiet_blocks: u32,
    clipped: bool,
    /// Saída do filtro linear na banda grave: bloco atual e anterior.
    linear: Block,
    prev_linear: [f32; BLOCK_SIZE],
    near: NearVoice,
}

impl Default for EchoCanceller {
    fn default() -> Self {
        Self::new()
    }
}

/// Ajustes do AEC3 em relação ao padrão do WebRTC.
fn tuning() -> EchoCanceller3Config {
    let mut c = EchoCanceller3Config::default();
    // 96 ms de resposta da sala (o padrão, 52 ms, deixa mais eco para o supressor).
    c.filter.refined.length_blocks = 24;
    c.filter.coarse.length_blocks = 24;
    // Adaptação mais calma e só pela saída do filtro principal: a voz local desvia menos o filtro.
    c.filter.refined.leakage_diverged = 0.005;
    c.filter.refined.error_ceil = 0.02;
    // Mas nunca para de adaptar: acompanha a deriva entre os relógios.
    c.filter.refined.error_floor = 0.01;
    c.filter.coarse.rate = 0.5;
    c.filter.enable_coarse_filter_output_usage = false;
    // Cada mudança de atraso zera o filtro linear. Em música, que se repete, o padrão muda à toa várias
    // vezes; assim só muda com bastante evidência.
    c.delay.detect_pre_echo = false;
    c.delay.delay_selection_thresholds.converged = 100;
    c.validate();
    c
}

impl EchoCanceller {
    /// Aloca; crie fora da thread de áudio.
    pub fn new() -> Self {
        Self::with_config(&tuning())
    }

    fn with_config(config: &EchoCanceller3Config) -> Self {
        Self {
            aec: BlockProcessor::new(config, SR, 1, 1),
            clean_mic: Clean::default(),
            clean_ref: Clean::default(),
            split_mic: Analysis::new(),
            split_ref: Analysis::new(),
            join: Synthesis::new(),
            dry: [0.0; LATENCY + HOP],
            mic_bands: [[0.0; FRAME]; BANDS],
            ref_bands: [[0.0; FRAME]; BANDS],
            mic_block: Block::new(BANDS, 1),
            ref_block: Block::new(BANDS, 1),
            prev: [[0.0; BLOCK_SIZE]; BANDS],
            fill: 0,
            diff: [[0.0; FIFO_LAG + FRAME]; BANDS],
            diff_len: FIFO_LAG,
            quiet_blocks: IDLE_BLOCKS,
            clipped: false,
            linear: Block::new(1, 1),
            prev_linear: [0.0; BLOCK_SIZE],
            near: NearVoice::new(),
        }
    }

    /// Tira do microfone o eco da `reference` (o que está saindo nas caixas de som).
    /// A saída é o microfone atrasado de [`LATENCY`] amostras. Não aloca.
    pub fn process(&mut self, mic: &mut [f32; HOP], reference: &[f32; HOP]) {
        self.clipped |= mic.iter().any(|x| x.abs() > 0.998);
        let mut clean = [0.0; HOP];
        self.clean_ref.run(reference, &mut clean);
        self.split_ref.process(&clean, &mut self.ref_bands);
        self.clean_mic.run(mic, &mut clean);
        self.split_mic.process(&clean, &mut self.mic_bands);

        self.dry[LATENCY..].copy_from_slice(&clean);
        mic.copy_from_slice(&self.dry[..HOP]);
        self.dry.copy_within(HOP.., 0);

        let mut pos = 0;
        while pos < FRAME {
            let n = (BLOCK_SIZE - self.fill).min(FRAME - pos);
            for b in 0..BANDS {
                let to = self.fill..self.fill + n;
                self.mic_block.view_mut(b, 0)[to.clone()].copy_from_slice(&self.mic_bands[b][pos..pos + n]);
                self.ref_block.view_mut(b, 0)[to].copy_from_slice(&self.ref_bands[b][pos..pos + n]);
            }
            self.fill += n;
            pos += n;
            if self.fill == BLOCK_SIZE {
                self.fill = 0;
                self.block();
            }
        }

        let mut out: Bands = [[0.0; FRAME]; BANDS];
        for (out, fifo) in out.iter_mut().zip(&mut self.diff) {
            out.copy_from_slice(&fifo[..FRAME]);
            fifo.copy_within(FRAME..self.diff_len, 0);
        }
        self.diff_len -= FRAME;
        self.join.add(&out, mic);
    }

    fn block(&mut self) {
        let loud = (0..BANDS).any(|b| self.ref_block.view(b, 0).iter().any(|x| x.abs() > SILENCE));
        let was_idle = self.quiet_blocks >= IDLE_BLOCKS;
        self.quiet_blocks = if loud { 0 } else { (self.quiet_blocks + 1).min(IDLE_BLOCKS) };
        let idle = self.quiet_blocks >= IDLE_BLOCKS;

        let mut original = [[0.0; BLOCK_SIZE]; BANDS];
        for (b, o) in original.iter_mut().enumerate() {
            o.copy_from_slice(self.mic_block.view(b, 0));
        }
        if !idle {
            self.aec.buffer_render(&self.ref_block);
            self.aec.process_capture(false, self.clipped, Some(&mut self.linear), &mut self.mic_block);
        }
        self.clipped = false;
        // O filtro linear sai um bloco antes do supressor: a voz é percebida antes de ser cortada.
        let (amount, trust) = (self.near.amount, self.near.trust);
        if !idle {
            let delay = self.aec.get_metrics().delay_ms.max(0) as usize / BLOCK_MS;
            self.near.update(&original[0], self.linear.view(0, 0), self.ref_block.view(0, 0), delay);
        }
        let amount_step = (self.near.amount - amount) / BLOCK_SIZE as f32;
        let trust_step = (self.near.trust - trust) / BLOCK_SIZE as f32;

        let at = self.diff_len;
        let mut finite = true;
        for b in 0..BANDS {
            let slot = &mut self.diff[b][at..at + BLOCK_SIZE];
            // No primeiro bloco depois da pausa, a sobreposição do supressor ainda guarda áudio velho.
            if idle || was_idle {
                slot.fill(0.0);
            } else {
                let old = &self.prev[b];
                let linear = if b == 0 { &self.prev_linear } else { old };
                for (i, (d, full)) in slot.iter_mut().zip(self.mic_block.view(b, 0)).enumerate() {
                    let t = (i + 1) as f32;
                    let base = old[i] + (trust + trust_step * t) * (linear[i] - old[i]);
                    *d = base + (amount + amount_step * t) * (full - base) - old[i];
                    finite &= d.is_finite();
                }
            }
        }
        self.prev = original;
        self.prev_linear.copy_from_slice(self.linear.view(0, 0));
        self.diff_len += BLOCK_SIZE;
        if !finite {
            // Não deveria acontecer (as entradas são limpas). Se acontecer, a voz passa direto e o AEC3
            // recomeça; esta é a única alocação possível aqui.
            for d in &mut self.diff {
                d[at..at + BLOCK_SIZE].fill(0.0);
            }
            self.aec = BlockProcessor::new(&tuning(), SR, 1, 1);
            self.quiet_blocks = IDLE_BLOCKS;
            self.near = NearVoice::new();
        }
    }

    /// Esquece o eco aprendido e o áudio guardado. Aloca: use ao trocar de dispositivo, não a cada quadro.
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    const S: usize = SR;

    struct Rng(u32);
    impl Rng {
        /// Uniforme em ±1.
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
        }
    }

    /// Fala sintética: pulsos glotais com entonação, três formantes que mudam a cada sílaba,
    /// consoantes de chiado e pausas. Pico de cerca de 0,3.
    fn speech(secs: usize, seed: u32, f0: f32) -> Vec<f32> {
        const VOWELS: [[f32; 3]; 5] = [
            [730.0, 1090.0, 2440.0], [530.0, 1840.0, 2480.0], [270.0, 2290.0, 3010.0],
            [570.0, 840.0, 2410.0], [300.0, 870.0, 2240.0],
        ];
        let mut rng = Rng(seed);
        let mut out = Vec::with_capacity(secs * S);
        let (mut phase, mut lp) = (0.0f32, 0.0f32);
        let mut st = [[0.0f32; 2]; 3];
        while out.len() < secs * S {
            let len = (S as f32 * (0.16 + 0.07 * rng.next())) as usize;
            let kind = rng.next();
            let v = VOWELS[((rng.next() + 1.0) * 2.499) as usize];
            let (g, tilt) = (0.7 + 0.3 * rng.next(), rng.next());
            for i in 0..len {
                let t = i as f32 / len as f32;
                let env = (std::f32::consts::PI * t).sin().powf(0.6) * g;
                let x = if kind < -0.6 {
                    0.0
                } else if kind < -0.3 {
                    let n = rng.next();
                    let y = n - lp;
                    lp = n;
                    y * env * 0.12
                } else {
                    phase += f0 * (1.0 + 0.12 * tilt * (t - 0.5) + 0.02 * (t * 30.0).sin()) / S as f32;
                    if phase >= 1.0 { phase -= 1.0 }
                    let src = (if phase < 0.6 { (phase / 0.6 * TAU / 2.0).sin() } else { 0.0 }) - 0.38 + 0.03 * rng.next();
                    let mut y = 0.0;
                    for (k, s) in st.iter_mut().enumerate() {
                        let r = 1.0 - (60.0 + 40.0 * k as f32) * TAU / 2.0 / S as f32;
                        let o = src * (1.0 - r) + 2.0 * r * (TAU * v[k] / S as f32).cos() * s[0] - r * r * s[1];
                        *s = [o, s[0]];
                        y += o * [1.0, 0.6, 0.4][k];
                    }
                    y * env
                };
                out.push(x);
            }
        }
        out.truncate(secs * S);
        let peak = out.iter().fold(0.0f32, |a, x| a.max(x.abs()));
        out.iter_mut().for_each(|x| *x *= 0.3 / peak);
        out
    }

    /// Acordes sustentados com batida. Com `varied`, as notas e as batidas variam; sem, o compasso se
    /// repete exatamente e o atraso do eco fica ambíguo (pior caso).
    fn music(secs: usize, varied: bool) -> Vec<f32> {
        let mut r = Rng(9);
        let mut out = Vec::with_capacity(secs * S);
        while out.len() < secs * S {
            let v = |x: f32| if varied { x } else { 0.0 };
            let root = [98.0, 110.0, 130.8, 146.8][(v(r.next()) * 1.99 + 2.0) as usize];
            let third = if v(r.next()) > 0.0 { 2.38 } else { 2.52 };
            let (len, hit) = (0.5 + 0.25 * v(r.next()), 0.15 + 0.1 * v(r.next()));
            for i in 0..(len * S as f32) as usize {
                let t = i as f32 / S as f32;
                let chord: f32 = [1.0, 2.0, third, 3.0, 4.0, 2.0 * third, 8.0, 12.0]
                    .iter()
                    .map(|m| (TAU * root * m * t).sin() / m.sqrt())
                    .sum();
                out.push(0.03 * chord * (1.0 - 0.7 * t) + hit * r.next() * (-t * 25.0).exp());
            }
        }
        out.truncate(secs * S);
        out
    }

    /// Caixa de som + sala: som direto, reflexões com decaimento (RT60 de 0,25 s) e ganho RMS `gain`.
    fn room(x: &[f32], delay_ms: f32, gain: f32, seed: u32) -> Vec<f32> {
        let mut rng = Rng(seed);
        let taps = S / 8;
        let mut h: Vec<f32> = (0..taps)
            .map(|i| 0.12 * rng.next() * 10f32.powf(-3.0 * i as f32 / (0.25 * S as f32)))
            .collect();
        h[0] = 1.0;
        h[1] = 0.5;
        let e = h.iter().map(|v| v * v).sum::<f32>().sqrt();
        h.iter_mut().for_each(|v| *v *= gain / e);
        let d = (delay_ms * S as f32 / 1000.0) as usize;
        let mut y = vec![0.0; x.len() + taps + d];
        for (i, &v) in x.iter().enumerate().filter(|(_, v)| **v != 0.0) {
            for (o, c) in y[i + d..i + d + taps].iter_mut().zip(&h) {
                *o += v * c;
            }
        }
        y.truncate(x.len());
        y
    }

    fn run(ec: &mut EchoCanceller, mic: &[f32], far: &[f32]) -> Vec<f32> {
        let mut out = Vec::with_capacity(mic.len());
        for (m, r) in mic.chunks_exact(HOP).zip(far.chunks_exact(HOP)) {
            let mut m: [f32; HOP] = m.try_into().unwrap();
            ec.process(&mut m, r.try_into().unwrap());
            out.extend(m);
        }
        out
    }

    fn noise(n: usize, amp: f32) -> Vec<f32> {
        let mut r = Rng(77);
        (0..n).map(|_| r.next() * amp).collect()
    }
    fn add(a: &[f32], b: &[f32]) -> Vec<f32> {
        a.iter().zip(b).map(|(a, b)| a + b).collect()
    }
    fn power(x: &[f32]) -> f64 {
        x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64 + 1e-20
    }
    fn db(x: f64) -> f64 {
        10.0 * x.log10()
    }
    /// Atenuação em dB no trecho (já alinhado).
    fn erle(mic: &[f32], out: &[f32], from: f32, to: f32) -> f64 {
        let (a, b) = ((from * S as f32) as usize, (to * S as f32) as usize);
        db(power(&mic[a..b]) / power(&out[a + LATENCY..(b + LATENCY).min(out.len())]))
    }

    fn no_dc(x: &[f32]) -> Vec<f32> {
        let mut c = Clean::default();
        let mut out = vec![0.0; x.len()];
        for (x, o) in x.chunks_exact(HOP).zip(out.chunks_exact_mut(HOP)) {
            c.run(x.try_into().unwrap(), o.try_into().unwrap());
        }
        out
    }

    struct Voice {
        si_sdr: f64,
        /// Ganho com que a voz original aparece na saída, em dB.
        level: f64,
        /// % dos quadros de 20 ms com voz em que o nível caiu mais de 10 dB ("engoliu").
        lost: f64,
    }
    fn voice(clean: &[f32], out: &[f32], from: f32) -> Voice {
        let a = (from * S as f32) as usize;
        // A comparação ignora o corte de nível contínuo, que é de propósito.
        let clean = no_dc(clean);
        let s = &clean[a..clean.len() - LATENCY];
        let o = &out[a + LATENCY..];
        let dot: f64 = s.iter().zip(o).map(|(a, b)| *a as f64 * *b as f64).sum();
        let ss: f64 = s.iter().map(|a| (*a as f64).powi(2)).sum();
        let g = dot / ss;
        let err: f64 = s.iter().zip(o).map(|(a, b)| (*b as f64 - g * *a as f64).powi(2)).sum();
        let mean = power(s);
        let (mut n, mut lost) = (0, 0);
        for (s, o) in s.chunks_exact(960).zip(o.chunks_exact(960)) {
            if power(s) > mean * 0.03 {
                n += 1;
                lost += (power(o) < power(s) * 0.1) as usize;
            }
        }
        Voice { si_sdr: db(g * g * ss / err), level: 2.0 * db(g.abs()), lost: 100.0 * lost as f64 / n as f64 }
    }

    #[test]
    fn banco_reconstroi() {
        let x = noise(HOP * 20, 0.5);
        let (mut a, mut s) = (Analysis::new(), Synthesis::new());
        let mut y = Vec::new();
        for c in x.chunks_exact(HOP) {
            let mut b = [[0.0; FRAME]; BANDS];
            let mut o = [0.0; HOP];
            a.process(c.try_into().unwrap(), &mut b);
            s.add(&b, &mut o);
            y.extend(o);
        }
        let n = y.len() - TAPS + 1;
        let err: Vec<f32> = (0..n).map(|i| y[i + TAPS - 1] - x[i]).collect();
        let d = db(power(&err) / power(&x));
        println!("erro de reconstrucao {d:.1} dB");
        assert!(d < -90.0);
    }

    #[test]
    fn referencia_muda_nao_altera_a_voz() {
        let near = speech(8, 5, 120.0);
        let far = vec![0.0; near.len()];
        let mut ec = EchoCanceller::new();
        let v = voice(&near, &run(&mut ec, &near, &far), 0.0);
        println!("parado: SI-SDR {:.1} dB, nivel {:.2} dB", v.si_sdr, v.level);
        assert!(v.si_sdr > 24.0 && v.level.abs() < 0.05);
        // Acabou de tocar algo: o AEC3 ainda roda por 1 s com a referência muda.
        let music = speech(3, 9, 210.0);
        run(&mut ec, &room(&music, 30.0, 0.4, 3), &music);
        let v = voice(&near, &run(&mut ec, &near, &far), 0.3);
        println!("logo depois: SI-SDR {:.1} dB, nivel {:.2} dB, perdidos {:.1}%", v.si_sdr, v.level, v.lost);
        assert!(v.si_sdr > 20.0 && v.lost < 1.0);
    }

    #[test]
    fn eco_com_sala() {
        let far = speech(12, 1, 200.0);
        for d in [5.0, 10.0, 60.0, 150.0, MAX_ECHO_DELAY_MS as f32] {
            let mic = add(&room(&far, d, 0.35, 3), &noise(far.len(), 3e-4));
            let out = run(&mut EchoCanceller::new(), &mic, &far);
            let (a, b, c) = (erle(&mic, &out, 0.5, 2.0), erle(&mic, &out, 2.0, 6.0), erle(&mic, &out, 6.0, 11.9));
            println!("eco {d} ms: ERLE 0,5-2 s {a:.1} | 2-6 s {b:.1} | 6-12 s {c:.1} dB");
            assert!(c > 25.0);
        }
    }

    #[test]
    fn fala_simultanea() {
        let far = speech(16, 1, 200.0);
        let mut near = speech(16, 5, 120.0);
        near[..5 * S].fill(0.0);
        for (gain, floor) in [(0.1, 10.0), (0.35, 6.0), (1.0, 0.0)] {
            let mic = add(&add(&room(&far, 40.0, gain, 3), &near), &noise(far.len(), 3e-4));
            let out = run(&mut EchoCanceller::new(), &mic, &far);
            let (i, v) = (voice(&near, &[vec![0.0; LATENCY], mic].concat(), 5.0), voice(&near, &out, 5.0));
            println!(
                "simultanea, eco {:.0} dB: SI-SDR {:.1} -> {:.1} dB, nivel {:.1} dB, perdidos {:.1}%",
                20.0 * gain.log10(), i.si_sdr, v.si_sdr, v.level, v.lost
            );
            assert!(v.si_sdr > floor && v.lost < 12.0);
        }
    }

    /// Música nas caixas: acordes sustentados com batida, bem diferente de fala.
    #[test]
    fn musica_na_caixa() {
        let far = music(16, true);
        let mut near = speech(16, 5, 120.0);
        near[..5 * S].fill(0.0);
        let echo = add(&room(&far, 40.0, 0.35, 3), &noise(far.len(), 3e-4));
        let e = erle(&echo, &run(&mut EchoCanceller::new(), &echo, &far), 5.0, 15.9);
        let mic = add(&echo, &near);
        let out = run(&mut EchoCanceller::new(), &mic, &far);
        let (i, v) = (voice(&near, &[vec![0.0; LATENCY], mic].concat(), 5.0), voice(&near, &out, 5.0));
        println!("musica: ERLE {e:.1} dB, simultanea SI-SDR {:.1} -> {:.1} dB, perdidos {:.1}%", i.si_sdr, v.si_sdr, v.lost);
        assert!(e > 15.0 && v.lost < 5.0 && v.si_sdr > i.si_sdr);
    }

    /// Quem usa fone não tem eco: a voz não pode sofrer só porque algo está tocando.
    #[test]
    fn fone_de_ouvido() {
        let far = speech(16, 1, 200.0);
        let near = speech(16, 5, 120.0);
        let out = run(&mut EchoCanceller::new(), &add(&near, &noise(far.len(), 3e-4)), &far);
        for t in [0.0, 8.0] {
            let v = voice(&near, &out, t);
            println!("fone, a partir de {t} s: SI-SDR {:.1} dB, nivel {:.1} dB, perdidos {:.1}%", v.si_sdr, v.level, v.lost);
        }
        assert!(voice(&near, &out, 8.0).si_sdr > 10.0);
    }

    #[test]
    fn atraso_muda_no_meio() {
        let far = speech(20, 1, 200.0);
        let (a, b) = (room(&far, 30.0, 0.35, 3), room(&far, 110.0, 0.35, 8));
        let cut = 8 * S;
        let mic = add(&[&a[..cut], &b[cut..]].concat(), &noise(far.len(), 3e-4));
        let out = run(&mut EchoCanceller::new(), &mic, &far);
        for (x, y) in [(6.0, 8.0), (8.0, 9.0), (9.0, 11.0), (11.0, 19.9)] {
            println!("mudanca aos 8 s, {x}-{y} s: ERLE {:.1} dB", erle(&mic, &out, x, y));
        }
        // Fraqueza conhecida: o atraso novo demora a ser aceito. O motor deve chamar reset() em saltos.
        assert!(erle(&mic, &out, 6.0, 8.0) > 25.0 && erle(&mic, &out, 11.0, 19.9) > 10.0);
    }

    #[test]
    fn deriva_de_relogio() {
        for (name, far) in [("fala", speech(25, 1, 200.0)), ("musica", music(25, true))] {
            let echo = room(&far, 40.0, 0.35, 3);
            for (ppm, floor) in [(20.0f64, 15.0), (100.0, 9.0), (300.0, 5.0)] {
                let mic: Vec<f32> = (0..far.len())
                    .map(|i| {
                        let p = i as f64 * (1.0 - ppm * 1e-6);
                        let (k, f) = (p as usize, p.fract() as f32);
                        echo[k] * (1.0 - f) + echo[(k + 1).min(echo.len() - 1)] * f
                    })
                    .collect();
                let mic = add(&mic, &noise(far.len(), 3e-4));
                let out = run(&mut EchoCanceller::new(), &mic, &far);
                let e = erle(&mic, &out, 10.0, 24.9);
                println!("deriva, {name}, {ppm} ppm: ERLE 10-25 s {e:.1} dB");
                assert!(e > floor);
            }
        }
    }

    #[test]
    fn invalidos_nao_envenenam() {
        let far = speech(10, 1, 200.0);
        let mic = add(&room(&far, 30.0, 0.35, 3), &noise(far.len(), 3e-4));
        let mut ec = EchoCanceller::new();
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX, 1e-40] {
            for i in 0..30 {
                let mut m = [bad; HOP];
                ec.process(&mut m, &[if i % 2 == 0 { bad } else { 0.1 }; HOP]);
                assert!(m.iter().all(|x| x.is_finite()));
            }
        }
        // Extremos: ruído e onda quadrada no máximo da escala.
        let mut r = Rng(4);
        for i in 0..300 {
            let mut m = [0.0; HOP].map(|_: f32| r.next().signum());
            ec.process(&mut m, &[if i % 3 == 0 { 1.0 } else { -1.0 }; HOP]);
            assert!(m.iter().all(|x| x.is_finite() && x.abs() < 8.0));
        }
        let out = run(&mut ec, &mic, &far);
        let e = erle(&mic, &out, 6.0, 9.9);
        println!("ERLE depois de lixo: {e:.1} dB");
        assert!(e > 20.0);
    }

    #[test]
    fn reset_esquece() {
        let far = speech(3, 1, 200.0);
        let mic = room(&far, 30.0, 0.35, 3);
        let mut ec = EchoCanceller::new();
        let a = run(&mut ec, &mic, &far);
        ec.reset();
        assert!(run(&mut ec, &mic, &far) == a);
    }

    /// `cargo test --profile fast --lib aec::tests::custo -- --ignored --nocapture`
    #[test]
    #[ignore = "medição de tempo"]
    fn custo() {
        let far = speech(20, 1, 200.0);
        let mic = room(&far, 30.0, 0.35, 3);
        for (name, far) in [("com eco", far.clone()), ("referencia muda", vec![0.0; far.len()])] {
            let mut ec = EchoCanceller::new();
            let mut t: Vec<f64> = Vec::new();
            for (m, r) in mic.chunks_exact(HOP).zip(far.chunks_exact(HOP)) {
                let mut m: [f32; HOP] = m.try_into().unwrap();
                let s = std::time::Instant::now();
                ec.process(&mut m, r.try_into().unwrap());
                t.push(s.elapsed().as_secs_f64() * 1e3);
            }
            let mean = t.iter().sum::<f64>() / t.len() as f64;
            t.sort_by(f64::total_cmp);
            println!("{name}: media {mean:.4} ms, p99 {:.4} ms, max {:.4} ms por quadro de 10 ms", t[t.len() * 99 / 100], t[t.len() - 1]);
        }
    }

    /// Com vozes reais: `NITIDO_AEC_WAV=<pasta com far.wav e near.wav, mono 48 kHz>`.
    #[test]
    #[ignore = "precisa de arquivos .wav"]
    fn vozes_de_arquivo() {
        let dir = std::path::PathBuf::from(std::env::var("NITIDO_AEC_WAV").unwrap());
        let load = |f: &str| -> Vec<f32> {
            let mut r = hound::WavReader::open(dir.join(f)).unwrap();
            assert_eq!((r.spec().sample_rate, r.spec().channels), (SR as u32, 1));
            r.samples::<i16>().map(|s| s.unwrap() as f32 / 32768.0 * 0.5).collect()
        };
        let (mut far, mut near) = (load("far.wav"), load("near.wav"));
        let n = far.len().min(near.len() + 6 * S) / HOP * HOP;
        far.truncate(n);
        near = [vec![0.0; 6 * S], near].concat();
        near.resize(n, 0.0);
        far = no_dc(&far);
        near = no_dc(&near);
        let hiss = noise(n, 3e-4);
        for gain in [0.0, 0.1, 0.35, 1.0] {
            let echo = add(&room(&far, 40.0, gain, 3), &hiss);
            let e = erle(&echo, &run(&mut EchoCanceller::new(), &echo, &far), 6.0, n as f32 / S as f32 - 0.1);
            let mic = add(&echo, &near);
            let out = run(&mut EchoCanceller::new(), &mic, &far);
            let (i, v) = (voice(&near, &[vec![0.0; LATENCY], mic].concat(), 6.0), voice(&near, &out, 6.0));
            println!(
                "arquivo, eco x{gain}: ERLE {e:.1} | simultanea SI-SDR {:.1} -> {:.1} dB, nivel {:.1} dB, perdidos {:.1}%",
                i.si_sdr, v.si_sdr, v.level, v.lost
            );
        }
    }
}
