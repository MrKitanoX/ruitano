//! Motor de áudio. Duas threads:
//! - supervisor (prioridade normal): enumera, abre e reabre dispositivos, lê a config, decide o status;
//! - áudio (MMCSS "Pro Audio"): só copia e processa. Não aloca, não trava, não abre dispositivo.
//! O supervisor entrega streams prontos por caixas de correio atômicas (`Port`) e recebe os velhos de
//! volta pelo mesmo caminho para destruí-los fora do caminho quente.
//!
//! mic → eco (opcional) → DFN3 → timbre → efeito → volume → + som do app → limitador → fila → saída do microfone virtual
//!
//! Teste sem microfone virtual: `NITIDO_OUT=null` descarta a saída num relógio de 10 ms. Só vale em
//! build de debug, em `cargo test` ou com `NITIDO_INSTANCE` definida; o usuário final nunca cai nele.
use super::apps::AppCapture;
use super::devices::{enumerator, open_device, scan, Com, Snapshot};
use crate::config::Config;
use crate::dsp::{aec::{self, EchoCanceller}, denoise::{self, Denoiser}, efeitos::Effects, mix::{DriftFifo, Gate, Mixer}, ring::{ring, RingRx, RingTx}, suave::Soft, timbre::Timbre};
use crate::shared::{getf, setf, Shared, Status};
use crate::HOP;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering::*};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::core::{implement, w, Interface, Result, HRESULT, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, ERROR_INVALID_PARAMETER, HANDLE, PROPERTYKEY, WAIT_FAILED, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::Registry::{RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

/// Fila entre o relógio do mic e o da saída. A folga contra atrasos é `alvo - 497` amostras: um bloco
/// inteiro (quando as fases dos dois relógios se cruzam) mais 2 ms de irregularidade do sistema.
/// Medido: com 960 faltava áudio uma vez a cada cruzamento.
const OUT_FIFO: usize = 1080;
/// Saída da call, onde cada ms conta (`Pace`): atraso alvo da fila mais a idade do último bloco. Um quadro (480),
/// o interpolador (17), outro quadro (a posição casual entre os dois relógios) e 3 ms de irregularidade, menos o
/// que a saída pode esperar pelo microfone depois de pedir.
const CALL_FIFO: i64 = 1121;
/// Quanto a saída espera, no máximo, pelo bloco do microfone que está para chegar (6 ms), e quanto sobra do
/// período para escrever com folga (4 ms).
const PATIENCE: i64 = 288;
const WRITE_ROOM: i64 = 192;
/// O som do app chega em blocos irregulares e não precisa de latência mínima.
const APP_FIFO: usize = 1440;
const TICK: u32 = 250;
/// Com a janela aberta (e durante "Testar minha voz") o supervisor responde mais rápido.
const TICK_UI: u32 = 100;
const TICK_TEST: u32 = 30;
/// Compartilhar a tela inteira captura o som de TODOS os programas em TODAS as saídas, menos o do próprio
/// app de call: sem isto a voz sairia também no som da transmissão. Não está nos metadados do crate `windows`.
const PREVENT_LOOPBACK_CAPTURE: u32 = 0x0100_0000;
const STALL: Duration = Duration::from_millis(1500);

// ---------------------------------------------------------------- utilidades

pub(super) struct Ev(pub HANDLE);
unsafe impl Send for Ev {}
unsafe impl Sync for Ev {}
impl Ev {
    fn auto() -> Result<Self> { unsafe { CreateEventW(None, false, false, PCWSTR::null()).map(Ev) } }
    fn set(&self) { unsafe { let _ = SetEvent(self.0); } }
}
impl Drop for Ev {
    fn drop(&mut self) { unsafe { let _ = CloseHandle(self.0); } }
}

/// Caixa de correio de um lugar, sem trava.
struct Slot<T>(AtomicPtr<T>);
impl<T> Slot<T> {
    const fn new() -> Self { Self(AtomicPtr::new(std::ptr::null_mut())) }
    fn swap(&self, b: Option<Box<T>>) -> Option<Box<T>> {
        let p = self.0.swap(b.map_or(std::ptr::null_mut(), Box::into_raw), AcqRel);
        (!p.is_null()).then(|| unsafe { Box::from_raw(p) })
    }
}
impl<T> Drop for Slot<T> {
    fn drop(&mut self) { self.swap(None); }
}

/// Entrega de um recurso do supervisor para a thread de áudio, e a devolução do anterior.
pub(super) struct Port<T> { inbox: Slot<Option<T>>, trash: Slot<Option<T>>, dead: AtomicBool }
// Os recursos são objetos COM criados e usados só em threads MTA, e mudam de dono por inteiro.
unsafe impl<T> Send for Port<T> {}
unsafe impl<T> Sync for Port<T> {}
impl<T> Port<T> {
    const fn new() -> Self { Self { inbox: Slot::new(), trash: Slot::new(), dead: AtomicBool::new(false) } }
    /// Supervisor.
    pub fn post(&self, v: Option<T>) { self.inbox.swap(Some(Box::new(v))); }
    /// Áudio: troca o recurso atual se chegou outro.
    fn poll(&self, cur: &mut Option<T>) -> bool {
        // Com o anterior ainda na caixa, espera: destruí-lo aqui seria COM e liberação no caminho quente.
        if self.inbox.0.load(Relaxed).is_null() || !self.trash.0.load(Relaxed).is_null() { return false }
        let Some(mut b) = self.inbox.swap(None) else { return false };
        std::mem::swap(cur, &mut *b);
        self.dead.store(false, Relaxed);
        self.trash.swap(Some(b));
        true
    }
    /// Supervisor: destrói o que voltou. `true` se há entrega que podia estar esperando a caixa vagar.
    fn sweep(&self) -> bool { self.trash.swap(None).is_some() && !self.inbox.0.load(Relaxed).is_null() }
}

pub(super) struct Ctl {
    stop: AtomicBool,
    /// Acorda o supervisor: mudança de dispositivo, stream morto, parada.
    notify: Ev,
    devices_changed: AtomicBool,
    wake_audio: Ev,
    quit_audio: AtomicBool,
    mic: Port<Mic>,
    out: Port<Out>,
    refr: Port<Reference>,
    app: Port<App>,
    pub pads: Port<App>,
    /// O tocador está aberto e já entregou `pads`.
    pub casting: AtomicBool,
    /// "Testar minha voz": gravação em curso, e a completa de volta para o supervisor.
    take: Port<Box<Take>>,
    /// "Ouvir ao vivo": por onde a voz pronta vai para o fone.
    ear: Port<Ear>,
    take_done: Slot<Take>,
}

impl Ctl {
    pub fn new() -> Result<Self> {
        Ok(Self {
            stop: AtomicBool::new(false), notify: Ev::auto()?, devices_changed: AtomicBool::new(false), wake_audio: Ev::auto()?,
            quit_audio: AtomicBool::new(false), mic: Port::new(), out: Port::new(), refr: Port::new(), app: Port::new(), pads: Port::new(), casting: AtomicBool::new(false), take: Port::new(), ear: Port::new(), take_done: Slot::new(),
        })
    }
}

#[implement(IMMNotificationClient)]
struct Notifier(Arc<Ctl>);
impl Notifier {
    fn hit(&self) -> Result<()> { self.0.devices_changed.store(true, Release); self.0.notify.set(); Ok(()) }
}
impl IMMNotificationClient_Impl for Notifier_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> { self.hit() }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> { self.hit() }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> { self.hit() }
    fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> { self.hit() }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> { Ok(()) }
}

/// Instante QPC em unidades de 100 ns (a mesma base do WASAPI) convertido para amostras de 48 kHz.
fn to_samples(t100ns: u64) -> i64 { (t100ns as i128 * 3 / 625) as i64 }

fn format(ch: u16, mask: u32) -> WAVEFORMATEXTENSIBLE {
    let align = ch * 4;
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX { wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16, nChannels: ch, nSamplesPerSec: 48_000, nAvgBytesPerSec: 48_000 * align as u32, nBlockAlign: align, wBitsPerSample: 32, cbSize: 22 },
        Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 32 },
        dwChannelMask: mask,
        SubFormat: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
    }
}

/// Stream compartilhado em 48 kHz f32. Tenta os formatos na ordem; o Windows converte se preciso.
/// Sem SetClientProperties: a categoria fica "Other", nunca Communications.
fn open_client(dev: &IMMDevice, flags: u32, buffer_ms: i64, formats: impl Fn(u16, u32) -> [(u16, u32); 3]) -> Result<(IAudioClient, usize)> {
    unsafe {
        let mut c: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let m = c.GetMixFormat()?;
        let ch = (*m).nChannels.max(1);
        let mask = if (*m).wFormatTag == WAVE_FORMAT_EXTENSIBLE as u16 { std::ptr::read_unaligned(m as *const WAVEFORMATEXTENSIBLE).dwChannelMask } else { 0 };
        CoTaskMemFree(Some(m as _));
        let mut err = None;
        for (ch, mask) in formats(ch, mask) {
            let f = format(ch, mask);
            match c.Initialize(AUDCLNT_SHAREMODE_SHARED, flags | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, buffer_ms * 10_000, 0, &f as *const _ as _, None) {
                Ok(()) => return Ok((c, ch as usize)),
                Err(e) if e.code() == AUDCLNT_E_UNSUPPORTED_FORMAT => { err = Some(e); c = dev.Activate(CLSCTX_ALL, None)?; }
                Err(e) => return Err(e),
            }
        }
        Err(err.unwrap())
    }
}

// ---------------------------------------------------------------- microfone

const MAX_CH: usize = 8;
/// Reduz N canais a mono usando só os canais com sinal. A média simples perderia 6 dB numa interface
/// com o microfone ligado apenas na entrada 1.
struct Downmix { ch: usize, e: [f32; MAX_CH], w: [f32; MAX_CH] }
impl Downmix {
    fn new(ch: usize) -> Self { let n = ch.min(MAX_CH); Self { ch, e: [0.; MAX_CH], w: std::array::from_fn(|i| if i < n { 1. / n as f32 } else { 0. }) } }
    fn run(&mut self, src: &[f32], out: &mut [f32]) {
        if self.ch == 1 { out.copy_from_slice(src); return }
        let n = self.ch.min(MAX_CH);
        let k = (out.len() as f32 / 24_000.).min(1.); // média de energia de ~0,5 s
        let mut max = 0f32;
        for c in 0..n {
            let p = src.iter().skip(c).step_by(self.ch).map(|v| v * v).sum::<f32>() / out.len().max(1) as f32;
            self.e[c] += k * (p - self.e[c]);
            max = max.max(self.e[c]);
        }
        let mut t: [f32; MAX_CH] = std::array::from_fn(|c| if c < n && self.e[c] >= max * 0.05 { 1. } else { 0. });
        let s = t.iter().sum::<f32>().max(1.);
        for v in &mut t { *v /= s }
        for (f, o) in src.chunks_exact(self.ch).zip(out) {
            let mut y = 0.;
            for c in 0..n { self.w[c] += (t[c] - self.w[c]) * 0.0005; y += f[c] * self.w[c]; } // troca em ~40 ms
            *o = y;
        }
    }
}

pub(super) struct Mic { client: IAudioClient, cap: IAudioCaptureClient, ev: Ev, down: Downmix, id: String, seen: Instant, packets: u32, bad: bool, acc: [f32; HOP], n: usize }
impl Mic {
    pub(super) fn start(&self) -> Result<()> { unsafe { self.client.Start() } }
    pub(super) fn open(en: &IMMDeviceEnumerator, id: &str) -> Result<Self> {
        let dev = open_device(en, id)?;
        let (client, ch) = open_client(&dev, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 100, |c, m| [(c, m), (2, 3), (1, 4)])?;
        let ev = Ev::auto()?;
        unsafe {
            client.SetEventHandle(ev.0)?;
            let cap = client.GetService()?;
            Ok(Self { client, cap, ev, down: Downmix::new(ch), id: id.into(), seen: Instant::now(), packets: 0, bad: false, acc: [0.; HOP], n: 0 })
        }
    }
    /// Lê tudo que chegou; chama `f(quadro, instante da primeira amostra)` a cada 480. Devolve falhas.
    pub(super) fn drain(&mut self, mut f: impl FnMut(&mut [f32; HOP], i64)) -> Result<u32> {
        let (mut glitches, mut n) = (0, 0);
        unsafe {
            while self.cap.GetNextPacketSize()? > 0 {
                // PC sem fôlego: o próximo pacote chega antes de este acabar. Volta, para a saída e o pedido de
                // parar também terem vez, e continua logo em seguida.
                if n == 12 { self.ev.set(); break }
                n += 1;
                let (mut p, mut n, mut fl, mut qpc) = (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                self.cap.GetBuffer(&mut p, &mut n, &mut fl, None, Some(&mut qpc))?;
                if n == 0 { break }
                self.seen = Instant::now();
                self.packets = self.packets.saturating_add(1);
                // Os primeiros pacotes sempre vêm marcados como descontínuos.
                if fl & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 && self.packets > 20 { glitches += 1 }
                let t = if fl & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 { now_samples() - n as i64 } else { to_samples(qpc) };
                let ch = self.down.ch;
                let src = (fl & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 && !p.is_null()).then(|| std::slice::from_raw_parts(p as *const f32, n as usize * ch));
                let mut i = 0;
                while i < n as usize {
                    let k = (HOP - self.n).min(n as usize - i);
                    let dst = &mut self.acc[self.n..self.n + k];
                    match src { Some(s) => self.down.run(&s[i * ch..(i + k) * ch], dst), None => dst.fill(0.) }
                    self.n += k;
                    i += k;
                    if self.n == HOP {
                        self.n = 0;
                        // Um driver defeituoso pode mandar NaN, que contaminaria o estado do filtro para sempre.
                        for v in &mut self.acc { *v = if v.is_finite() { v.clamp(-4., 4.) } else { 0. } }
                        f(&mut self.acc, t + i as i64 - HOP as i64);
                    }
                }
                self.cap.ReleaseBuffer(n)?;
            }
        }
        Ok(glitches)
    }
}
impl Drop for Mic {
    fn drop(&mut self) { unsafe { let _ = self.client.Stop(); } }
}

fn now_samples() -> i64 {
    windows_core::link!("kernel32.dll" "system" fn QueryPerformanceCounter(p: *mut i64) -> i32);
    windows_core::link!("kernel32.dll" "system" fn QueryPerformanceFrequency(p: *mut i64) -> i32);
    let (mut c, mut f) = (0i64, 1i64);
    unsafe { QueryPerformanceCounter(&mut c); QueryPerformanceFrequency(&mut f); }
    (c as i128 * 48_000 / f as i128) as i64
}

// ---------------------------------------------------------------- referência do eco

/// Alinha a referência ao microfone pelos instantes QPC. O loopback não manda pacotes quando nada
/// toca: os buracos viram silêncio no lugar certo, em vez de deslocar tudo o que vem depois.
struct Timeline { buf: Box<[f32]>, w: i64, r: i64, we: f32, re: f32, /** pacotes e quadros seguidos fora do lugar */ wn: u32, rn: u32, offset: i64, started: bool, /** outro microfone, ou volta de suspensão: o AEC precisa recomeçar */ jumped: bool }
impl Timeline {
    const N: i64 = 1 << 16;
    /// Desvio que é buraco/salto (50 ms) e não oscilação do relógio.
    const JUMP: i64 = 2400;
    /// Um lado perdeu um bloco: desvio (3 ms) que não volta em 3 quadros. Acerta de uma vez; a correção de
    /// uma amostra por quadro levaria segundos, com o eco inteiro na call. Um carimbo ruim sozinho não conta.
    const SLIP: i64 = 144;
    fn slipped(e: i64, n: &mut u32) -> bool { *n = if e.abs() > Self::SLIP { *n + 1 } else { 0 }; *n >= 3 }
    /// Média do desvio pequeno, o da deriva; um salto ainda não confirmado não entra na conta.
    fn drift(e: i64, avg: &mut f32) { if e.abs() <= Self::SLIP { *avg += 0.05 * (e as f32 - *avg) } }
    fn new() -> Self { Self { buf: vec![0.; Self::N as usize].into(), w: 0, r: 0, we: 0., re: 0., wn: 0, rn: 0, offset: 0, started: false, jumped: false } }
    fn at(&mut self, i: i64) -> &mut f32 { &mut self.buf[(i & (Self::N - 1)) as usize] }
    fn put(&mut self, v: f32) {
        if self.w >= self.r && self.w < self.r + Self::N { *self.at(self.w) = v }
        self.w += 1;
    }
    /// Pacote marcado como silêncio: só avança (o buffer já está zerado ali).
    fn silence(&mut self, t: i64, n: i64) {
        if (t - self.w).abs() > Self::JUMP { self.w = t; self.we = 0. }
        self.w += n;
    }
    fn write(&mut self, t: i64, d: &[f32], gap: bool) {
        if !self.started || d.is_empty() { return }
        let e = t - self.w;
        let mut d = d;
        if gap || e.abs() > Self::JUMP || Self::slipped(e, &mut self.wn) { self.w = t; self.we = 0.; self.wn = 0 } else {
            // Deriva entre relógios: repete ou pula uma amostra por pacote.
            Self::drift(e, &mut self.we);
            if self.we > 24. { self.put(d[0]); self.we -= 1. } else if self.we < -24. { d = &d[1..]; self.we += 1. }
        }
        // Chegou depois de já ter sido lida: atrasa a leitura o quanto faltou (até 50 ms).
        let late = self.r - self.w;
        if late > 0 && late < Self::JUMP && self.offset < Self::JUMP {
            let s = (late + 48).min(Self::JUMP - self.offset);
            self.offset += s;
            self.r -= s;
        }
        for v in d { self.put(*v) }
    }
    fn read(&mut self, t: i64, out: &mut [f32; HOP]) {
        let want = t - self.offset;
        let e = want - self.r;
        if !self.started { self.started = true; self.r = want; } else if e.abs() > Self::JUMP {
            if e > 0 { for i in 0..e.min(Self::N) { *self.at(self.r + i) = 0. } } else { self.buf.fill(0.) }
            self.r = want;
            (self.re, self.rn) = (0., 0);
            self.jumped |= e.abs() > crate::SR as i64;
        } else if Self::slipped(e, &mut self.rn) {
            // O caminho do eco é o mesmo: com o alinhamento de volta, o AEC segue com o que já aprendeu.
            for i in 0..e { *self.at(self.r + i) = 0. }
            self.r = want;
            (self.re, self.rn) = (0., 0);
        } else {
            Self::drift(e, &mut self.re);
            if self.re > 24. { *self.at(self.r) = 0.; self.r += 1; self.re -= 1. } else if self.re < -24. { self.r -= 1; self.re += 1. }
        }
        for (i, o) in out.iter_mut().enumerate() { *o = std::mem::take(self.at(self.r + i as i64)) }
        self.r += HOP as i64;
    }
}

/// Avanço da referência sobre o microfone. O carimbo do loopback é o instante em que o som sai, então o
/// eco chega quase junto; o AEC exige que chegue pelo menos 5 ms depois. Quem atrasa é o microfone.
const MIC_LEAD: usize = 480;

struct Delay { buf: Box<[f32]>, w: usize }
impl Delay {
    fn new() -> Self { Self { buf: vec![0.; 4096].into(), w: 0 } }
    fn push(&mut self, f: &[f32; HOP]) { for v in f { self.buf[self.w & 4095] = *v; self.w = self.w.wrapping_add(1) } }
    /// O quadro mais recente atrasado de `d` amostras (até 4096 - 480).
    fn read(&self, d: usize) -> [f32; HOP] { std::array::from_fn(|i| self.buf[self.w.wrapping_sub(HOP + d.min(4096 - HOP)).wrapping_add(i) & 4095]) }
}
fn cross(a: &[f32; HOP], b: &[f32; HOP]) -> [f32; HOP] { std::array::from_fn(|i| { let k = (i + 1) as f32 / HOP as f32; a[i] * (1. - k) + b[i] * k }) }

/// O que é próprio de uma referência aberta; morre com ela.
struct EchoRef { tl: Timeline, aec: EchoCanceller, used: bool }
impl EchoRef { fn new() -> Self { Self { tl: Timeline::new(), aec: EchoCanceller::new(), used: false } } }

/// Etapa do eco na thread de áudio. Sobrevive à troca da saída padrão: enquanto o AEC (re)começa, a voz
/// segue pela linha de atraso, no mesmo instante em que o AEC a entregaria.
struct Echo { line: Delay, run: u32, fresh: u32, late: usize, #[cfg(test)] fed: ([f32; HOP], [f32; HOP]) }
impl Echo {
    fn new() -> Self { Self { line: Delay::new(), run: 0, fresh: 0, late: 0, #[cfg(test)] fed: ([0.; HOP], [0.; HOP]) } }
    /// Devolve o atraso que `f` passou a ter. Ligar, desligar e mudar de atraso cruzam por um quadro.
    fn process(&mut self, f: &mut [f32; HOP], t: i64, mut r: Option<&mut EchoRef>, on: bool) -> usize {
        let mut refr = [0f32; HOP];
        if let Some(r) = &mut r { r.tl.read(t, &mut refr) }
        let on = on && r.is_some();
        if !on && self.run == 0 { return 0 }
        let raw = *f;
        self.line.push(&raw);
        // Referência que chega tarde é lida mais tarde, e o microfone espera junto: a ordem nunca se inverte.
        let lead = MIC_LEAD + r.as_ref().map_or(0, |r| r.tl.offset as usize);
        let late = if r.is_some() { lead + aec::LATENCY } else { self.late };
        let mut wet = self.line.read(late);
        if let Some(r) = &mut r {
            // Microfone e referência mudam juntos de atraso: o caminho do eco é o mesmo e o AEC segue com o
            // que aprendeu. Recomeçar do zero custaria 2 s de eco, e aloca: só quando o caminho mudou.
            let anew = std::mem::take(&mut r.tl.jumped) && r.used;
            if anew { r.aec.reset() }
            if anew || self.run == 0 || late != self.late { self.fresh = 2 }
            r.used = true;
            let mut x = self.line.read(lead);
            #[cfg(test)]
            { self.fed = (x, refr) }
            r.aec.process(&mut x, &refr);
            if self.fresh == 0 { wet = x } else { self.fresh -= 1 }
        }
        if late != self.late && self.run >= 3 { wet = cross(&self.line.read(self.late), &wet) }
        self.late = late;
        let was = self.run;
        self.run = if on { (was + 1).min(4) } else { 0 };
        *f = match self.run { 0 if was >= 3 => cross(&wet, &raw), 0..=2 => raw, 3 => cross(&raw, &wet), _ => wet };
        if self.run >= 3 { late } else { 0 }
    }
}

struct Reference { client: IAudioClient, cap: IAudioCaptureClient, e: EchoRef, id: String, bad: bool }
impl Reference {
    fn open(en: &IMMDeviceEnumerator, id: &str) -> Result<Self> {
        let (client, _) = open_client(&open_device(en, id)?, AUDCLNT_STREAMFLAGS_LOOPBACK, 200, |_, _| [(1, 4), (1, 4), (1, 4)])?;
        let cap = unsafe { client.GetService()? };
        Ok(Self { client, cap, e: EchoRef::new(), id: id.into(), bad: false })
    }
    fn drain(&mut self) -> Result<()> {
        unsafe {
            while self.cap.GetNextPacketSize()? > 0 {
                let (mut p, mut n, mut fl, mut qpc) = (std::ptr::null_mut(), 0u32, 0u32, 0u64);
                self.cap.GetBuffer(&mut p, &mut n, &mut fl, None, Some(&mut qpc))?;
                if n == 0 { break }
                let t = if fl & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 { self.e.tl.w } else { to_samples(qpc) };
                if fl & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || p.is_null() { self.e.tl.silence(t, n as i64) } else {
                    let s = std::slice::from_raw_parts(p as *const f32, n as usize);
                    self.e.tl.write(t, s, fl & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0);
                }
                self.cap.ReleaseBuffer(n)?;
            }
        }
        Ok(())
    }
}
impl Drop for Reference {
    fn drop(&mut self) { unsafe { let _ = self.client.Stop(); } }
}

// ---------------------------------------------------------------- saída e som do app

pub(super) enum Sink { Wasapi { client: IAudioClient, render: IAudioRenderClient, ch: usize, target: u32 }, Null { t0: i64, done: i64 } }
pub(super) struct Out { pub sink: Sink, pub ev: Ev, pub fifo: DriftFifo, id: String, primed: bool, bad: bool, pace: Option<Pace>, /** última vez que o dispositivo aceitou som */ fed: Instant, #[cfg(test)] t_end: i64 }
/// Ritmo da saída da call. O comum é guardar dois períodos prontos (20 ms); aqui só um, escrito logo depois que o
/// Windows consome o anterior. Se o quadro do microfone ainda não chegou, espera por ele em vez de guardar reserva.
struct Pace { period: i64, target: u32, wait: i64, /** instante em que a saída pediu o quadro atual */ grid: i64, pushed: i64, pending: bool, timer: Ev, /** períodos perdidos há pouco */ missed: u32, missed_at: i64 }
impl Pace {
    fn new(period: i64) -> Result<Self> {
        // Período diferente do nosso quadro: a escrita não cai em toda volta e precisa de um período a mais pronto.
        let target = if period == HOP as i64 { HOP as i64 } else { period + HOP as i64 } as u32;
        Ok(Self { period, target, wait: (period - WRITE_ROOM).clamp(0, PATIENCE), grid: 0, pushed: 0, pending: false, timer: timer()?, missed: 0, missed_at: 0 })
    }
    fn fifo(&self) -> usize { (CALL_FIFO - self.wait) as usize }
    /// A saída pediu um quadro e a thread acordou em `now`: estima a hora certa do pedido, sem o atraso de acordar.
    /// `true` se um período inteiro passou sem escrita: faltou som.
    fn ask(&mut self, now: i64) -> bool {
        let e = now - (self.grid + self.period);
        self.pending = true;
        self.grid = if self.period != HOP as i64 || e < 0 || e > self.period / 2 { now } else { now - e + e / 32 };
        e > self.period - 24 && e < 10 * self.period
    }
    /// Duas faltas em um minuto: este PC precisa de mais um período guardado.
    fn miss(&mut self, now: i64) -> bool {
        if now - self.missed_at > 60 * crate::SR as i64 { self.missed = 0 }
        (self.missed, self.missed_at) = (self.missed + 1, now);
        self.missed >= 2 && self.target == HOP as u32
    }
}
fn timer() -> Result<Ev> { unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0).map(Ev) } }
impl Out {
    pub fn null() -> Result<Self> {
        Ok(Self { sink: Sink::Null { t0: 0, done: 0 }, ev: timer()?, fifo: DriftFifo::new(OUT_FIFO), id: "null".into(), primed: false, bad: false, pace: None, fed: Instant::now(), #[cfg(test)] t_end: 0 })
    }
    /// `private`: a saída do microfone virtual, que nenhuma captura de som do PC pode ouvir.
    pub fn open(en: &IMMDeviceEnumerator, id: &str, private: bool) -> Result<Self> {
        let dev = open_device(en, id)?;
        let open = |fl| open_client(&dev, AUDCLNT_STREAMFLAGS_EVENTCALLBACK | fl, 40, |c, _| if c == 1 { [(1, 4), (2, 3), (1, 4)] } else { [(2, 3), (1, 4), (2, 3)] });
        // Windows que não conhece a proteção: abre sem ela.
        let (client, ch) = if private { open(PREVENT_LOOPBACK_CAPTURE).or_else(|_| open(0))? } else { open(0)? };
        let ev = Ev::auto()?;
        unsafe {
            client.SetEventHandle(ev.0)?;
            // Quando uma call começa, o Windows abaixa os outros apps; a voz do usuário não pode cair junto.
            if let Ok(c) = client.GetService::<IAudioSessionControl>().and_then(|c| c.cast::<IAudioSessionControl2>()) { let _ = c.SetDuckingPreference(true); }
            let mut period = 0i64;
            client.GetDevicePeriod(Some(&mut period), None)?;
            let target = (2 * (period as u32 * 3 / 625)).max(2 * HOP as u32).min(client.GetBufferSize()?);
            Ok(Self { sink: Sink::Wasapi { render: client.GetService()?, client, ch, target }, ev, fifo: DriftFifo::new(OUT_FIFO), id: id.into(), primed: false, bad: false, pace: None, fed: Instant::now(), #[cfg(test)] t_end: 0 })
        }
    }
    /// A saída da call: o menor atraso que o dispositivo aguenta. Sem o temporizador, fica no modo comum.
    fn fast(mut self) -> Self {
        let mut period = 0i64;
        if let Sink::Wasapi { client, .. } = &self.sink { let _ = unsafe { client.GetDevicePeriod(Some(&mut period), None) }; }
        self.pace = Pace::new(if period > 0 { period * 3 / 625 } else { HOP as i64 }).ok();
        if let Some(p) = &self.pace { self.fifo = DriftFifo::new(p.fifo()) }
        self
    }
    /// Quadro novo da voz.
    fn push(&mut self, f: &[f32; HOP]) {
        self.fifo.push(f);
        if let Some(p) = &mut self.pace { p.pushed = now_samples() }
    }
    /// Um quadro (ou silêncio) para o dispositivo.
    fn write(sink: &mut Sink, b: Option<&[f32; HOP]>) -> Result<()> {
        match sink {
            Sink::Null { done, .. } => *done += 1,
            Sink::Wasapi { render, ch, .. } => unsafe {
                let p = render.GetBuffer(HOP as u32)? as *mut f32;
                if let Some(b) = b { for (o, v) in std::slice::from_raw_parts_mut(p, HOP * *ch).chunks_exact_mut(*ch).zip(b) { o.fill(*v) } }
                render.ReleaseBuffer(HOP as u32, if b.is_some() { 0 } else { AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 })?;
            },
        }
        Ok(())
    }
    fn paced(&mut self) -> Result<u32> {
        let mut g = 0;
        let Self { sink, fifo, primed, pace: Some(p), fed, .. } = self else { return Ok(0) };
        loop {
            let now = now_samples();
            let owed = match sink {
                Sink::Null { t0, done } => {
                    let due = (now - *t0) / HOP as i64;
                    if due - *done > 10 { *done = due - 1 } // depois de uma suspensão não corre atrás do prejuízo
                    due > *done
                }
                Sink::Wasapi { client, .. } => {
                    let pad = unsafe { client.GetCurrentPadding()? };
                    #[cfg(test)]
                    if !p.pending { tests::PADS.lock().unwrap().push(pad) }
                    pad + HOP as u32 <= p.target
                }
            };
            // Cheio há muito tempo: o driver parou de consumir sem dar erro nenhum. Reabrir é o que resolve.
            if !owed { return if fed.elapsed() > STALL { Err(AUDCLNT_E_DEVICE_INVALIDATED.into()) } else { Ok(g) } }
            if !p.pending && p.ask(now) && *primed && p.period == HOP as i64 && p.target == HOP as u32 && matches!(sink, Sink::Wasapi { .. }) {
                g += 1;
                if p.miss(now) { p.target += p.period as u32; Self::write(sink, None)?; }
            }
            let age = (p.grid - p.pushed) as isize;
            let left = p.grid + p.wait - now;
            if !fifo.ready(age) && left > 0 {
                unsafe { SetWaitableTimer(p.timer.0, &-(left * 625 / 3), 0, None, None, false)? };
                return Ok(g);
            }
            let mut b = [0f32; HOP];
            #[cfg(test)]
            if *primed { let a = fifo.available(); tests::STATS.pull(a, now - self.t_end + a as i64) }
            let ok = fifo.pull_at(&mut b, age);
            g += (*primed && !ok) as u32;
            *primed = ok;
            #[cfg(test)]
            if tests::SINK.lock().unwrap().is_some() { b.fill(0.) }
            Self::write(sink, Some(&b))?;
            *fed = Instant::now();
            p.pending = false;
        }
    }
    pub fn start(&mut self) -> Result<()> {
        self.fed = Instant::now();
        unsafe {
            match &mut self.sink {
                Sink::Wasapi { client, render, .. } => {
                    render.GetBuffer(HOP as u32)?;
                    render.ReleaseBuffer(HOP as u32, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
                    client.Start()
                }
                Sink::Null { t0, .. } => { *t0 = now_samples(); SetWaitableTimer(self.ev.0, &-100_000, 10, None, None, false) }
            }
        }
    }
    /// Completa o buffer da saída com quadros de `next`.
    pub fn fill(sink: &mut Sink, mut next: impl FnMut(&mut [f32; HOP])) -> Result<()> {
        let mut b = [0f32; HOP];
        match sink {
            Sink::Null { t0, done } => {
                let due = (now_samples() - *t0) / HOP as i64;
                // Depois de uma pausa longa (suspensão) não corre atrás do prejuízo.
                let n = if due - *done > 10 { 1 } else { due - *done };
                *done = due;
                for _ in 0..n { next(&mut b) }
            }
            Sink::Wasapi { client, render, ch, target } => unsafe {
                let mut pad = client.GetCurrentPadding()?;
                #[cfg(test)]
                tests::PADS.lock().unwrap().push(pad);
                while pad + HOP as u32 <= *target {
                    next(&mut b);
                    let d = std::slice::from_raw_parts_mut(render.GetBuffer(HOP as u32)? as *mut f32, HOP * *ch);
                    #[cfg(test)]
                    if tests::SINK.lock().unwrap().is_some() { b.fill(0.) }
                    for (o, v) in d.chunks_exact_mut(*ch).zip(&b) { o.fill(*v) }
                    render.ReleaseBuffer(HOP as u32, 0)?;
                    pad += HOP as u32;
                }
            },
        }
        Ok(())
    }
    /// Alimenta a saída pela fila. Devolve quantas vezes faltou áudio.
    pub fn service(&mut self) -> Result<u32> {
        if self.pace.is_some() { return self.paced() }
        let (fifo, primed, mut g) = (&mut self.fifo, &mut self.primed, 0);
        #[cfg(test)]
        let t_end = self.t_end;
        Self::fill(&mut self.sink, |b| {
            #[cfg(test)]
            if *primed { let a = fifo.available(); tests::STATS.pull(a, now_samples() - t_end + a as i64) }
            let ok = fifo.pull(b);
            g += (*primed && !ok) as u32; // conta o começo da falha, não cada quadro dela
            *primed = ok;
        })?;
        Ok(g)
    }
}
impl Drop for Out {
    fn drop(&mut self) { if let Sink::Wasapi { client, .. } = &self.sink { unsafe { let _ = client.Stop(); } } }
}

pub(super) struct App { pub rx: RingRx, pub fifo: DriftFifo }

// ---------------------------------------------------------------- "Testar minha voz"

const TEST_SECS: usize = 6;
/// Pausa entre o original e o filtrado, em quadros.
const PAUSE: u32 = 40;
/// Quadros seguidos de filtro até o modelo estar aquecido e a transição interna dele ter acabado.
const PROC_READY: u32 = 60;
/// Quadros para encher as linhas de atraso antes de usá-las.
const LINE_READY: u32 = 12;
/// Quadros até o Denoiser voltar por inteiro ao som original depois do teste com o filtro desligado.
const SETTLE: u32 = 20;
/// Testes automáticos tocam a -60 dB: nada audível na máquina do usuário.
const PLAY_GAIN: f32 = if cfg!(test) { 0.001 } else { 1. };

/// Voz gravada, só na memória. Zerada ao ser descartada.
struct Take { raw: Vec<f32>, filt: Vec<f32>, n: usize, pos: Arc<AtomicU32> }
impl Take {
    fn new() -> Self {
        // Valor diferente de zero para o Windows entregar as páginas agora, e não na thread de áudio.
        let v = || vec![f32::MIN_POSITIVE; TEST_SECS * crate::SR];
        Self { raw: v(), filt: v(), n: 0, pos: Arc::new(AtomicU32::new(0)) }
    }
    /// `true` quando encheu.
    fn push(&mut self, raw: &[f32; HOP], filt: &[f32; HOP]) -> bool {
        let to = self.n..self.n + HOP;
        self.raw[to.clone()].copy_from_slice(raw);
        self.filt[to].copy_from_slice(filt);
        self.n += HOP;
        self.pos.store(self.n as u32, Relaxed);
        self.n + HOP > self.raw.len()
    }
}
impl Drop for Take {
    fn drop(&mut self) {
        self.raw.fill(0.);
        self.filt.fill(0.);
        std::hint::black_box((&self.raw, &self.filt));
    }
}

/// Etapa da voz na thread de áudio: o filtro da call e, durante o teste, a gravação. Com o filtro
/// desligado o teste roda o modelo só para gravar, e a call continua com o som original de sempre.
struct Voice { den: Denoiser, mic: Delay, same: Delay, dry: Delay, late: usize, age: u32, settle: u32, proc: u32, live_dry: bool }
impl Voice {
    fn new() -> Self { Self { den: Denoiser::new(), mic: Delay::new(), same: Delay::new(), dry: Delay::new(), late: 0, age: 0, settle: 0, proc: PROC_READY, live_dry: false } }
    fn reset(&mut self) { self.den.reset(); self.proc = PROC_READY }
    /// `f` = voz depois do eco; `mic` = o microfone cru do mesmo quadro; `late` = atraso do eco nele.
    /// Devolve `true` quando a gravação encheu.
    fn process(&mut self, f: &mut [f32; HOP], mic: &[f32; HOP], late: usize, on: bool, intensity: f32, take: Option<&mut Take>) -> bool {
        if take.is_some() { self.age = self.age.saturating_add(1); self.settle = SETTLE } else { self.age = 0; self.settle = self.settle.saturating_sub(1) }
        let busy = take.is_some() || self.settle > 0;
        if busy || self.live_dry {
            self.mic.push(mic);
            // O eco atrasa a voz; o original recebe o mesmo atraso, com a mesma transição.
            let same = if late == self.late { self.mic.read(late) } else { cross(&self.mic.read(self.late), &self.mic.read(late)) };
            self.late = late;
            self.same.push(&same);
            self.dry.push(f);
        }
        let ready = self.age > LINE_READY;
        // `bypass` tem o mesmo atraso de `process` e faz a transição sozinho.
        if on || ready { self.den.process(f, intensity); self.proc = (self.proc + 1).min(PROC_READY) } else { self.den.bypass(f); self.proc = 0 }
        let full = match take {
            Some(t) if ready => {
                // Guarda a voz só filtrada: timbre, efeito e volume entram ao tocar, e dá para trocá-los enquanto se ouve.
                self.proc >= PROC_READY && t.push(&self.same.read(denoise::LATENCY), f)
            }
            _ => false,
        };
        let dry = !on && busy && (ready || self.live_dry);
        if dry || self.live_dry {
            let d = self.dry.read(denoise::LATENCY);
            *f = match (self.live_dry, dry) { (true, true) => d, (false, _) => cross(f, &d), _ => cross(&d, f) };
        }
        self.live_dry = dry;
        full
    }
}

/// O que a call faz com a voz depois do filtro: timbre, efeito, volume e limitador, com os ajustes daquele instante.
struct Finish { soft: Soft, tone: Timbre, fx: Effects, loud: Mixer }
impl Finish {
    fn new() -> Self { Self { soft: Soft::new(), tone: Timbre::new(), fx: Effects::new(), loud: Mixer::new() } }
    fn process(&mut self, f: &mut [f32; HOP], s: &Shared) {
        let (p, eq) = s.tone();
        self.soft.process(f, s.soft_s.load(Relaxed) != 0);
        self.tone.process(f, p, eq);
        self.fx.set_mine(s.mine());
        self.fx.process(f, s.effect.load(Relaxed), getf(&s.effect_amount));
        self.loud.auto = s.auto_volume.load(Relaxed) != 0;
        self.loud.process(f, s.voice_gain(), None, 0.);
    }
}
/// O que toca em cada quadro: original, pausa, filtrado. O original fica cru. Com `again`, só o filtrado, repetindo.
struct Script { take: Box<Take>, k: u32, halt: bool, over: bool, again: bool, finish: Option<(Finish, &'static Shared)> }
impl Script {
    fn new(take: Box<Take>, again: bool, s: &'static Shared) -> Self {
        let mut f = Finish::new();
        // Passa a gravação uma vez, muda: o volume já começa sabendo o nível da voz, como na call.
        for c in take.filt[..take.n].chunks_exact(HOP) { f.process(&mut c.try_into().unwrap(), s) }
        let k = if again { (take.n / HOP) as u32 + PAUSE } else { 0 };
        Self { take, k, halt: false, over: false, again, finish: Some((f, s)) }
    }
    /// Preenche um quadro. Com `stop`, este quadro some em fade e é o último com som.
    fn next(&mut self, b: &mut [f32; HOP], stop: bool) {
        b.fill(0.);
        if self.over || self.halt { self.over = true; return }
        let n = (self.take.n / HOP) as u32;
        let (src, i) = if self.k < n { (&self.take.raw, self.k) } else { (&self.take.filt, self.k.wrapping_sub(n + PAUSE)) };
        if i < n {
            let at = i as usize * HOP;
            let mut x: [f32; HOP] = src[at..at + HOP].try_into().unwrap();
            if self.k >= n { if let Some((f, s)) = &mut self.finish { f.process(&mut x, s) } }
            for (j, (o, v)) in b.iter_mut().zip(&x).enumerate() {
                let up = (j + 1) as f32 / HOP as f32;
                let g = if i == 0 { up } else { 1. } * if i == n - 1 || stop { 1. - up } else { 1. };
                *o = v.clamp(-1., 1.) * g * PLAY_GAIN;
            }
        }
        self.k += 1;
        self.halt = stop;
        self.over = self.k >= 2 * n + PAUSE;
        // Volta para a pausa entre as duas partes, e dela para o filtrado.
        if self.over && self.again && !stop { (self.k, self.over) = (n, false) }
    }
}

const PLAYING: u32 = 0;
const FAILED: u32 = 2;
struct PlayCtl { stop: AtomicBool, pos: AtomicU32, end: AtomicU32 }
/// Reprodução na saída padrão do usuário, em thread própria, longe da thread de áudio da call.
struct Player { ctl: Arc<PlayCtl>, frames: u32, again: bool, th: Option<JoinHandle<()>> }
impl Player {
    fn start(s: &'static Shared, take: Box<Take>, null: bool, stop_gen: u32, again: bool) -> Self {
        let ctl = Arc::new(PlayCtl { stop: AtomicBool::new(false), pos: AtomicU32::new(0), end: AtomicU32::new(PLAYING) });
        let (c, frames) = (ctl.clone(), (take.n / HOP) as u32);
        let th = std::thread::Builder::new().name("nitido-teste".into()).spawn(move || {
            let _com = Com::new();
            let r = play(s, Script::new(take, again, s), null, stop_gen, &c);
            c.end.store(if r.is_ok() { 1 } else { FAILED }, Release);
        }).ok();
        if th.is_none() { ctl.end.store(FAILED, Release) }
        Self { ctl, frames, again, th }
    }
    /// (test_state, progresso da etapa)
    fn stage(&self) -> (u32, f32) {
        let (k, n) = (self.ctl.pos.load(Relaxed), self.frames.max(1));
        if self.again { return (3, (k.saturating_sub(n + PAUSE) as f32 / n as f32).min(1.)) }
        if k < n + PAUSE { (2, (k as f32 / n as f32).min(1.)) } else { (3, ((k - n - PAUSE) as f32 / n as f32).min(1.)) }
    }
}
impl Drop for Player {
    fn drop(&mut self) { self.ctl.stop.store(true, Release); if let Some(t) = self.th.take() { let _ = t.join(); } }
}

/// Saída onde o teste pode tocar: a padrão, desde que não seja o microfone virtual.
pub(super) fn playable(v: &Snapshot) -> Option<&String> { v.default_render.as_ref().filter(|d| v.cable.as_ref().is_none_or(|c| c.render_id != **d)) }

fn play(s: &Shared, mut script: Script, null: bool, stop_gen: u32, c: &PlayCtl) -> Result<()> {
    let gone = || windows::core::Error::from(AUDCLNT_E_DEVICE_INVALIDATED);
    let mut out = if null { Out::null()? } else {
        let en = enumerator()?;
        let v = scan(&en)?; // de novo: a saída padrão pode ter mudado durante a gravação
        Out::open(&en, playable(&v).ok_or_else(gone)?, false)?
    };
    let tail = match &out.sink { Sink::Wasapi { target, .. } => target / HOP as u32 + 1, _ => 1 };
    let mut task = 0;
    let mmcss = unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &mut task) };
    let (mut left, mut seen) = (tail, Instant::now());
    let r = out.start().and_then(|_| loop {
        unsafe { WaitForSingleObject(out.ev.0, 100) };
        let halt = c.stop.load(Acquire) || s.test_stop.load(Relaxed) != stop_gen || s.quit.load(Relaxed) != 0 || !v_open(s);
        let mut fed = false;
        let r = Out::fill(&mut out.sink, |b| {
            fed = true;
            if script.over { left = left.saturating_sub(1) } // silêncio até o fim do som sair do buffer
            script.next(b, halt);
            #[cfg(test)]
            tests::PLAYED.lock().unwrap().extend_from_slice(b);
        });
        c.pos.store(script.k, Relaxed);
        if r.is_err() { break r }
        if fed { seen = Instant::now() }
        if left == 0 { break Ok(()) }
        if seen.elapsed() > STALL { break Err(gone()) }
    });
    if let Ok(h) = mmcss { unsafe { let _ = AvRevertMmThreadCharacteristics(h); } }
    r
}

enum Phase { Idle, /** esperando o microfone abrir */ Arming(Instant), /** não há onde tocar: passa por 1 para a janela perceber a nova tentativa */ Refused(Instant), Recording(Arc<AtomicU32>), Playing(Player), Failed }
/// Máquina de estados do teste. Roda no supervisor, o único que escreve test_state e test_progress.
struct VoiceTest { phase: Phase, again: bool, start: u32, stop: u32, /** reproduções terminando o fade */ old: Vec<Player> }
impl VoiceTest {
    fn new(s: &Shared) -> Self { Self { phase: Phase::Idle, again: false, start: s.test_start.load(Relaxed), stop: s.test_stop.load(Relaxed), old: vec![] } }
    fn busy(&self) -> bool { !matches!(self.phase, Phase::Idle | Phase::Failed) || !self.old.is_empty() }
    /// Interrompe o que houver e descarta a gravação.
    fn cancel(&mut self, c: &Ctl) {
        match std::mem::replace(&mut self.phase, Phase::Idle) {
            Phase::Recording(_) => { c.take.post(None); c.wake_audio.set() }
            Phase::Playing(p) => { p.ctl.stop.store(true, Release); self.old.push(p) }
            _ => {}
        }
    }
    fn tick(&mut self, s: &'static Shared, c: &Ctl, mic_ok: bool, out_ok: bool, null: bool) {
        let (start, stop) = (s.test_start.load(Acquire), s.test_stop.load(Acquire));
        let started = start != self.start;
        let halt = stop != self.stop || !v_open(s) || s.quit.load(Relaxed) != 0;
        (self.start, self.stop) = (start, stop);
        if started || halt { self.cancel(c) }
        if started { self.again = s.test_loop.load(Relaxed) != 0 }
        if started && !halt { self.phase = if out_ok || null { Phase::Arming(Instant::now()) } else { Phase::Refused(Instant::now()) } }
        if matches!(self.phase, Phase::Refused(t) if t.elapsed() > Duration::from_millis(250)) { self.phase = Phase::Failed }
        if let Phase::Arming(t) = self.phase {
            if mic_ok {
                let t = Box::new(Take::new());
                self.phase = Phase::Recording(t.pos.clone());
                c.take.post(Some(t));
                c.wake_audio.set();
            } else if t.elapsed() > Duration::from_secs(1) { self.phase = Phase::Idle } // a janela desiste em 2 s
        }
        if !mic_ok && matches!(self.phase, Phase::Recording(_)) { self.cancel(c) }
        if let Some(t) = c.take_done.swap(None) {
            // Uma gravação cancelada pode ter acabado no mesmo instante: só vale a atual.
            if matches!(&self.phase, Phase::Recording(p) if Arc::ptr_eq(p, &t.pos)) { self.phase = Phase::Playing(Player::start(s, t, null, stop, self.again)) }
        }
        if let Phase::Playing(p) = &self.phase {
            match p.ctl.end.load(Acquire) { PLAYING => {} FAILED => self.phase = Phase::Failed, _ => self.phase = Phase::Idle }
        }
        self.old.retain(|p| p.th.as_ref().is_some_and(|t| !t.is_finished()));
        let (st, k) = match &self.phase {
            Phase::Recording(p) => match p.load(Relaxed) { 0 => (0, 0.), n => (1, n as f32 / (TEST_SECS * crate::SR) as f32) },
            Phase::Playing(p) => p.stage(),
            Phase::Refused(_) => (1, 0.),
            Phase::Failed => (4, 0.),
            _ => (0, 0.),
        };
        setf(&s.test_progress, k);
        s.test_state.store(st, Release);
    }
}

// ---------------------------------------------------------------- "Ouvir ao vivo"

/// A voz como a call a ouve, sem os sons nem o aplicativo transmitido, a caminho do fone.
struct Ear { tx: RingTx, loud: Mixer }
/// Toca em thread própria, como o teste: um fone lento não pode atrasar a call.
struct Listen { id: String, stop: Arc<AtomicBool>, th: Option<JoinHandle<()>> }
impl Listen {
    fn start(c: &Ctl, id: &str, null: bool) -> Self {
        let (tx, rx) = ring(8_192);
        c.ear.post(Some(Ear { tx, loud: Mixer::new() }));
        c.wake_audio.set();
        let stop = Arc::new(AtomicBool::new(false));
        let (st, dev) = (stop.clone(), id.to_string());
        let th = std::thread::Builder::new().name("nitido-ouvir".into()).spawn(move || { let _com = Com::new(); let _ = hear(rx, &dev, null, &st); }).ok();
        Self { id: id.into(), stop, th }
    }
    fn alive(&self) -> bool { self.th.as_ref().is_some_and(|t| !t.is_finished()) }
}
impl Drop for Listen {
    fn drop(&mut self) { self.stop.store(true, Release); if let Some(t) = self.th.take() { let _ = t.join(); } }
}
fn hear(mut rx: RingRx, id: &str, null: bool, stop: &AtomicBool) -> Result<()> {
    let mut out = if null { Out::null()? } else { Out::open(&enumerator()?, id, false)? };
    let mut task = 0;
    let mmcss = unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &mut task) };
    let mut b = [0f32; HOP];
    while rx.pop(&mut b) > 0 {} // o que chegou enquanto a saída abria já é passado
    let (mut g, mut seen, mut left) = (0f32, Instant::now(), 6);
    let r = out.start().and_then(|_| loop {
        unsafe { WaitForSingleObject(out.ev.0, 100) };
        while rx.len() >= HOP { rx.pop(&mut b); out.fifo.push(&b); }
        let halt = stop.load(Acquire);
        let fifo = &mut out.fifo;
        let mut fed = false;
        let r = Out::fill(&mut out.sink, |b| {
            fed = true;
            fifo.pull(b);
            let to = if halt { 0. } else { 1. };
            for v in b.iter_mut() { g += (to - g).clamp(-1. / HOP as f32, 1. / HOP as f32); *v *= g * PLAY_GAIN; }
            if halt { left -= 1 } // o fade e o que ainda está no aparelho
            #[cfg(test)]
            tests::PLAYED.lock().unwrap().extend_from_slice(b);
        });
        if r.is_err() || halt && left <= 0 { break r }
        if fed { seen = Instant::now() }
        if seen.elapsed() > STALL { break Err(AUDCLNT_E_DEVICE_INVALIDATED.into()) }
    });
    if let Ok(h) = mmcss { unsafe { let _ = AvRevertMmThreadCharacteristics(h); } }
    r
}
/// Liga, desliga e religa quando a saída padrão muda. Roda no supervisor.
fn listen_tick(s: &Shared, c: &Ctl, cur: &mut Option<Listen>, tries: &mut (u32, Instant), ok: bool, dev: Option<&String>) {
    if !v_open(s) { s.listen.store(0, Relaxed) } // fechou a janela: não volta sozinho
    let null = null_output();
    let nowhere = "null".to_string();
    let want = if null { Some(&nowhere) } else { dev }.filter(|_| ok && s.listen.load(Acquire) != 0 && s.quit.load(Relaxed) == 0);
    if cur.as_ref().is_some_and(|l| Some(&l.id) != want || !l.alive()) {
        if cur.as_ref().is_some_and(|l| !l.alive()) { tries.0 += 1 }
        c.ear.post(None);
        c.wake_audio.set();
        *cur = None;
        tries.1 = Instant::now();
    }
    if s.listen.load(Relaxed) == 0 { tries.0 = 0 }
    if let (None, Some(id)) = (&cur, want) { if tries.0 < 3 && (tries.0 == 0 || tries.1.elapsed() > Duration::from_millis(500)) { *cur = Some(Listen::start(c, id, null)); } }
    s.listen_state.store(if s.listen.load(Relaxed) == 0 { 0 } else if cur.is_some() { 1 } else if tries.0 >= 3 || (ok && want.is_none()) { 2 } else { 0 }, Release);
}

// ---------------------------------------------------------------- thread de áudio

fn rms(b: &[f32]) -> f32 { (b.iter().map(|v| v * v).sum::<f32>() / b.len() as f32).sqrt() }

/// Apertar para falar. Solta 0,25 s depois da tecla: a voz sai do filtro um pouco atrasada, e o fim da palavra se perderia.
#[derive(Default)]
struct Hold { left: u32 }
impl Hold {
    /// `active` = o modo vale; `down` = tecla apertada agora. Devolve se o microfone fica aberto neste quadro.
    fn step(&mut self, active: bool, down: bool) -> bool {
        if !active { self.left = 0; return true }
        self.left = if down { 25 } else { self.left.saturating_sub(1) };
        self.left > 0
    }
}
/// Lida direto do teclado, sem tomar a tecla do jogo. Vale também para os botões do mouse.
fn key_down(k: u32) -> bool { k < 256 && unsafe { GetAsyncKeyState(k as i32) } as u16 & 0x8000 != 0 }
/// A voz já chegou no máximo que o microfone mede: três amostras no topo no mesmo quadro.
fn clipped(f: &[f32; HOP]) -> bool { f.iter().filter(|v| v.abs() >= 0.99).count() >= 3 }

fn audio_thread(s: &'static Shared, c: Arc<Ctl>) {
    let _com = Com::new();
    let (mut voice, mut echo) = (Voice::new(), Echo::new());
    let mut take: Option<Box<Take>> = None;
    let mut ear: Option<Ear> = None;
    let mut mixer = Mixer::new();
    let (mut tone, mut fx, mut gate) = (Timbre::new(), Effects::new(), Gate::default());
    let mut soft = Soft::new();
    let mut app_fx = Effects::new();
    let mut hold = Hold::default();
    let (mut pads, mut pbuf): (Option<App>, _) = (None, [0f32; HOP]);
    let (mut mic, mut out, mut refr, mut app): (Option<Mic>, Option<Out>, Option<Reference>, Option<App>) = (None, None, None, None);
    let (mut abuf, mut load) = ([0f32; HOP], 0f32);
    let mut task = 0;
    let mmcss = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task) };
    // Serviço MMCSS desligado: ainda assim à frente dos programas comuns.
    if mmcss.is_err() { unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL); } }
    // Números denormais em silêncio custam dezenas de vezes mais CPU.
    #[cfg(target_arch = "x86_64")]
    #[allow(deprecated)]
    unsafe { use std::arch::x86_64::*; _mm_setcsr(_mm_getcsr() | 0x8040) }
    let glitch = |n: u32| if n > 0 { s.glitches.fetch_add(n, Relaxed); };
    let die = |d: &AtomicBool, bad: &mut bool| { *bad = true; d.store(true, Release); c.notify.set(); };
    while !c.quit_audio.load(Acquire) {
        if c.mic.poll(&mut mic) {
            if let Some(m) = &mut mic {
                voice.reset();
                m.seen = Instant::now();
                if let Some(r) = &mut refr { r.e.tl.jumped = true }
                if unsafe { m.client.Start() }.is_err() { die(&c.mic.dead, &mut m.bad) }
            }
            if let Some(o) = &mut out { o.primed = false }
        }
        if c.out.poll(&mut out) { if let Some(o) = &mut out { if o.start().is_err() { die(&c.out.dead, &mut o.bad) } } }
        if c.refr.poll(&mut refr) { echo.fresh = 2; if let Some(r) = &mut refr { if unsafe { r.client.Start() }.is_err() { die(&c.refr.dead, &mut r.bad) } } }
        if c.app.poll(&mut app) { if let Some(a) = &mut app { while a.rx.pop(&mut abuf) > 0 {} } }
        c.pads.poll(&mut pads);
        c.take.poll(&mut take);
        c.ear.poll(&mut ear);

        let mut h = [c.wake_audio.0; 4];
        let mut n = 1;
        if let Some(m) = mic.as_ref().filter(|m| !m.bad) { h[n] = m.ev.0; n += 1 }
        if let Some(o) = out.as_ref().filter(|o| !o.bad) {
            h[n] = o.ev.0;
            n += 1;
            if let Some(p) = o.pace.as_ref().filter(|p| p.pending) { h[n] = p.timer.0; n += 1 }
        }
        let w = unsafe { WaitForMultipleObjects(&h[..n], false, if n > 1 { 200 } else { INFINITE }) };
        if w == WAIT_FAILED { std::thread::sleep(Duration::from_millis(5)) } // nunca girar em falso nesta prioridade

        if let Some(m) = mic.as_mut().filter(|m| !m.bad) {
            let r = m.drain(|f, t| {
                let t0 = Instant::now();
                #[cfg(test)]
                tests::inject(f);
                let raw = *f;
                let ui = s.ui_alive.load(Relaxed) != 0;
                if ui { setf(&s.mic_level, rms(f)); if clipped(f) { s.clipped.fetch_add(1, Relaxed); } }
                let key = s.talk();
                let open = hold.step(key.is_some(), key.is_some_and(key_down));
                s.talking.store((open && key.is_some()) as u32, Relaxed);
                if let Some(r) = refr.as_mut().filter(|r| !r.bad) { if r.drain().is_err() { die(&c.refr.dead, &mut r.bad) } }
                let late = echo.process(f, t, refr.as_mut().filter(|r| !r.bad).map(|r| &mut r.e), s.echo.load(Relaxed) != 0);
                if voice.process(f, &raw, late, s.enabled.load(Relaxed) != 0, getf(&s.intensity), take.as_deref_mut()) {
                    c.take_done.swap(take.take());
                    c.notify.set();
                }
                #[cfg(test)]
                tests::live(f);
                let (p, eq) = s.tone();
                soft.process(f, s.soft_s.load(Relaxed) != 0);
                tone.process(f, p, eq);
                fx.set_mine(s.mine());
                fx.process(f, s.effect.load(Relaxed), getf(&s.effect_amount));
                // O filtro continua rodando no mudo, para a volta sair limpa.
                let duck = gate.process(f, s.muted.load(Relaxed) != 0 || !open, s.duck.load(Relaxed) != 0);
                mixer.auto = s.auto_volume.load(Relaxed) != 0;
                if let Some(e) = &mut ear { let mut y = *f; e.loud.auto = mixer.auto; e.loud.process(&mut y, s.voice_gain(), None, 0.); e.tx.push(&y); }
                // Desligar o som do app zera o ganho; o Mixer faz a descida e o supervisor remove a captura depois.
                let gain = if s.app_on.load(Relaxed) != 0 { getf(&s.app_volume) * duck } else { 0. };
                let pads = pads.as_mut().and_then(|a| {
                    loop { let k = a.rx.pop(&mut pbuf); if k == 0 { break } a.fifo.push(&pbuf[..k]) }
                    (a.fifo.pull(&mut pbuf) || pbuf.iter().any(|v| *v != 0.)).then_some(&pbuf)
                });
                if let Some(a) = &mut app {
                    loop { let k = a.rx.pop(&mut abuf); if k == 0 { break } a.fifo.push(&abuf[..k]) }
                    // `false` também cobre o fade final: só vira None quando o quadro já é silêncio puro.
                    let sound = a.fifo.pull(&mut abuf) || abuf.iter().any(|v| *v != 0.);
                    app_fx.set_mine(s.mine());
                    let sound = app_fx.cast(&mut abuf, sound, s.cast(), getf(&s.effect_amount));
                    mixer.process_with(f, s.voice_gain(), sound.then_some(&abuf), gain, pads);
                    if ui { setf(&s.app_level, rms(&abuf) * gain) }
                } else {
                    app_fx.cast(&mut abuf, false, 0, 0.); // o proximo app comeca limpo
                    mixer.process_with(f, s.voice_gain(), None, gain, pads);
                    if ui { setf(&s.app_level, 0.) }
                }
                #[cfg(test)]
                tests::mixed(f);
                if let Some(o) = &mut out {
                    o.push(f);
                    #[cfg(test)]
                    { o.t_end = t + HOP as i64 }
                }
                if ui { setf(&s.out_level, rms(f)) }
                let ms = t0.elapsed().as_secs_f32() * 1000.;
                load += 0.05 * (ms - load);
                setf(&s.load, load);
                s.engine_beat.fetch_add(1, Relaxed);
                #[cfg(test)]
                tests::STATS.frame(ms);
            });
            match r { Ok(g) => glitch(g), Err(_) => die(&c.mic.dead, &mut m.bad) }
            if !m.bad && m.seen.elapsed() > STALL { die(&c.mic.dead, &mut m.bad) }
        }
        if let Some(o) = out.as_mut().filter(|o| !o.bad) {
            // Sem microfone não há o que tocar nem falha a contar: só silêncio até o supervisor fechar.
            match o.service() { Ok(g) => if mic.as_ref().is_some_and(|m| !m.bad) { glitch(g) }, Err(_) => die(&c.out.dead, &mut o.bad) }
        }
    }
    drop((mic, out, refr, app, pads, take, ear));
    if let Ok(h) = mmcss { unsafe { let _ = AvRevertMmThreadCharacteristics(h); } }
}

// ---------------------------------------------------------------- supervisor

/// Nova tentativa com espera crescente (0,5 a 5 s).
struct Retry { next: Instant, wait: Duration, ok_at: Instant }
impl Retry {
    const MIN: Duration = Duration::from_millis(500);
    fn new() -> Self { let n = Instant::now(); Self { next: n, wait: Self::MIN, ok_at: n } }
    fn due(&self) -> bool { Instant::now() >= self.next }
    fn now(&mut self) { self.next = Instant::now() }
    fn failed(&mut self) { self.next = Instant::now() + self.wait; self.wait = (self.wait * 2).min(Duration::from_secs(5)) }
    /// Não abriu. Em uso exclusivo por outro programa pode vagar a qualquer momento, sem aviso do Windows: no
    /// máximo 1 s de espera.
    fn refused(&mut self, e: HRESULT) {
        if e == AUDCLNT_E_DEVICE_IN_USE { self.wait = self.wait.min(Duration::from_secs(1)) }
        self.failed();
    }
    /// O stream aberto morreu: se durou, a espera volta ao mínimo.
    fn died(&mut self) { if self.ok_at.elapsed() > Duration::from_secs(10) { self.wait = Self::MIN } self.failed() }
    fn ok(&mut self) { self.ok_at = Instant::now() }
    /// Já falhou várias vezes seguidas: abrir por um instante não quer dizer que voltou.
    fn shaky(&self, open: bool) -> bool { self.wait > Duration::from_secs(1) && !(open && self.ok_at.elapsed() > STALL * 2) }
}

fn denied(root: HKEY, sub: PCWSTR) -> bool {
    let mut b = [0u16; 16];
    let mut n = std::mem::size_of_val(&b) as u32;
    unsafe { RegGetValueW(root, sub, w!("Value"), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)).is_ok() && String::from_utf16_lossy(&b).starts_with("Deny") }
}
/// Configurações > Privacidade > Microfone. Bloqueado, o Windows ora nega, ora entrega só silêncio.
fn privacy_blocked() -> bool {
    let (all, desktop) = (w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone"), w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone\\NonPackaged"));
    denied(HKEY_LOCAL_MACHINE, all) || denied(HKEY_CURRENT_USER, all) || denied(HKEY_CURRENT_USER, desktop)
}

/// `v` = ui_alive (PID+1). Se a janela travou e não zerou o campo, o motor não pode ficar ligado para sempre.
fn process_alive(v: u32) -> bool {
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, v.wrapping_sub(1)) {
            Ok(h) => { let a = WaitForSingleObject(h, 0) != WAIT_OBJECT_0; let _ = CloseHandle(h); a }
            Err(e) => e.code() != HRESULT::from_win32(ERROR_INVALID_PARAMETER.0),
        }
    }
}

fn null_output() -> bool {
    (cfg!(any(test, debug_assertions)) || std::env::var_os("NITIDO_INSTANCE").is_some()) && std::env::var("NITIDO_OUT").is_ok_and(|v| v == "null")
}

struct Audio { ctl: Arc<Ctl>, th: Option<JoinHandle<()>> }
impl Drop for Audio {
    fn drop(&mut self) {
        self.ctl.quit_audio.store(true, Release);
        self.ctl.wake_audio.set();
        if let Some(t) = self.th.take() { let _ = t.join(); }
    }
}

/// Enumerador com o aviso de mudanças registrado enquanto existir.
struct Watcher { en: IMMDeviceEnumerator, cb: IMMNotificationClient }
impl Watcher {
    fn new(c: &Arc<Ctl>) -> Result<Self> {
        let en = enumerator()?;
        let cb: IMMNotificationClient = Notifier(c.clone()).into();
        unsafe { en.RegisterEndpointNotificationCallback(&cb)? };
        Ok(Self { en, cb })
    }
}
impl Drop for Watcher {
    fn drop(&mut self) { unsafe { let _ = self.en.UnregisterEndpointNotificationCallback(&self.cb); } }
}

fn supervisor(s: &'static Shared, c: Arc<Ctl>) {
    let _com = Com::new();
    let null = null_output();
    let mut gen = s.config_gen.load(Acquire);
    let mut cfg = Config::load();
    let mut watch: Option<Watcher> = None;
    let mut snap: Option<Snapshot> = None;
    // Declarados antes de `audio`: ao sair, a thread de áudio termina primeiro.
    let mut app: Option<(String, AppCapture)> = None;
    let mut audio: Option<Audio> = None;
    let (mut mic, mut out, mut refr): (Option<String>, Option<String>, Option<String>) = (None, None, None);
    let (mut rm, mut ro, mut rr) = (Retry::new(), Retry::new(), Retry::new());
    let (mut mic_err, mut out_err): (Option<HRESULT>, bool) = (None, false);
    let (mut next_scan, mut next_slow, mut idle_since, mut last) = (Instant::now(), Instant::now(), Instant::now(), Instant::now());
    let mut blocked = false;
    let (mut listen, mut tries): (Option<Listen>, _) = (None, (0, Instant::now()));
    s.listen.store(0, Relaxed);
    let mut test = VoiceTest::new(s); // contadores que já existiam não disparam nada
    s.status.store(Status::Starting as u32, Relaxed);
    while !c.stop.load(Acquire) {
        let now = Instant::now();
        // Voltou de uma suspensão, ou os dispositivos mudaram: confere tudo já e de novo em 1 s (o
        // Windows avisa antes de terminar de montar o dispositivo).
        let changed = c.devices_changed.swap(false, AcqRel) || now - last > Duration::from_secs(5);
        last = now;
        if changed { next_scan = now; for r in [&mut rm, &mut ro, &mut rr] { r.now() } }
        let g = s.config_gen.load(Acquire);
        if g != gen { gen = g; cfg = Config::load(); rm.now(); }
        if now >= next_slow {
            next_slow = now + Duration::from_secs(2);
            blocked = privacy_blocked();
            let v = s.ui_alive.load(Relaxed);
            if v != 0 && !process_alive(v) { let _ = s.ui_alive.compare_exchange(v, 0, Relaxed, Relaxed); }
        }
        if now >= next_scan {
            if watch.is_none() { watch = Watcher::new(&c).ok() }
            match watch.as_ref().map(|w| scan(&w.en)) { Some(Ok(v)) => snap = Some(v), _ => { snap = None; watch = None } }
            // Os avisos do Windows cobrem quase tudo; a varredura periódica é só garantia.
            let whole = snap.as_ref().is_some_and(|v| v.cable.is_some() && !v.mics.is_empty());
            next_scan = now + Duration::from_secs(if changed { 1 } else if whole || mic.is_none() && !v_open(s) { 30 } else { 5 });
        }

        // Streams que a thread de áudio declarou mortos.
        if c.mic.dead.swap(false, AcqRel) { mic = None; rm.died(); next_scan = now }
        if c.out.dead.swap(false, AcqRel) { out = None; ro.died(); next_scan = now }
        if c.refr.dead.swap(false, AcqRel) { refr = None; rr.died(); next_scan = now }

        let empty = Snapshot::default();
        let v = snap.as_ref().unwrap_or(&empty);
        #[cfg(test)]
        let sink = tests::SINK.lock().unwrap().clone();
        #[cfg(not(test))]
        let sink: Option<String> = None;
        let cable = if null { Some("null") } else if sink.is_some() { sink.as_deref() } else { v.cable.as_ref().map(|c| c.render_id.as_str()) };
        let ui = v_open(s);
        // Sem microfone virtual e sem janela ninguém ouve nem vê: solta o microfone.
        let run = cable.is_some() || ui;
        #[cfg(test)]
        let run = run && !tests::UNPLUGGED.load(Relaxed);
        let chosen = v.mics.iter().find(|d| Some(&d.id) == cfg.mic_id.as_ref()).or_else(|| v.mics.iter().find(|d| d.is_default));
        let want_mic = chosen.filter(|_| run).map(|d| d.id.clone());
        s.other_mic.store((want_mic.is_some() && cfg.mic_id.is_some() && want_mic != cfg.mic_id) as u32, Relaxed);
        if want_mic.is_some() {
            idle_since = now;
            if audio.is_none() {
                c.quit_audio.store(false, Release);
                let cc = c.clone();
                audio = std::thread::Builder::new().name("nitido-audio".into()).spawn(move || audio_thread(s, cc)).ok().map(|t| Audio { ctl: c.clone(), th: Some(t) });
            }
        }
        let en = watch.as_ref().map(|w| &w.en);
        let mut posted = false;

        if want_mic != mic && (want_mic.is_none() || rm.due()) {
            let opened = match (&want_mic, en) { (Some(id), Some(en)) => Some(Mic::open(en, id)), _ => None };
            match opened {
                Some(Ok(m)) => { mic = Some(m.id.clone()); mic_err = None; rm.ok(); c.mic.post(Some(m)); posted = true }
                Some(Err(e)) => { mic_err = Some(e.code()); rm.refused(e.code()); if mic.take().is_some() { c.mic.post(None); posted = true } }
                None => { mic_err = None; mic = None; c.mic.post(None); posted = true }
            }
        }
        let want_out = cable.filter(|_| mic.is_some()).map(String::from);
        if want_out != out && (want_out.is_none() || ro.due()) {
            let opened = match (&want_out, en) { (Some(_), _) if null => Some(Out::null().map(Out::fast)), (Some(id), Some(en)) => Some(Out::open(en, id, true).map(Out::fast)), _ => None };
            match opened {
                Some(Ok(o)) => { out = Some(o.id.clone()); out_err = false; ro.ok(); c.out.post(Some(o)); posted = true }
                Some(Err(e)) => { out_err = true; ro.refused(e.code()); if out.take().is_some() { c.out.post(None); posted = true } }
                None => { out_err = false; out = None; c.out.post(None); posted = true }
            }
        }
        // Se o microfone virtual virou a saída padrão, o loopback traria a própria voz: fica sem referência.
        let own = v.cable.as_ref().map(|c| &c.render_id);
        let want_ref = v.default_render.clone().filter(|d| mic.is_some() && s.echo.load(Relaxed) != 0 && Some(d) != own);
        if want_ref != refr && (want_ref.is_none() || rr.due()) {
            let opened = match (&want_ref, en) { (Some(id), Some(en)) => Some(Reference::open(en, id)), _ => None };
            match opened {
                Some(Ok(r)) => { refr = Some(r.id.clone()); rr.ok(); c.refr.post(Some(r)); posted = true }
                Some(Err(e)) => { rr.refused(e.code()); if refr.take().is_some() { c.refr.post(None); posted = true } }
                None => { refr = None; c.refr.post(None); posted = true }
            }
        }
        let want_app = cfg.app_exe.clone().filter(|e| !e.is_empty() && mic.is_some() && s.app_on.load(Relaxed) != 0);
        if want_app.as_ref() != app.as_ref().map(|a| &a.0) {
            if app.is_some() { c.app.post(None); c.wake_audio.set(); }
            app = None; // Drop espera a captura parar
            s.app_state.store(0, Relaxed);
            setf(&s.app_level, 0.);
            if let Some(e) = want_app {
                let (mut tx, rx) = ring(16_384);
                c.app.post(Some(App { rx, fifo: DriftFifo::new(APP_FIFO) }));
                posted = true;
                let cap = AppCapture::start(&e, &s.app_state, Box::new(move |b| { tx.push(b); }));
                app = Some((e, cap));
            }
        }
        if posted { c.wake_audio.set() }

        if mic.is_none() {
            // Sem quadros, quem mostra que o motor está vivo é o supervisor.
            s.engine_beat.fetch_add(1, Relaxed);
            for a in [&s.mic_level, &s.out_level, &s.app_level, &s.load] { setf(a, 0.) }
            // Parado há um tempo: encerra a thread e devolve a memória do modelo.
            // Com sons tocando ela fica: é dona da ligação deles com a call, e o tocador só a entrega uma vez.
            if audio.is_some() && idle_since.elapsed() > Duration::from_secs(10) && !c.casting.load(Acquire) { audio = None }
        }
        let st = if snap.is_none() { Status::Error }
            else if cable.is_none() { Status::NoCable }
            else if blocked || mic_err == Some(E_ACCESSDENIED) { Status::MicBlocked }
            else if v.mics.is_empty() || mic_err == Some(AUDCLNT_E_DEVICE_INVALIDATED) { Status::NoMic }
            else if mic_err == Some(AUDCLNT_E_DEVICE_IN_USE) { Status::MicBusy }
            else if mic_err.is_some() || out_err || rm.shaky(mic.is_some()) || ro.shaky(out.is_some()) { Status::Error }
            else if mic.is_none() || out.is_none() { Status::Starting } // reconectando
            else if s.enabled.load(Relaxed) == 0 { Status::Bypass }
            else { Status::Running };
        s.status.store(st as u32, Relaxed);
        test.tick(s, &c, mic.is_some() && !blocked, playable(v).is_some(), null);
        // O teste gravado e o ao vivo não tocam um por cima do outro.
        if test.busy() { s.listen.store(0, Relaxed) }
        listen_tick(s, &c, &mut listen, &mut tries, mic.is_some() && !blocked, playable(v));
        // Destrói aqui o que a thread de áudio devolveu.
        if c.mic.sweep() | c.out.sweep() | c.refr.sweep() | c.app.sweep() | c.pads.sweep() | c.take.sweep() | c.ear.sweep() { c.wake_audio.set() }
        unsafe { WaitForSingleObject(c.notify.0, if test.busy() || listen.is_some() { TICK_TEST } else if ui { TICK_UI } else { TICK }) };
    }
    test.cancel(&c); // já começa o fade enquanto o resto fecha
    drop(listen);
    s.listen_state.store(0, Relaxed);
    drop(audio);
    drop(app);
    drop(test);
    s.test_state.store(0, Relaxed);
    setf(&s.test_progress, 0.);
    // Os streams que sobraram nas caixas precisam morrer com o COM ainda aberto nesta thread.
    c.mic.inbox.swap(None); c.out.inbox.swap(None); c.refr.inbox.swap(None); c.app.inbox.swap(None); c.pads.inbox.swap(None); c.take.inbox.swap(None); c.ear.inbox.swap(None); c.take_done.swap(None);
    c.mic.trash.swap(None); c.out.trash.swap(None); c.refr.trash.swap(None); c.app.trash.swap(None); c.pads.trash.swap(None); c.take.trash.swap(None); c.ear.trash.swap(None);
    drop(watch);
    for a in [&s.mic_level, &s.out_level, &s.app_level, &s.load] { setf(a, 0.) }
    s.app_state.store(0, Relaxed);
    s.status.store(Status::Starting as u32, Relaxed);
}
fn v_open(s: &Shared) -> bool { s.ui_alive.load(Relaxed) != 0 }

/// Motor de audio. `start` nao bloqueia; `Drop` para tudo e espera as threads.
pub struct Engine { ctl: Option<Arc<Ctl>>, th: Option<JoinHandle<()>>, sounds: mpsc::Sender<super::sounds::Cmd> }
impl Engine {
    /// Le Config::load() (mic_id, app_exe) e os atomicos de `Shared`; reage a config_gen e reconecta sozinho.
    /// Os atomicos (intensity etc.) sao de quem chama: `s.apply(&Config::load())` antes de iniciar.
    pub fn start(s: &'static Shared) -> Self {
        let ctl = Ctl::new().ok().map(Arc::new);
        let (sounds, rx) = mpsc::channel();
        if let Some(c) = ctl.clone() { let _ = std::thread::Builder::new().name("ruitano-sons".into()).stack_size(256 << 10).spawn(move || super::sounds::player(s, c, rx)); }
        let th = ctl.clone().and_then(|c| std::thread::Builder::new().name("nitido-motor".into()).spawn(move || supervisor(s, c)).ok());
        if th.is_none() { s.status.store(Status::Error as u32, Relaxed) }
        Self { ctl, th, sounds }
    }
    /// Sons do usuário. Não bloqueia.
    pub fn sound(&self, c: super::sounds::Cmd) { let _ = self.sounds.send(c); }
}
impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(c) = &self.ctl { c.stop.store(true, Release); c.notify.set(); }
        if let Some(t) = self.th.take() {
            // Um driver travado pode prender uma chamada do WASAPI para sempre. A bandeja mata o processo
            // em 5 s; antes disso abandona a thread (ela só usa o `Arc` e a memória estática).
            use std::os::windows::io::AsRawHandle;
            if unsafe { WaitForSingleObject(HANDLE(t.as_raw_handle()), 3000) } == WAIT_OBJECT_0 { let _ = t.join(); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use windows::Win32::System::Diagnostics::ToolHelp::*;

    /// Medidas por quadro dos testes com o microfone real.
    pub struct Stats { ms: Mutex<Vec<(f32, Instant)>>, q: Mutex<Vec<(usize, i64)>> }
    pub static STATS: Stats = Stats { ms: Mutex::new(Vec::new()), q: Mutex::new(Vec::new()) };
    impl Stats {
        /// Fila antes do `pull` e idade (captura → saída, sem os atrasos fixos do DSP) da amostra que sai.
        pub fn pull(&self, level: usize, age: i64) { self.q.lock().unwrap().push((level, age)) }
        pub fn frame(&self, ms: f32) { self.ms.lock().unwrap().push((ms, Instant::now())) }
    }
    static ONE: Mutex<()> = Mutex::new(());
    /// Saída real no lugar do microfone virtual, sempre muda (só zeros), e o que restava no buffer dela a cada volta.
    pub static SINK: Mutex<Option<String>> = Mutex::new(None);
    pub static PADS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    fn other_output() -> String {
        let _c = Com::new();
        let en = enumerator().unwrap();
        let d = scan(&en).unwrap().default_render.unwrap();
        unsafe {
            let c = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).unwrap();
            (0..c.GetCount().unwrap()).map(|i| c.Item(i).unwrap().GetId().unwrap().to_string().unwrap()).find(|i| *i != d).expect("só há a saída padrão")
        }
    }
    /// CPU do processo com resolução de ciclos (GetProcessTimes anda de 15,6 em 15,6 ms).
    struct Cycles(u64, u64);
    impl Cycles {
        fn now() -> Self {
            windows_core::link!("kernel32.dll" "system" fn QueryProcessCycleTime(h: HANDLE, c: *mut u64) -> i32);
            let mut c = 0;
            unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut c); Self(c, std::arch::x86_64::_rdtsc()) }
        }
        /// % de um núcleo desde `self`.
        fn pct(&self) -> f64 { let n = Self::now(); (n.0 - self.0) as f64 / (n.1 - self.1) as f64 * 100. }
    }
    /// Todos os núcleos ocupados, como com um jogo pesado, e a saída real (muda). Curto: atrapalha o resto do PC.
    #[test]
    #[ignore = "ocupa todos os núcleos por 24 s"]
    fn hw_cpu_cheia() {
        let _g = ONE.lock();
        let s = setup(false, true, true);
        *SINK.lock().unwrap() = Some(other_output());
        let e = Engine::start(s);
        wait(s, Status::Running);
        std::thread::sleep(Duration::from_secs(3));
        let stop = Arc::new(AtomicBool::new(false));
        for (name, prio) in [("sem carga", None), ("carga normal", Some(THREAD_PRIORITY_NORMAL)), ("carga alta", Some(THREAD_PRIORITY_HIGHEST))] {
            stop.store(false, Relaxed);
            let th: Vec<_> = (0..if prio.is_some() { std::thread::available_parallelism().unwrap().get() * 2 } else { 0 }).map(|_| { let stop = stop.clone(); std::thread::spawn(move || {
                unsafe { let _ = SetThreadPriority(GetCurrentThread(), prio.unwrap()); }
                let mut v = vec![1u64; 1 << 18];
                let mut i = 0usize;
                while !stop.load(Relaxed) { for _ in 0..4096 { i = (i * 5 + 1) & (v.len() - 1); v[i] = v[i].wrapping_mul(31) + 1 } }
                std::hint::black_box(v);
            }) }).collect();
            std::thread::sleep(Duration::from_millis(300));
            s.glitches.store(0, Relaxed);
            STATS.ms.lock().unwrap().clear(); STATS.q.lock().unwrap().clear(); PADS.lock().unwrap().clear();
            std::thread::sleep(Duration::from_secs(12));
            report(name, s);
            let mut p = std::mem::take(&mut *PADS.lock().unwrap());
            println!("   buffer da saída: {} voltas, vazio em {}, menos de 480 em {}", p.len(), p.iter().filter(|v| **v == 0).count(), p.iter().filter(|v| **v < 480).count());
            p.sort();
            println!("   mín {} p1 {} p50 {}", p[0], p[p.len() / 100], p[p.len() / 2]);
            assert!(s.glitches.load(Relaxed) == 0);
            stop.store(true, Relaxed);
            for t in th { t.join().unwrap() }
        }
        drop(e);
        *SINK.lock().unwrap() = None;
    }

    /// Atraso e faltas na saída real (muda), abrindo de novo a cada vez para cair em posições diferentes dos relógios.
    #[test]
    #[ignore = "usa o microfone real e uma saída real, muda"]
    fn hw_atraso() {
        let _g = ONE.lock();
        let longo = std::env::var("NITIDO_SECS").ok().and_then(|v| v.parse().ok());
        *SINK.lock().unwrap() = Some(other_output());
        for k in 0..if longo.is_some() { 1 } else { 5 } {
            let s = setup(false, true, false);
            let e = Engine::start(s);
            wait(s, Status::Running);
            std::thread::sleep(Duration::from_secs(1));
            s.glitches.store(0, Relaxed);
            STATS.ms.lock().unwrap().clear(); STATS.q.lock().unwrap().clear(); PADS.lock().unwrap().clear();
            std::thread::sleep(Duration::from_secs(longo.unwrap_or(4)));
            report(&format!("abertura {k}"), s);
            let p = std::mem::take(&mut *PADS.lock().unwrap());
            println!("   ainda no buffer quando a saída pede: {:.1} ms", p.iter().sum::<u32>() as f32 / p.len() as f32 / 48.);
            drop(e);
        }
        *SINK.lock().unwrap() = None;
    }

    #[test]
    fn caixa_nao_destroi_na_thread_de_audio() {
        let p: Port<Arc<()>> = Port::new();
        let v: Vec<Arc<()>> = (0..3).map(|_| Arc::new(())).collect();
        let mut cur = None;
        for a in &v[..2] { p.post(Some(a.clone())); }
        assert!(p.poll(&mut cur) && Arc::ptr_eq(cur.as_ref().unwrap(), &v[1]) && Arc::strong_count(&v[0]) == 1);
        p.post(Some(v[2].clone()));
        assert!(!p.poll(&mut cur)); // a caixa de volta ainda está cheia
        assert!(p.sweep() && p.poll(&mut cur) && Arc::ptr_eq(cur.as_ref().unwrap(), &v[2]));
        assert!(Arc::strong_count(&v[1]) == 2 && !p.sweep() && Arc::strong_count(&v[1]) == 1);
    }
    fn sine(i: i64) -> f32 { (i as f32 * 0.05).sin() }
    #[test]
    fn referencia_alinhada_com_buracos_e_deriva() {
        let mut t = Timeline::new();
        let mut o = [0f32; HOP];
        let base = 1_000_000i64;
        t.read(base - 480, &mut o);
        // Cada amostra vale o próprio instante: a diferença lida é o desalinhamento em amostras. Loopback
        // 100 ppm mais rápido, carimbo oscilando ±20 amostras e 1 s sem pacotes no meio.
        let mut worst = 0f32;
        for k in 0..6000i64 {
            let at = base + k * 480;
            let mute = (2000..2100).contains(&k);
            if !mute {
                let real = at - k * 480 / 10_000 + if k > 2000 { 96 } else { 0 };
                let d: Vec<f32> = (0..480).map(|i| (real + i - base + 1) as f32).collect();
                t.write(real + (k * 7 % 41) - 20, &d, false);
            }
            t.read(at, &mut o);
            for (i, v) in o.iter().enumerate() {
                if (2002..2099).contains(&k) { assert!(*v == 0., "silêncio k={k}") }
                if k > 10 && !(1999..2110).contains(&k) && *v != 0. { worst = worst.max((v - (at + i as i64 - base + 1 - t.offset) as f32).abs()) }
            }
        }
        println!("pior desalinhamento {worst} amostras, offset {}", t.offset);
        assert!(worst < 70. && t.offset < 500);
    }
    #[test]
    fn referencia_atrasada_ajusta_uma_vez() {
        let mut t = Timeline::new();
        let mut o = [0f32; HOP];
        let mut zeros = 0;
        for k in 0..500i64 {
            t.read(k * 480, &mut o);
            if k > 5 && o.iter().any(|v| *v == 0.) { zeros += 1 }
            t.write(k * 480, &[0.5; 480], false); // chega sempre depois da leitura
        }
        assert_eq!(zeros, 0);
        assert!((480..=1100).contains(&t.offset), "{}", t.offset);
    }
    #[test]
    fn canais() {
        // Microfone só no canal 1 de uma interface estéreo: nível cheio depois de assentar.
        let mut d = Downmix::new(2);
        let mut out = [0f32; 480];
        for k in 0..200 { let s: Vec<f32> = (0..960).map(|i| if i % 2 == 0 { sine(k * 480 + i / 2) * 0.1 } else { 0. }).collect(); d.run(&s, &mut out) }
        assert!((rms(&out) - 0.0707).abs() < 0.004, "{}", rms(&out));
        let mut d = Downmix::new(2);
        for _ in 0..200 { d.run(&[0.2; 960], &mut out) }
        assert!((out[479] - 0.2).abs() < 1e-3);
    }
    /// Sinal sintético no lugar do microfone, e cópias do que vai para a call e do que o teste toca.
    pub static PLAYED: Mutex<Vec<f32>> = Mutex::new(Vec::new());
    static SYNTH: Mutex<Option<(i64, Vec<f32>)>> = Mutex::new(None);
    fn noise(i: i64) -> f32 { let mut x = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15); x = (x ^ x >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9); x ^= x >> 27; (x >> 40) as f32 / (1u64 << 24) as f32 - 0.5 }
    fn synth(i: i64) -> f32 {
        // Vogal em sílabas + chiado: o filtro mexe de verdade.
        let x = i as f64 / 48_000. * std::f64::consts::TAU;
        let v: f64 = (1..12).map(|h| (x * 140. * h as f64).sin() / h as f64).sum();
        v as f32 * 0.08 * (x * 2.5).sin().max(0.) as f32 + noise(i) * 0.02
    }
    pub fn inject(f: &mut [f32; HOP]) { if let Some((n, _)) = &mut *SYNTH.lock().unwrap() { for v in f { *v = synth(*n); *n += 1 } } }
    pub fn live(f: &[f32; HOP]) { if let Some((_, v)) = &mut *SYNTH.lock().unwrap() { v.extend_from_slice(f) } }
    static MIXED: Mutex<Vec<f32>> = Mutex::new(Vec::new());
    pub fn mixed(f: &[f32; HOP]) { if SYNTH.lock().unwrap().is_some() { MIXED.lock().unwrap().extend_from_slice(f) } }
    fn lag(a: &[f32], b: &[f32], max: i64) -> i64 {
        let m = max as usize;
        (-max..=max).map(|l| (l, (m..a.len() - m).map(|i| a[i] * b[(i as i64 + l) as usize]).sum::<f32>())).max_by(|x, y| x.1.total_cmp(&y.1)).unwrap().0
    }

    /// Loopback simulado: carimbos oscilando, relógio da saída 100 ppm adiantado, eco físico conhecido.
    #[test]
    fn eco_simulado_atraso_e_cancelamento() {
        // (eco físico em amostras, quanto a referência chega depois de ser precisa)
        for (phys, delivery) in [(0i64, 0usize), (144, 0), (1920, 0), (144, 1)] {
            let (mut e, mut r) = (Echo::new(), EchoRef::new());
            let sound = |i: i64| noise(i / 3) * 0.3 * (0.6 + 0.4 * (i as f32 * 2e-4).sin()); // chiado com graves
            let drift = |i: i64| i + i / 10_000; // que amostra da saída soa no instante i do microfone
            let (mut x, mut y, mut mic_e, mut out_e, mut slips) = (vec![], vec![], 0f64, 0f64, 0);
            for k in 0..3000i64 {
                let at = 1_000_000 + k * 480;
                let packet = |r: &mut EchoRef, k: i64| {
                    // Pacote de 480 amostras da saída, carimbado com o instante (em relógio do mic) em que soa.
                    let t = 1_000_000 + k * 480 - k * 480 / 10_000;
                    let d: Vec<f32> = (0..480).map(|i| sound(k * 480 + i)).collect();
                    r.tl.write(t + (k * 7 % 21) - 10, &d, false);
                };
                if delivery == 0 { packet(&mut r, k + 1) }
                let mut f: [f32; HOP] = std::array::from_fn(|i| 0.5 * sound(drift(k * 480 + i as i64 - phys)));
                let m = rms(&f) as f64;
                let late = e.process(&mut f, at, Some(&mut r), true);
                if delivery == 1 { packet(&mut r, k) }
                if k > 2000 { mic_e += m * m; out_e += (rms(&f) as f64).powi(2); }
                if (2000..2040).contains(&k) { x.extend(e.fed.1); y.extend(e.fed.0); slips = late }
            }
            let l = lag(&x, &y, 2700);
            let erle = 10. * (mic_e / out_e.max(1e-15)).log10();
            println!("eco físico {phys}, entrega {}: AEC vê {l} amostras ({:.1} ms), voz atrasa {slips}, redução {erle:.1} dB", if delivery == 0 { "adiantada" } else { "atrasada" }, l as f32 / 48.);
            assert!((240..19_200).contains(&l) && (l - phys - 480).abs() < 80, "fora do contrato do AEC");
            assert!(erle > 10.);
        }
    }
    /// O microfone perde amostras, ou a referência atrasa uma vez, no meio de uma call: quanto eco volta.
    #[test]
    fn eco_depois_de_uma_falha() {
        for (name, lost, hold, lie) in [("nada", 0i64, 0i64, 0i64), ("microfone perde 10 ms", 480, 0, 0), ("perde 30 ms", 1440, 0, 0), ("perde 100 ms", 4800, 0, 0), ("referência atrasa 30 ms uma vez", 0, 3, 0), ("um carimbo errado em 20 ms", 0, 0, 960)] {
            let (mut e, mut r) = (Echo::new(), EchoRef::new());
            let sound = |i: i64| noise(i / 3) * 0.3 * (0.6 + 0.4 * (i as f32 * 2e-4).sin());
            let (mut win, mut late, mut allocs) = ([[1e-15f64; 2]; 5], 0, 0);
            let mut sent = 2084i64; // 1.000.320
            for k in 0..3000i64 {
                let at = 1_000_000 + k * 480 + if k >= 1500 { lost } else { 0 };
                // Pacotes da saída até 10 ms à frente do microfone, fora o atraso único.
                while sent * 480 <= at + if (1500..1500 + hold).contains(&k) { -480 * (k - 1499) } else { 480 } {
                    let d: Vec<f32> = (0..480).map(|i| sound(sent * 480 + i)).collect();
                    r.tl.write(sent * 480 + (sent * 7 % 21) - 10, &d, false);
                    sent += 1;
                }
                let mut f: [f32; HOP] = std::array::from_fn(|i| 0.5 * sound(at + i as i64 - 144));
                let m = rms(&f) as f64;
                allocs += crate::dsp::mix::aloc::conta(|| late = e.process(&mut f, at + if k == 1500 { lie } else { 0 }, Some(&mut r), true));
                let w = match k { 1000..1500 => 0, 1503..1550 => 1, 1550..1600 => 2, 1600..1800 => 3, 1800..2300 => 4, _ => continue };
                win[w][0] += m * m; win[w][1] += (rms(&f) as f64).powi(2);
            }
            let db = win.map(|w| 10. * (w[0] / w[1]).log10());
            println!("{name}: redução antes {:.1} | 0-0,5 s {:.1} | 0,5-1 s {:.1} | 1-3 s {:.1} | 3-8 s {:.1} dB; voz atrasa {late}; {allocs} alocações", db[0], db[1], db[2], db[3], db[4]);
            assert!(db[3] > 30. && db[4] > 30. && allocs < 10 && (lie == 0 || db[1] > 30.));
        }
    }
    /// Ligar, desligar, perder e trocar a referência: a voz só muda de atraso, sem estalo nem buraco.
    #[test]
    fn eco_liga_troca_e_desliga_sem_estalo() {
        let mut e = Echo::new();
        let mut r = EchoRef::new();
        let tone = |i: i64| (i as f64 * 0.02).sin() as f32 * 0.2;
        let (mut prev, mut worst, mut low) = (0f32, 0f32, 1f32);
        for k in 0..400i64 {
            if k == 150 { r = EchoRef::new(); e.fresh = 2 }
            let mut f: [f32; HOP] = std::array::from_fn(|i| tone(k * 480 + i as i64));
            let late = e.process(&mut f, k * 480, if (200..210).contains(&k) { None } else { Some(&mut r) }, (50..300).contains(&k));
            assert_eq!(late, if (52..200).contains(&k) || (212..300).contains(&k) { MIC_LEAD + aec::LATENCY } else { 0 }, "k={k}");
            if k > 0 { for v in f { worst = worst.max((v - prev).abs()); prev = v } } else { prev = f[479] }
            if (100..190).contains(&k) { low = low.min(rms(&f)) }
        }
        println!("maior degrau {worst:.4} (tom puro 0,0040); menor nível na troca {low:.3} (tom 0,141)");
        assert!(worst < 0.006 && low > 0.12);
    }
    #[test]
    fn gravacao_alinhada_e_sem_afetar_a_call() {
        // Filtro desligado: a call recebe a entrada atrasada, amostra por amostra, antes, durante e depois.
        for (late, intensity) in [(0usize, 0f32), (815, 0.), (815, 0.7)] {
            let (mut v, mut d) = (Voice::new(), Delay::new());
            let mut t: Option<Take> = None;
            let mut done = None;
            for k in 0..1100i64 {
                let mic: [f32; HOP] = std::array::from_fn(|i| synth(k * 480 + i as i64));
                d.push(&mic);
                let mut f = d.read(late);
                if k == 250 { t = Some(Take::new()) }
                let mut full = false;
                let n = crate::dsp::mix::aloc::conta(|| full = v.process(&mut f, &mic, late, false, intensity, t.as_mut()));
                if k == 800 || k == 100 { println!("   alocações no quadro {k}: {n}") }
                if full { done = t.take().map(|t| (t, k)) }
                for i in 0..HOP {
                    let at = k * 480 + i as i64 - 1440 - late as i64;
                    if at > 0 { assert!((f[i] - synth(at)).abs() < 1e-5, "call mudou: k={k} i={i} {} {}", f[i], synth(at)) }
                }
            }
            let (t, k) = done.expect("não encheu");
            assert_eq!(t.n, TEST_SECS * 48_000);
            let base = (k + 1) * 480 - t.n as i64 - (1440 + late) as i64;
            for i in 0..t.n { assert!((t.raw[i] - synth(base + i as i64)).abs() < 1e-5) }
            let dif = rms(&t.raw.iter().zip(&t.filt).map(|(a, b)| a - b).collect::<Vec<_>>());
            let l = lag(&t.raw[..100_000], &t.filt[..100_000], 40);
            println!("atraso do eco {late}, intensidade {intensity}: diferença {dif:.5}, desalinhamento {l}");
            assert_eq!(l, 0);
            assert_eq!(dif < 1e-5, intensity == 0.);
        }
    }
    #[test]
    fn roteiro_com_fades_pausa_e_parada() {
        let take = || { let mut t = Take::new(); while !t.push(&[0.5; HOP], &[0.25; HOP]) {} Box::new(t) };
        let mut s = Script { take: take(), k: 0, halt: false, over: false, again: false, finish: None };
        let (mut y, mut b) = (vec![], [0f32; HOP]);
        while !s.over { s.next(&mut b, false); y.extend(b.map(|v| v / PLAY_GAIN)) }
        assert_eq!(y.len(), (1200 + PAUSE as usize) * HOP);
        assert!((y[HOP * 300] - 0.5).abs() < 1e-6 && (y[HOP * 900] - 0.25).abs() < 1e-6 && y[HOP * 620] == 0.);
        assert!(y.windows(2).all(|w| (w[1] - w[0]).abs() < 0.0015) && y[y.len() - 1].abs() < 1e-6);
        let mut s = Script { take: take(), k: 100, halt: false, over: false, again: false, finish: None };
        s.next(&mut b, true);
        assert!(b[HOP - 1].abs() < 1e-9 && b[0] > 0.);
        s.next(&mut b, true);
        assert!(s.over && b.iter().all(|v| *v == 0.));
    }
    /// Comparar timbres: só o filtrado, repetindo, e a troca vale no meio da gravação que já está tocando.
    #[test]
    fn comparar_repete_e_troca_ao_vivo() {
        let s: &'static Shared = Box::leak(Box::new(unsafe { std::mem::zeroed() }));
        let mut t = Take::new();
        let mut k = 0;
        while !t.push(&[0.5; HOP], &std::array::from_fn(|i| synth(k * 480 + i as i64) * 0.5)) { k += 1 }
        let mut p = Script::new(Box::new(t), true, s);
        let volta = |p: &mut Script| { let mut y = vec![]; let mut b = [0f32; HOP]; for _ in 0..600 + PAUSE { p.next(&mut b, false); y.extend(b.map(|v| v / PLAY_GAIN)) } y };
        let (a, b) = (volta(&mut p), volta(&mut p));
        assert!(a.iter().all(|v| v.abs() < 0.45) && !p.over, "o original não entra");
        let dif = |a: &[f32], b: &[f32]| rms(&a.iter().zip(b).map(|(x, y)| x - y).collect::<Vec<_>>()[48_000..240_000]) / rms(&a[48_000..240_000]);
        assert!(dif(&a, &b) < 0.01, "volta igual: {}", dif(&a, &b));
        s.tone.store(3, Relaxed);
        for (a, v) in s.tone_eq.iter().zip(crate::dsp::timbre::PRESETS[3].eq) { setf(a, v) }
        let c = volta(&mut p);
        println!("diferença entre voltas {:.4}, com Locutor {:.3}", dif(&a, &b), dif(&a, &c));
        assert!(dif(&a, &c) > 0.1);
        let mut f = [0f32; HOP];
        for _ in 0..100 { p.next(&mut f, false) }
        p.next(&mut f, true); p.next(&mut f, true);
        assert!(p.over && f.iter().all(|v| *v == 0.), "parar vale na hora");
    }
    #[test]
    fn maquina_de_estados_sem_dispositivo() {
        use super::super::devices::Cable;
        let c = Some(Cable { render_id: "v".into(), mic_id: String::new(), mic_name: String::new() });
        let v = |d: Option<&str>| Snapshot { mics: vec![], cable: c.clone(), default_render: d.map(String::from) };
        assert!(playable(&v(Some("v"))).is_none() && playable(&v(None)).is_none() && playable(&v(Some("x"))).is_some());
        let _g = ONE.lock();
        let s = setup(true, true, false);
        let ctl = Ctl::new().unwrap();
        let mut t = VoiceTest::new(s);
        let st = || s.test_state.load(Relaxed);
        let go = || s.test_start.fetch_add(1, Relaxed);
        t.tick(s, &ctl, true, false, false);
        assert_eq!(st(), 0);
        // Saída padrão = microfone virtual: 4 sem gravar, passando por 1 a cada tentativa; parar volta a 0.
        for _ in 0..2 {
            go(); t.tick(s, &ctl, true, false, false);
            assert_eq!(st(), 1);
            std::thread::sleep(Duration::from_millis(260));
            t.tick(s, &ctl, true, false, false);
            assert_eq!(st(), 4);
        }
        assert!(ctl.take.inbox.0.load(Relaxed).is_null());
        s.test_stop.fetch_add(1, Relaxed); t.tick(s, &ctl, true, false, false);
        assert_eq!(st(), 0);
        // Microfone some no meio; quit; janela fechada.
        for i in 0..3 {
            go(); t.tick(s, &ctl, true, true, false);
            assert!(matches!(t.phase, Phase::Recording(_)));
            match i { 1 => s.quit.store(1, Relaxed), 2 => s.ui_alive.store(0, Relaxed), _ => {} }
            t.tick(s, &ctl, i != 0, true, false);
            assert!(matches!(t.phase, Phase::Idle));
            s.quit.store(0, Relaxed); s.ui_alive.store(std::process::id() + 1, Relaxed);
        }
        // Sem microfone: espera 1 s e desiste.
        go(); t.tick(s, &ctl, false, true, false);
        assert!(matches!(t.phase, Phase::Arming(_)));
        t.phase = Phase::Arming(Instant::now() - Duration::from_secs(3));
        t.tick(s, &ctl, false, true, false);
        assert!(matches!(t.phase, Phase::Idle) && st() == 0);
    }
    fn until(s: &Shared, want: u32, secs: u64) -> Duration {
        let t = Instant::now();
        while s.test_state.load(Relaxed) != want { assert!(t.elapsed() < Duration::from_secs(secs), "test_state {} e não {want}", s.test_state.load(Relaxed)); std::thread::sleep(Duration::from_millis(2)); }
        t.elapsed()
    }
    /// Ciclo inteiro no motor de verdade. Com `null`, a call e o teste vão para saídas nulas; sem, o
    /// teste toca na saída padrão real a -60 dB e o motor fica em NoCable.
    #[test]
    #[ignore = "usa o microfone real"]
    fn hw_testar_voz() {
        let _g = ONE.lock();
        let ms = |n| std::thread::sleep(Duration::from_millis(n));
        let bump = |a: &AtomicU32| { a.fetch_add(1, Relaxed); };
        for null in [true, false] {
            // Eco só na segunda volta: com algo tocando no PC, o AEC muda a voz de propósito.
            let s = setup(null, true, !null);
            s.enabled.store(0, Relaxed);
            bump(&s.test_start); // contador antigo: não pode disparar
            PLAYED.lock().unwrap().clear();
            *SYNTH.lock().unwrap() = Some((0, vec![]));
            let e = Engine::start(s);
            wait(s, if null { Status::Bypass } else { Status::NoCable });
            ms(1500);
            assert_eq!(s.test_state.load(Relaxed), 0);
            s.glitches.store(0, Relaxed);
            bump(&s.test_start);
            let (a, b, c, d) = (until(s, 1, 2), until(s, 2, 8), until(s, 3, 8), until(s, 0, 8));
            println!("null={null}: preparo {a:?}, gravação {b:?}, original {c:?}, filtrado {d:?}");
            let y = std::mem::take(&mut *PLAYED.lock().unwrap());
            let peak = y.iter().fold(0f32, |a, v| a.max(v.abs()));
            let (r0, f0) = (rms(&y[HOP * 10..HOP * 590]), rms(&y[HOP * 650..HOP * 1230]));
            println!("   tocado {} quadros, pico {peak:.6}, rms original {r0:.6} filtrado {f0:.6}", y.len() / HOP);
            assert!(peak <= 0.001 && r0 > 0. && f0 < r0);
            // Recomeçar no meio, parar gravando, parar tocando.
            bump(&s.test_start); until(s, 1, 2); ms(200);
            bump(&s.test_start); until(s, 0, 1); until(s, 1, 2);
            bump(&s.test_stop); println!("   parar gravando: {:?}", until(s, 0, 1));
            bump(&s.test_start); until(s, 2, 9); ms(500);
            PLAYED.lock().unwrap().clear();
            bump(&s.test_stop); println!("   parar tocando: {:?}", until(s, 0, 1));
            ms(200);
            let y = PLAYED.lock().unwrap().clone();
            println!("   depois da parada: {} quadros", y.len() / HOP);
            assert!(y.len() < HOP * 12 && y.last().is_none_or(|v| *v == 0.));
            if null {
                // A call, com o filtro desligado, recebeu sempre só a entrada atrasada.
                let live = SYNTH.lock().unwrap().as_ref().unwrap().1.clone();
                let late = denoise::LATENCY;
                let worst = live.iter().enumerate().skip(48_000).map(|(i, v)| (v - synth((i - late) as i64)).abs()).fold(0., f32::max);
                println!("   call: {} amostras, maior diferença da entrada {worst:.6} (atraso {late}); glitches {}", live.len(), s.glitches.load(Relaxed));
                assert!(s.glitches.load(Relaxed) == 0 && worst < 1e-5);
            }
            bump(&s.test_start); until(s, 1, 2);
            s.ui_alive.store(0, Relaxed); until(s, 0, 1);
            s.ui_alive.store(std::process::id() + 1, Relaxed);
            ms(1000);
            let mut base = (0, 0);
            for i in 0..15 {
                bump(&s.test_start); until(s, 1, 3);
                if i % 5 == 4 { until(s, 2, 8); ms(200) }
                bump(&s.test_stop); until(s, 0, 1);
                ms(300);
                if i == 4 { base = count() }
            }
            println!("   handles/threads {base:?} -> {:?}", count());
            assert!(count().0 <= base.0 + 10 && count().1 <= base.1 + 1);
            report("   durante os testes", s);
            bump(&s.test_start); until(s, 2, 9);
            let t = Instant::now();
            drop(e);
            println!("   motor fechado tocando: {:?}, estado {}", t.elapsed(), s.test_state.load(Relaxed));
            assert!(t.elapsed() < Duration::from_millis(500) && s.test_state.load(Relaxed) == 0);
            *SYNTH.lock().unwrap() = None;
        }
    }

    /// Comparar timbres no motor inteiro, sempre com saídas nulas: nada vai para o cabo nem para o alto-falante.
    #[test]
    #[ignore = "abre o microfone real"]
    fn hw_comparar_timbres() {
        let _g = ONE.lock();
        let ms = |n| std::thread::sleep(Duration::from_millis(n));
        let tone = |s: &Shared, i: usize| { s.tone.store(i as u32, Relaxed); for (a, v) in s.tone_eq.iter().zip(crate::dsp::timbre::PRESETS[i].eq) { setf(a, v) } };
        let s = setup(true, true, false);
        *SYNTH.lock().unwrap() = Some((0, vec![]));
        let e = Engine::start(s);
        wait(s, Status::Running);
        s.enabled.store(0, Relaxed);
        ms(1500);
        s.glitches.store(0, Relaxed);
        s.test_loop.store(1, Relaxed);
        s.test_start.fetch_add(1, Relaxed);
        until(s, 1, 2);
        PLAYED.lock().unwrap().clear();
        until(s, 3, 9); // direto da gravação: o original não toca
        // Passa de uma volta inteira, trocando a cada segundo.
        for k in 0..9 { tone(s, k % 5); ms(1000); assert_eq!(s.test_state.load(Relaxed), 3, "repete sem parar"); }
        s.test_stop.fetch_add(1, Relaxed);
        println!("parar: {:?}", until(s, 0, 1));
        let y = std::mem::take(&mut *PLAYED.lock().unwrap());
        let step = y.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max) / PLAY_GAIN;
        println!("tocou {:.1} s, maior degrau {step:.3}, glitches {}", y.len() as f32 / 48_000., s.glitches.load(Relaxed));
        assert!(y.len() > 48_000 * 8 && s.glitches.load(Relaxed) == 0);
        report("timbres", s);
        drop(e);
        *SYNTH.lock().unwrap() = None;
    }

    /// Ouvir ao vivo no motor inteiro, com saídas nulas: liga, toca a voz com efeito, desliga, e a call não engasga.
    #[test]
    #[ignore = "abre o microfone real"]
    fn hw_ouvir_ao_vivo() {
        let _g = ONE.lock();
        let ms = |n| std::thread::sleep(Duration::from_millis(n));
        let s = setup(true, true, false);
        s.enabled.store(0, Relaxed);
        *SYNTH.lock().unwrap() = Some((0, vec![]));
        let e = Engine::start(s);
        wait(s, Status::Bypass);
        ms(1500);
        s.glitches.store(0, Relaxed);
        let on = |want: u32| { let t = Instant::now(); while s.listen_state.load(Relaxed) != want { assert!(t.elapsed() < Duration::from_secs(2)); ms(2) } t.elapsed() };
        for volta in 0..3 {
            PLAYED.lock().unwrap().clear();
            s.effect.store([0, 12, 13][volta], Relaxed);
            s.listen.store(1, Relaxed);
            let a = on(1);
            ms(2500);
            s.listen.store(0, Relaxed);
            let b = on(0);
            ms(150);
            let y = std::mem::take(&mut *PLAYED.lock().unwrap());
            let step = y.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max) / PLAY_GAIN;
            println!("ligou em {a:?}, desligou em {b:?}, {:.1} s, rms {:.3}, degrau {step:.3}", y.len() as f32 / 48_000., rms(&y[48_000..]) / PLAY_GAIN);
            assert!(y.len() > 100_000 && rms(&y[48_000..96_000]) > 0. && step < 0.3 && y[y.len() - 1].abs() < 1e-6);
        }
        s.listen.store(1, Relaxed); on(1);
        s.ui_alive.store(0, Relaxed); on(0);
        assert_eq!(s.listen.load(Relaxed), 0, "fechar a janela desliga");
        report("ao vivo", s);
        assert_eq!(s.glitches.load(Relaxed), 0);
        drop(e);
        *SYNTH.lock().unwrap() = None;
    }

    fn count() -> (u32, usize) {
        unsafe {
            let mut h = 0;
            GetProcessHandleCount(GetCurrentProcess(), &mut h).unwrap();
            let s = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).unwrap();
            let mut e = THREADENTRY32 { dwSize: std::mem::size_of::<THREADENTRY32>() as u32, ..Default::default() };
            let (me, mut n, mut ok) = (std::process::id(), 0, Thread32First(s, &mut e).is_ok());
            while ok { n += (e.th32OwnerProcessID == me) as usize; ok = Thread32Next(s, &mut e).is_ok() }
            let _ = CloseHandle(s);
            (h, n)
        }
    }
    #[test]
    fn apertar_para_falar() {
        let mut h = Hold::default();
        assert!(h.step(false, false), "desligado: sempre aberto");
        assert!(!h.step(true, false) && h.step(true, true));
        let tail = (0..100).take_while(|_| h.step(true, false)).count();
        assert_eq!(tail, 24, "0,25 s depois de soltar");
        assert!(!h.step(true, false) && h.step(false, false));
        assert!(!key_down(crate::shared::NO_KEY) && !key_down(0xFF));
        let s: Box<Shared> = Box::new(unsafe { std::mem::zeroed() });
        s.push_talk.store(1, Relaxed);
        assert_eq!(s.talk(), None, "sem tecla o microfone nao pode ficar preso fechado");
        s.talk_key.store(0x56, Relaxed);
        assert_eq!(s.talk(), Some(0x56));
        let mut f = [0.5f32; HOP];
        assert!(!clipped(&f));
        f[10..14].fill(-1.);
        assert!(clipped(&f));
    }
    /// Finge que o microfone foi desligado da tomada.
    pub static UNPLUGGED: AtomicBool = AtomicBool::new(false);
    fn setup(null: bool, ui: bool, echo: bool) -> &'static Shared {
        if null { std::env::set_var("NITIDO_OUT", "null") } else { std::env::remove_var("NITIDO_OUT") }
        let s = crate::shared::open();
        s.apply(&Config { echo_cancel: echo, ..Default::default() });
        s.ui_alive.store(if ui { std::process::id() + 1 } else { 0 }, Relaxed);
        s.glitches.store(0, Relaxed);
        STATS.ms.lock().unwrap().clear(); STATS.q.lock().unwrap().clear();
        s
    }
    fn secs() -> u64 { std::env::var("NITIDO_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(30) }
    fn status(s: &Shared) -> Status { Status::from_u32(s.status.load(Relaxed)) }
    fn wait(s: &Shared, want: Status) { for _ in 0..200 { if status(s) == want { return } std::thread::sleep(Duration::from_millis(50)) } panic!("status {:?}, esperava {want:?}", status(s)) }
    fn report(name: &str, s: &Shared) {
        let v = std::mem::take(&mut *STATS.ms.lock().unwrap());
        let mut ms: Vec<f32> = v.iter().map(|x| x.0).collect();
        let mut gap: Vec<f32> = v.windows(2).map(|w| (w[1].1 - w[0].1).as_secs_f32() * 1000.).collect();
        if gap.is_empty() { println!("{name}: nenhum quadro"); return }
        ms.sort_by(f32::total_cmp); gap.sort_by(f32::total_cmp);
        let q = |v: &[f32], p: f32| v[((v.len() - 1) as f32 * p) as usize];
        println!("{name}: {} quadros; ms/quadro p50 {:.2} p99 {:.2} máx {:.2}; intervalo p1 {:.1} p50 {:.1} p99 {:.1} máx {:.1}; glitches {}; mic {:.5} saída {:.5}",
            ms.len(), q(&ms, 0.5), q(&ms, 0.99), q(&ms, 1.), q(&gap, 0.01), q(&gap, 0.5), q(&gap, 0.99), q(&gap, 1.), s.glitches.load(Relaxed), getf(&s.mic_level), getf(&s.out_level));
        let mut l = std::mem::take(&mut *STATS.q.lock().unwrap());
        if l.is_empty() { return }
        let mean = l.iter().map(|x| x.1 as f64).sum::<f64>() / l.len() as f64;
        l.sort();
        println!("   fila antes do pull: mín {} p1 {} p50 {} máx {} (precisa de 497); latência captura→saída {:.1} ms + DSP {:.1} ms", l[0].0, l[l.len() / 100].0, l[l.len() / 2].0, l[l.len() - 1].0, mean / 48., (1440 + 96) as f64 / 48.);
    }

    /// cargo test --profile fast --lib hw_ -- --ignored --nocapture --test-threads=1   (NITIDO_INSTANCE e APPDATA definidos)
    #[test]
    #[ignore = "usa o microfone real"]
    fn hw_estavel() {
        let _g = ONE.lock();
        let s = setup(true, true, false);
        let e = Engine::start(s);
        wait(s, Status::Running);
        let c = Cycles::now();
        std::thread::sleep(Duration::from_secs(secs()));
        println!("CPU do processo: {:.2}% de um núcleo", c.pct());
        report("filtro", s);
        s.enabled.store(0, Relaxed);
        wait(s, Status::Bypass);
        std::thread::sleep(Duration::from_secs(3));
        report("bypass", s);
        s.enabled.store(1, Relaxed); s.echo.store(1, Relaxed);
        std::thread::sleep(Duration::from_secs(5));
        report("eco ligado", s);
        drop(e);
    }
    #[test]
    #[ignore = "usa o microfone real"]
    fn hw_abre_e_fecha() {
        let _g = ONE.lock();
        let s = setup(true, true, true);
        let mut base = None;
        for i in 0..20 {
            let e = Engine::start(s);
            wait(s, Status::Running);
            std::thread::sleep(Duration::from_millis(500));
            let t = Instant::now();
            drop(e);
            let n = count();
            if i % 5 == 4 { println!("{i}: handles {} threads {} (parada {:?})", n.0, n.1, t.elapsed()) }
            if i == 4 { base = Some(n) }
        }
        report("20 ciclos", s);
        std::thread::sleep(Duration::from_secs(2));
        let (b, n) = (base.unwrap(), count());
        assert!(n.0 <= b.0 + 10 && n.1 <= b.1 + 1, "vazou: {b:?} -> {n:?}");
    }
    /// Streams mortos, aviso de dispositivos, microfone escolhido ausente e app ligado/desligado.
    #[test]
    #[ignore = "usa o microfone real"]
    fn hw_reconecta() {
        use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
        let _g = ONE.lock();
        {
            let _c = Com::new();
            let en = enumerator().unwrap();
            let id = scan(&en).unwrap().mics.into_iter().find(|m| m.is_default).unwrap().id;
            let v: IAudioEndpointVolume = unsafe { open_device(&en, &id).unwrap().Activate(CLSCTX_ALL, None).unwrap() };
            println!("microfone: mudo no Windows {:?}, volume {:?}", unsafe { v.GetMute() }, unsafe { v.GetMasterVolumeLevelScalar() });
        }
        assert!(std::env::var_os("NITIDO_INSTANCE").is_some(), "defina NITIDO_INSTANCE e APPDATA: este teste grava a config");
        let s = setup(true, true, true);
        let cfg = Config { mic_id: Some("{inexistente}".into()), app_exe: Some("nitido-nao-existe.exe".into()), ..Default::default() };
        cfg.save().unwrap();
        let e = Engine::start(s);
        let c = e.ctl.clone().unwrap();
        wait(s, Status::Running);
        // Mudança de config que não mexe em mic nem app não pode reabrir nada.
        s.glitches.store(0, Relaxed);
        for _ in 0..10 { s.config_gen.fetch_add(1, Relaxed); c.notify.set(); std::thread::sleep(Duration::from_millis(100)); }
        assert_eq!(s.glitches.load(Relaxed), 0);
        report("config sem mudança", s);
        let mut base = None;
        for i in 0..12 {
            match i % 4 {
                0 => c.mic.dead.store(true, Release),
                1 => c.out.dead.store(true, Release),
                2 => c.refr.dead.store(true, Release),
                _ => for _ in 0..50 { c.devices_changed.store(true, Release); c.notify.set() }
            }
            s.app_on.store(i & 1, Relaxed);
            c.notify.set();
            std::thread::sleep(Duration::from_millis(3000));
            let n = STATS.ms.lock().unwrap().len();
            std::thread::sleep(Duration::from_millis(300));
            assert!(status(s) == Status::Running && STATS.ms.lock().unwrap().len() > n + 20, "não voltou na rodada {i}: {:?}", status(s));
            if i == 3 { base = Some(count()) }
        }
        println!("handles/threads: {:?} -> {:?}", base.unwrap(), count());
        assert!(count().0 <= base.unwrap().0 + 10);
        report("reconexões", s);
        drop(e);
        let _ = std::fs::remove_file(Config::path());
    }
    /// Quanto a referência chega atrasada em relação ao microfone, com um tom inaudível (-70 dBFS) tocando.
    #[test]
    #[ignore = "usa o microfone e a saída reais"]
    fn hw_loopback() {
        let _g = ONE.lock();
        let _c = Com::new();
        let en = enumerator().unwrap();
        let v = scan(&en).unwrap();
        // Uma saída que não é a padrão: ali nada toca, e o loopback fica mesmo sem pacotes.
        let id = unsafe {
            let c = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE).unwrap();
            let mut ids: Vec<String> = (0..c.GetCount().unwrap()).map(|i| c.Item(i).unwrap().GetId().unwrap().to_string().unwrap()).collect();
            let d = v.default_render.unwrap();
            if std::env::var_os("NITIDO_SAIDA_PADRAO").is_some() { ids.retain(|i| *i == d) } else { ids.retain(|i| *i != d) }
            ids.pop().unwrap()
        };
        let mut o = Out::open(&en, &id, false).unwrap();
        let mut m = Mic::open(&en, &v.mics.iter().find(|m| m.is_default).unwrap().id).unwrap();
        let mut r = Reference::open(&en, &id).unwrap();
        unsafe { r.client.Start().unwrap(); m.client.Start().unwrap() }
        let (mut k, mut b, mut quiet, mut gaps, mut on, mut n) = (0i64, [0f32; HOP], 0, 0, false, 0);
        let (mut lm, mut lr, mut lw) = (i64::MAX, i64::MAX, i64::MIN);
        let (mut peak, mut allocs) = (0f32, 0);
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(8) {
            unsafe { WaitForMultipleObjects(&[m.ev.0, o.ev.0], false, 200) };
            if !on && t0.elapsed() > Duration::from_secs(2) { o.start().unwrap(); on = true }
            if on {
                while o.fifo.available() < 2400 { for v in &mut b { *v = 3e-4 * (k as f32 * 0.0288).sin(); k += 1 } o.fifo.push(&b) }
                o.service().unwrap();
            }
            allocs += crate::dsp::mix::aloc::conta(|| { m.drain(|f, t| {
                peak = f.iter().fold(peak, |a, v| a.max(v.abs()));
                r.drain().unwrap();
                lm = lm.min(now_samples() - t - 480);
                if r.e.tl.started && on { let a = now_samples() - r.e.tl.w; lr = lr.min(a); if t0.elapsed() > Duration::from_secs(4) { lw = lw.max(a) } }
                r.e.tl.read(t, &mut b);
                n += 1;
                let z = b.iter().filter(|v| **v == 0.).count();
                if t0.elapsed() < Duration::from_millis(1900) { quiet += (z == HOP) as u32 } else if t0.elapsed() > Duration::from_secs(4) { gaps += (z > 20) as u32 }
            }).unwrap(); if on { o.service().unwrap(); } });
        }
        println!("{n} quadros; antes do tom {quiet} em silêncio; furos com tom {gaps}; offset aprendido {} amostras; idade mínima na chegada: mic {lm}, loopback {lr} (pior {lw}); rms ref {:.6}; pico do mic {peak:.7}; {allocs} alocações", r.e.tl.offset, rms(&b));
        assert_eq!(allocs, 0);
        assert_eq!(gaps, 0);
    }
    /// Cadeia inteira num microfone virtual de verdade: voz sintética -> filtro -> cabo -> o que o Discord leria.
    /// Não roda se algum programa estiver ouvindo o cabo: ele receberia a voz do teste.
    #[test]
    #[ignore = "usa o microfone e o cabo reais"]
    fn hw_cabo() {
        let _g = ONE.lock();
        let _c = Com::new();
        let en = enumerator().unwrap();
        let v = scan(&en).unwrap();
        let cable = v.cable.expect("sem microfone virtual");
        let id = unsafe {
            let c = en.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE).unwrap();
            (0..c.GetCount().unwrap()).map(|i| c.Item(i).unwrap().GetId().unwrap().to_string().unwrap()).find(|i| !v.mics.iter().any(|m| m.id == *i)).expect("sem o lado de gravação do cabo")
        };
        println!("microfone na call: {}", cable.mic_name);
        unsafe {
            let m: IAudioSessionManager2 = open_device(&en, &id).unwrap().Activate(CLSCTX_ALL, None).unwrap();
            let l = m.GetSessionEnumerator().unwrap();
            for i in 0..l.GetCount().unwrap() {
                let s = l.GetSession(i).unwrap();
                assert!(s.GetState().unwrap() != AudioSessionStateActive, "um programa está usando o cabo agora");
            }
        }
        let s = setup(false, true, false);
        *SYNTH.lock().unwrap() = Some((0, vec![]));
        let e = Engine::start(s);
        wait(s, Status::Running);
        let mut m = Mic::open(&en, &id).unwrap();
        unsafe { m.client.Start().unwrap() }
        std::thread::sleep(Duration::from_secs(2));
        s.glitches.store(0, Relaxed);
        STATS.ms.lock().unwrap().clear(); STATS.q.lock().unwrap().clear();
        let from = { let _ = m.drain(|_, _| {}); SYNTH.lock().unwrap().as_ref().unwrap().1.len() };
        let (mut rec, mut breaks, t0) = (Vec::with_capacity(48_000 * 40), 0, Instant::now());
        while t0.elapsed() < Duration::from_secs(secs()) {
            unsafe { WaitForSingleObject(m.ev.0, 200) };
            breaks += m.drain(|f, _| rec.extend_from_slice(f)).unwrap();
        }
        report("no cabo", s);
        let glitches = s.glitches.load(Relaxed);
        drop(e);
        let live = SYNTH.lock().unwrap().take().unwrap().1;
        // Alinha cada segundo: a deriva entre os relógios muda o atraso em frações de amostra.
        let (mut worst, mut lags) = (1f32, vec![]);
        for k in 1..rec.len() / 48_000 - 1 {
            let r = &rec[k * 48_000..][..9_600];
            let p = from + k * 48_000;
            let corr = |lag: i64| { let b = &live[(p as i64 - lag) as usize..][..9_600]; let d = |x: &[f32], y: &[f32]| x.iter().zip(y).map(|(a, b)| a * b).sum::<f32>(); d(r, b) / (d(r, r) * d(b, b)).sqrt().max(1e-9) };
            let (c, l) = (-4_000..12_000).map(|l| (corr(l), l)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
            if rms(r) > 0.005 { worst = worst.min(c); lags.push(l) }
        }
        println!("gravado {:.1} s, rms {:.4} (enviado {:.4}); pior semelhança {worst:.4}; atraso no trecho {:?}; descontinuidades {breaks}, falhas {glitches}", rec.len() as f32 / 48_000., rms(&rec), rms(&live[from..]), (lags.iter().min(), lags.iter().max()));
        assert!(rms(&rec) > 0.01 && worst > 0.98 && glitches == 0 && breaks == 0);
    }
    /// O microfone some por mais de 10 s no meio de um som: quando volta, o som ainda chega à call.
    #[test]
    #[ignore = "usa o microfone real como relógio"]
    fn hw_som_continua_sem_mic() {
        let _g = ONE.lock();
        let s = setup(true, true, false);
        setf(&s.pads_volume, 1.); setf(&s.pads_monitor, 0.);
        let p = crate::sons::dir();
        std::fs::create_dir_all(&p).unwrap();
        let mut w = hound::WavWriter::create(p.join("som-longo.wav"), hound::WavSpec { channels: 1, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }).unwrap();
        for i in 0..48_000 * 40 { w.write_sample(((i as f64 / 48_000. * 700. * std::f64::consts::TAU).sin() * 6_553.) as i16).unwrap() }
        w.finalize().unwrap();
        *SYNTH.lock().unwrap() = Some((0, vec![]));
        let e = Engine::start(s);
        wait(s, Status::Running);
        s.muted.store(1, Relaxed);
        e.sound(super::super::sounds::Cmd::Play { pad: crate::sons::Pad { id: 1, file: "som-longo.wav".into(), ..Default::default() }, call: true });
        let take = |ms: u64| { MIXED.lock().unwrap().clear(); std::thread::sleep(Duration::from_millis(ms)); MIXED.lock().unwrap().clone() };
        take(1500);
        let before = rms(&take(1000));
        UNPLUGGED.store(true, Relaxed);
        std::thread::sleep(Duration::from_secs(14));
        UNPLUGGED.store(false, Relaxed);
        wait(s, Status::Running);
        take(1500);
        let after = rms(&take(1000));
        println!("som antes {before:.4}, depois de 14 s sem microfone {after:.4}");
        s.muted.store(0, Relaxed);
        drop(e);
        *SYNTH.lock().unwrap() = None;
        assert!(before > 0.1 && (after - before).abs() < 0.01);
    }
    /// Voz sintética, mudo e um som do usuário, no motor inteiro: a saída é descartada e nada toca no fone.
    #[test]
    #[ignore = "usa o microfone real como relógio"]
    fn hw_sons_e_mudo() {
        let _g = ONE.lock();
        let s = setup(true, true, false);
        setf(&s.pads_volume, 1.); setf(&s.pads_monitor, 0.);
        let p = crate::sons::dir();
        std::fs::create_dir_all(&p).unwrap();
        let mut w = hound::WavWriter::create(p.join("som-tom.wav"), hound::WavSpec { channels: 2, sample_rate: 44_100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }).unwrap();
        for i in 0..44_100 * 8 { let v = ((i as f64 / 44_100. * 700. * std::f64::consts::TAU).sin() * 6_553.) as i16; w.write_sample(v).unwrap(); w.write_sample(v).unwrap() }
        w.finalize().unwrap();
        *SYNTH.lock().unwrap() = Some((0, vec![]));
        let e = Engine::start(s);
        wait(s, Status::Running);
        let take = |ms: u64| { MIXED.lock().unwrap().clear(); std::thread::sleep(Duration::from_millis(ms)); MIXED.lock().unwrap().clone() };
        take(2500);
        let voice = take(2000);
        s.muted.store(1, Relaxed);
        take(150);
        let mute = take(2000);
        e.sound(super::super::sounds::Cmd::Play { pad: crate::sons::Pad { id: 1, file: "som-tom.wav".into(), ..Default::default() }, call: true });
        take(500);
        let tone = take(4000);
        e.sound(super::super::sounds::Cmd::Stop(None));
        take(300);
        let after = take(500);
        s.muted.store(0, Relaxed);
        take(150);
        let back = take(2000);
        s.effect.store(1, Relaxed);
        take(150);
        let deep = take(2000);
        // Apertar para falar, com uma tecla que nenhum teclado tem: fechado, aberto enquanto segura, fechado de novo.
        s.effect.store(0, Relaxed);
        let key = |up: bool| unsafe {
            use windows::Win32::UI::Input::KeyboardAndMouse::*;
            let i = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0xE8), dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, ..Default::default() } } };
            assert_eq!(SendInput(&[i], size_of::<INPUT>() as i32), 1);
        };
        s.talk_key.store(0xE8, Relaxed);
        s.push_talk.store(1, Relaxed);
        take(400);
        let shut = rms(&take(1000));
        key(false);
        take(150);
        let (held, on) = (rms(&take(1500)), s.talking.load(Relaxed));
        key(true);
        take(500);
        let (loose, off) = (rms(&take(1000)), s.talking.load(Relaxed));
        s.push_talk.store(0, Relaxed);
        take(150);
        // Volume automatico no motor: a voz de teste vai para perto de -18 dBFS.
        s.auto_volume.store(1, Relaxed);
        take(2500);
        let even = rms(&take(2000));
        s.auto_volume.store(0, Relaxed);
        println!("tecla solta {shut:.6}, segurando {held:.4}, solta {loose:.6}; volume automatico {even:.4}");
        assert!(shut < 1e-6 && held > 0.01 && loose < 1e-6 && (on, off) == (1, 0), "apertar para falar");
        assert!((0.03..0.3).contains(&even), "volume automatico");
        // O efeito so chega aos sons com o botao ligado: Grave a 60% desce 700 Hz para uns 549.
        s.muted.store(1, Relaxed);
        s.effect.store(1, Relaxed);
        e.sound(super::super::sounds::Cmd::Play { pad: crate::sons::Pad { id: 2, file: "som-tom.wav".into(), ..Default::default() }, call: true });
        let hz = |v: &[f32]| v.windows(2).filter(|w| w[0] < 0. && w[1] >= 0.).count() as f32 / (v.len() as f32 / 48_000.);
        take(700);
        let plain = hz(&take(1500));
        s.cast_fx.store(1, Relaxed);
        take(400);
        let low = take(1500);
        s.cast_fx.store(0, Relaxed);
        take(400);
        let again = hz(&take(1000));
        println!("som sem o botao {plain:.0} Hz, com {:.0} Hz (rms {:.4}), desligado {again:.0} Hz", hz(&low), rms(&low));
        assert!((plain - 700.).abs() < 5. && (again - 700.).abs() < 5. && (hz(&low) - 549.).abs() < 25. && rms(&low) > 0.05);
        println!("voz {:.4}, muda {:.6}, tom {:.4}, parado {:.6}, voz de volta {:.4}, com efeito {:.4}", rms(&voice), rms(&mute), rms(&tone), rms(&after), rms(&back), rms(&deep));
        report("com som e efeito", s);
        // Continuidade: um seno de 700 Hz não pula mais que isto entre duas amostras.
        let jump = tone.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0., f32::max);
        println!("maior salto do tom {jump:.4} (seno puro: {:.4})", 0.2 * std::f32::consts::TAU * 700. / 48_000.);
        drop(e);
        *SYNTH.lock().unwrap() = None;
        assert!(rms(&voice) > 0.01 && rms(&back) > 0.01 && rms(&deep) > 0.01);
        assert!(rms(&mute) < 1e-6 && rms(&after) < 1e-6, "mudo tem que ser mudo");
        assert!((rms(&tone) - 0.1414).abs() < 0.005 && jump < 0.022, "som falhou ou estalou");
    }
    /// Sem microfone virtual: com a janela aberta mede; fechada, solta o microfone e quase não gasta.
    #[test]
    #[ignore = "usa o microfone real"]
    fn hw_sem_cabo() {
        let _g = ONE.lock();
        let s = setup(false, true, false);
        let e = Engine::start(s);
        wait(s, Status::NoCable);
        std::thread::sleep(Duration::from_secs(4));
        assert_eq!(status(s), Status::NoCable);
        assert!(STATS.ms.lock().unwrap().len() > 200);
        report("sem cabo, janela aberta", s);
        s.ui_alive.store(0, Relaxed);
        std::thread::sleep(Duration::from_secs(12));
        STATS.ms.lock().unwrap().clear();
        let n = count(); // antes: a foto das threads custa mais que o motor parado
        let c = Cycles::now();
        std::thread::sleep(Duration::from_secs(10));
        println!("janela fechada: {:.4}% de um núcleo, {} quadros, threads {}", c.pct(), STATS.ms.lock().unwrap().len(), n.1);
        assert_eq!(STATS.ms.lock().unwrap().len(), 0);
        // Janela que morreu sem zerar o campo: PID inexistente.
        s.ui_alive.store(0xFFFF_FFF1, Relaxed);
        std::thread::sleep(Duration::from_secs(3));
        assert_eq!(s.ui_alive.load(Relaxed), 0);
        s.ui_alive.store(std::process::id() + 1, Relaxed);
        std::thread::sleep(Duration::from_secs(2));
        assert!(STATS.ms.lock().unwrap().len() > 50, "não religou com a janela");
        drop(e);
    }
}
