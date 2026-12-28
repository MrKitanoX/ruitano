//! Sons do usuário: decodificação pelo próprio Windows (Media Foundation: mp3, wav, m4a, aac, wma, flac, ogg e o
//! áudio de vídeos), mistura e entrega para a call e para o fone. Tudo fora da thread de áudio da voz.
//! Sem som tocando a thread dorme e nenhuma saída fica aberta.
use super::devices::{enumerator, scan, Com};
use super::engine::{playable, App, Ctl, Out};
use crate::dsp::{efeitos::Effects, mix::DriftFifo, ring::{ring, RingRx, RingTx}};
use crate::shared::{getf, Shared, PLAYING};
use crate::sons::{inside, Pad, PHOTO};
use crate::HOP;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows::core::{s, w, Interface, Result, GUID, HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, GENERIC_READ, HANDLE};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Threading::{SetThreadPriority, GetCurrentThread, WaitForMultipleObjects, THREAD_PRIORITY_HIGHEST};

// ---------------------------------------------------------------- arquivo → mono, 48 kHz

/// Carregado só no primeiro som. Ligação direta impediria o programa de abrir no Windows N, que vem sem isto.
struct Mf { reader: unsafe extern "system" fn(PCWSTR, *mut std::ffi::c_void, *mut *mut std::ffi::c_void) -> HRESULT, media: unsafe extern "system" fn(*mut *mut std::ffi::c_void) -> HRESULT }
fn mf() -> Result<&'static Mf> {
    static M: std::sync::OnceLock<Option<Mf>> = std::sync::OnceLock::new();
    M.get_or_init(|| unsafe {
        let plat = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let rw = LoadLibraryExW(w!("mfreadwrite.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let start: unsafe extern "system" fn(u32, u32) -> HRESULT = std::mem::transmute(GetProcAddress(plat, s!("MFStartup"))?);
        start(0x0002_0070, 1 /* sem rede */).ok().ok()?;
        Some(Mf { media: std::mem::transmute(GetProcAddress(plat, s!("MFCreateMediaType"))?), reader: std::mem::transmute(GetProcAddress(rw, s!("MFCreateSourceReaderFromURL"))?) })
    }).as_ref().ok_or_else(|| E_NOTIMPL.into())
}

const TAPS: usize = 32;
const PHASES: usize = 256;
/// Muda a taxa para 48 kHz (sinc com janela, cortando o que não caberia).
struct Resample { step: f64, pos: f64, hist: Vec<f32>, table: Vec<f32> }
impl Resample {
    fn new(rate: u32) -> Self {
        let cut = (48_000. / rate as f64).min(1.) * 0.94;
        let table = (0..=PHASES).flat_map(|p| {
            let row: Vec<f64> = (0..TAPS).map(|i| {
                let t = i as f64 - (TAPS / 2 - 1) as f64 - p as f64 / PHASES as f64;
                let x = std::f64::consts::PI * t;
                let win = 0.5 + 0.5 * (x / (TAPS / 2) as f64).cos().max(-1.);
                if t.abs() >= (TAPS / 2) as f64 { 0. } else if t.abs() < 1e-9 { cut } else { (x * cut).sin() / x * win }
            }).collect();
            let sum: f64 = row.iter().sum();
            row.into_iter().map(move |v| (v / sum) as f32)
        }).collect();
        Self { step: rate as f64 / 48_000., pos: 0., hist: vec![0.; TAPS / 2 - 1], table }
    }
    fn run(&mut self, x: &[f32], out: &mut Vec<f32>) {
        if self.step == 1. { return out.extend_from_slice(x); }
        self.hist.extend_from_slice(x);
        while self.pos as usize + TAPS <= self.hist.len() {
            let i = self.pos as usize;
            let p = (self.pos - i as f64) * PHASES as f64;
            let (k, f) = (p as usize, p.fract() as f32);
            let (a, b) = (&self.table[k * TAPS..][..TAPS], &self.table[(k + 1) * TAPS..][..TAPS]);
            out.push(self.hist[i..i + TAPS].iter().zip(a.iter().zip(b)).map(|(v, (a, b))| v * (a + (b - a) * f)).sum());
            self.pos += self.step;
        }
        let used = (self.pos as usize).min(self.hist.len());
        self.hist.drain(..used);
        self.pos -= used as f64;
    }
}

const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
/// Decodifica aos pedaços, a partir de `from` segundos; `f` devolve `false` para parar. O COM precisa estar aberto nesta thread.
fn decode(path: &Path, from: f32, mut f: impl FnMut(&[f32]) -> bool) -> Result<()> {
    let m = mf()?;
    unsafe {
        let mut p = std::ptr::null_mut();
        (m.reader)(PCWSTR(HSTRING::from(path).as_ptr()), std::ptr::null_mut(), &mut p).ok()?;
        let r = IMFSourceReader::from_raw(p);
        r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        r.SetStreamSelection(AUDIO, true)?;
        let mut p = std::ptr::null_mut();
        (m.media)(&mut p).ok()?;
        let t = IMFMediaType::from_raw(p);
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        r.SetCurrentMediaType(AUDIO, None, &t)?;
        let format = || -> Result<(usize, Resample)> {
            let t = r.GetCurrentMediaType(AUDIO)?;
            let (ch, rate) = (t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?, t.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?);
            if ch == 0 || ch > 32 || !(4_000..=768_000).contains(&rate) { return Err(E_FAIL.into()) }
            Ok((ch as usize, Resample::new(rate)))
        };
        let (mut ch, mut rs) = format()?;
        // Pula um pouco antes e descarta a sobra: o MP3 precisa dos quadros anteriores para soar certo.
        let mut skip = (from as f64 * 48_000.) as usize;
        let mut jumped = from > 0.3 && r.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(((from as f64 - 0.2) * 1e7) as i64)).is_ok();
        let (mut mono, mut out) = (Vec::new(), Vec::new());
        loop {
            let (mut flags, mut sample, mut time) = (0u32, None, 0i64);
            r.ReadSample(AUDIO, 0, None, Some(&mut flags), Some(&mut time), Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 { return Err(E_FAIL.into()) }
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 { (ch, rs) = format()?; }
            if let Some(s) = sample {
                if std::mem::take(&mut jumped) { skip = ((from as f64 - time as f64 / 1e7).max(0.) * 48_000.) as usize; }
                let b = s.ConvertToContiguousBuffer()?;
                let (mut d, mut n) = (std::ptr::null_mut(), 0u32);
                b.Lock(&mut d, None, Some(&mut n))?;
                mono.clear();
                if !d.is_null() {
                    let x = std::slice::from_raw_parts(d as *const [u8; 4], n as usize / 4);
                    mono.extend(x.chunks_exact(ch).map(|c| { let v = c.iter().map(|v| f32::from_le_bytes(*v)).sum::<f32>() / ch as f32; if v.is_finite() { v.clamp(-4., 4.) } else { 0. } }));
                }
                b.Unlock()?;
                out.clear();
                rs.run(&mono, &mut out);
                let cut = skip.min(out.len());
                skip -= cut;
                if !f(&out[cut..]) { return Ok(()) }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                out.clear();
                rs.run(&[0.; TAPS / 2], &mut out);
                f(&out[skip.min(out.len())..]);
                return Ok(());
            }
        }
    }
}

/// Ogg (Vorbis e Opus, como os áudios do WhatsApp): o Windows não abre para programas comuns. Só roda na janela, ao
/// adicionar: o som é guardado em WAV, e o motor nunca passa por aqui.
fn ogg(path: &Path, mut f: impl FnMut(&[f32]) -> bool) -> Option<()> {
    let file = || Some(std::io::BufReader::new(std::fs::File::open(path).ok()?));
    let mut out = Vec::new();
    if let Ok(mut r) = opus_pure::OggOpusReader::new(file()?) {
        let ch = r.head().channel_count as usize;
        if !(1..=2).contains(&ch) { return None }
        let mut d = r.head().decoder(48_000).ok()?;
        let mut trim = opus_pure::Trim::new(r.head(), 48_000, ch).ok()?;
        let mut pcm = vec![0f32; opus_pure::MAX_PACKET_SAMPLES * ch];
        while let Ok(Some(p)) = r.read_packet() {
            let Ok(n) = d.decode(&p.data, opus_pure::MAX_PACKET_SAMPLES, &mut pcm) else { continue };
            out.clear();
            out.extend(trim.keep(&p, &pcm[..n * ch]).chunks_exact(ch).map(|c| c.iter().sum::<f32>() / ch as f32));
            if !f(&out) { break }
        }
    } else {
        let mut d = lewton::inside_ogg::OggStreamReader::new(file()?).ok()?;
        let (rate, ch) = (d.ident_hdr.audio_sample_rate, d.ident_hdr.audio_channels as usize);
        if ch == 0 || !(4_000..=768_000).contains(&rate) { return None }
        let mut rs = Resample::new(rate);
        while let Ok(Some(p)) = d.read_dec_packet_itl() {
            let mono: Vec<f32> = p.chunks_exact(ch).map(|c| c.iter().map(|v| *v as f32 / 32_768.).sum::<f32>() / ch as f32).collect();
            out.clear();
            rs.run(&mono, &mut out);
            if !f(&out) { break }
        }
    }
    Some(())
}
fn is_ogg(p: &Path) -> bool { let mut b = [0u8; 4]; std::fs::File::open(p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b)).is_ok() && &b == b"OggS" }

/// WAV mono de 16 bits.
fn wav_file(x: &[f32]) -> Vec<u8> {
    let n = x.len() as u32 * 2;
    let mut h = Vec::with_capacity(44 + n as usize);
    for p in [&b"RIFF"[..], &(36 + n).to_le_bytes(), b"WAVEfmt ", &16u32.to_le_bytes(), &1u16.to_le_bytes(), &1u16.to_le_bytes(), &48_000u32.to_le_bytes(), &96_000u32.to_le_bytes(), &2u16.to_le_bytes(), &16u16.to_le_bytes(), b"data", &n.to_le_bytes()] { h.extend_from_slice(p) }
    for v in x { h.extend(((v.clamp(-1., 1.) * 32_767.) as i16).to_le_bytes()) }
    h
}
/// Guarda na pasta do programa um som que nasceu aqui (pronto ou gravado). Devolve o mesmo que `import`.
pub fn store(x: &[f32], id: u32) -> Option<(String, f32, f32)> {
    std::fs::create_dir_all(crate::sons::dir()).ok()?;
    let name = format!("som-{id}.wav");
    let to = inside(&name)?;
    std::fs::write(&to, wav_file(x)).ok()?;
    match probe(&to) { Some((s, g)) => Some((name, s, g)), None => { let _ = std::fs::remove_file(&to); None } }
}
/// O mais longo que dá para gravar.
const LONGEST: usize = 48_000 * 60;
/// Grava deste microfone até `stop`, tira o silêncio das pontas e guarda. `step(segundos, força)` anda junto.
/// `None` = não abriu, ou só veio silêncio.
pub fn record(mic: Option<&str>, id: u32, stop: &AtomicBool, step: &dyn Fn(f32, f32)) -> Option<(String, f32, f32)> {
    let _c = Com::new();
    let en = enumerator().ok()?;
    let mic = match mic { Some(m) => m.to_string(), None => scan(&en).ok()?.mics.into_iter().find(|m| m.is_default)?.id };
    let mut m = super::engine::Mic::open(&en, &mic).ok()?;
    m.start().ok()?;
    let (mut x, t) = (Vec::new(), Instant::now());
    while !stop.load(Relaxed) && x.len() < LONGEST {
        std::thread::sleep(Duration::from_millis(20));
        let from = x.len();
        // Desconectado no meio: guarda o que já veio.
        if m.drain(|f, _| x.extend_from_slice(f)).is_err() || (x.is_empty() && t.elapsed() > Duration::from_secs(3)) { break }
        let new = &x[from..];
        step(x.len() as f32 / 48_000., if new.is_empty() { 0. } else { (new.iter().map(|v| v * v).sum::<f32>() / new.len() as f32).sqrt() });
    }
    drop(m);
    store(trim(&x)?, id)
}
/// Sem o silêncio antes e depois, com uma folga de 0,1 s. `None` = não há som nenhum.
fn trim(x: &[f32]) -> Option<&[f32]> {
    let loud = |b: &[f32]| (b.iter().map(|v| v * v).sum::<f32>() / b.len() as f32).sqrt() > 0.004;
    let (a, b) = (x.chunks(HOP).position(loud)?, x.chunks(HOP).rposition(loud)?);
    let y = &x[a.saturating_sub(10) * HOP..((b + 11) * HOP).min(x.len())];
    (y.len() > 48_000 / 5).then_some(y)
}

/// Copia o som para a pasta do programa e mede. Devolve (arquivo, segundos, ganho); `None` = não é um som.
pub fn import(from: &Path, id: u32) -> Option<(String, f32, f32)> {
    let ext: String = from.extension()?.to_str()?.to_ascii_lowercase().chars().filter(char::is_ascii_alphanumeric).take(5).collect();
    std::fs::create_dir_all(crate::sons::dir()).ok()?;
    let name = if is_ogg(from) { format!("som-{id}.wav") } else { format!("som-{id}.{ext}") };
    let to = inside(&name)?;
    let done = if is_ogg(from) {
        let mut pcm = vec![];
        ogg(from, |x| { pcm.extend_from_slice(x); pcm.len() < 48_000 * 600 })?;
        std::fs::write(&to, wav_file(&pcm)).is_ok()
    } else {
        // Mede antes de copiar: um vídeo enorme sem som não ocupa o disco à toa.
        probe(from)?;
        std::fs::copy(from, &to).is_ok()
    };
    match probe(&to).filter(|_| done) {
        Some((s, g)) => Some((name, s, g)),
        None => { let _ = std::fs::remove_file(&to); None }
    }
}

/// Duração em segundos e o ganho que deixa este som tão alto quanto os outros. Mede até 10 minutos.
pub fn probe(path: &Path) -> Option<(f32, f32)> { measure(path, (0., 600.)) }
/// O mesmo ganho, medido só no trecho que toca (começo e fim, em segundos).
pub fn loudness(path: &Path, clip: (f32, f32)) -> Option<f32> { measure(path, clip).map(|m| m.1) }
fn measure(path: &Path, (from, to): (f32, f32)) -> Option<(f32, f32)> {
    let _c = Com::new();
    let most = (((to - from) as f64 * 48_000.) as usize).min(48_000 * 600);
    let (mut n, mut peak, mut blocks, mut acc) = (0usize, 0f32, Vec::new(), (0f32, 0usize));
    decode(path, from, |x| {
        let x = &x[..x.len().min(most - n)];
        for v in x {
            peak = peak.max(v.abs());
            acc.0 += v * v;
            acc.1 += 1;
            if acc.1 == 4_800 { blocks.push(acc.0 / 4_800.); acc = (0., 0); }
        }
        n += x.len();
        n < most
    }).ok()?;
    if acc.1 > 0 { blocks.push(acc.0 / acc.1 as f32); }
    if n == 0 { return None }
    // Volume percebido: só os trechos que soam, sem as pausas.
    let mean = |b: &[f32], floor: f32| { let v: Vec<f32> = b.iter().copied().filter(|e| *e > floor).collect(); if v.is_empty() { 0. } else { v.iter().sum::<f32>() / v.len() as f32 } };
    let e = mean(&blocks, mean(&blocks, 1e-6) * 0.1);
    let gain = if e > 0. { (0.1 / e.sqrt()).min(0.95 / peak.max(1e-6)).clamp(0.05, 8.) } else { 1. };
    // Mais longo que o trecho medido: quem sabe a duração é o arquivo.
    let secs = if n < most { None } else { length(path) };
    Some((secs.unwrap_or(n as f32 / 48_000.), gain))
}
fn length(path: &Path) -> Option<f32> {
    let m = mf().ok()?;
    unsafe {
        let mut p = std::ptr::null_mut();
        (m.reader)(PCWSTR(HSTRING::from(path).as_ptr()), std::ptr::null_mut(), &mut p).ok().ok()?;
        let v = IMFSourceReader::from_raw(p).GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).ok()?;
        u64::try_from(&v).ok().map(|t| (t as f64 / 1e7) as f32).filter(|s| *s > 0.)
    }
}
/// O desenho do som em `n` barras (0 a 1) e a duração exata.
pub fn peaks(path: &Path, n: usize) -> Option<(Vec<f32>, f32)> {
    let _c = Com::new();
    let (mut v, mut top, mut k) = (Vec::new(), 0f32, 0usize);
    decode(path, 0., |x| { for s in x { top = top.max(s.abs()); k += 1; if k % 480 == 0 { v.push(top); top = 0.; } } true }).ok()?;
    if v.is_empty() { v.push(top); }
    let max = v.iter().copied().fold(1e-6, f32::max);
    let bars = (0..n).map(|i| { let (a, b) = (i * v.len() / n, ((i + 1) * v.len()).div_ceil(n)); v[a..b.max(a + 1).min(v.len())].iter().copied().fold(0., f32::max) / max }).collect();
    Some((bars, k as f32 / 48_000.))
}

// ---------------------------------------------------------------- tocador

pub enum Cmd { Play { pad: Pad, /** falso = só no fone */ call: bool }, Stop(Option<u32>), /** pula para este segundo do arquivo */ Seek(u32, f32), /** aviso de mudo ligado ou desligado, só no fone */ Beep(bool) }

struct Voice { id: u32, pad: Pad, /** segundo do arquivo em que começou */ from: f32, rx: RingRx, stop: Arc<AtomicBool>, eof: Arc<AtomicBool>, gain: f32, call: bool, /** 1 = normal; descendo = parando */ fade: f32, leaving: bool, ready: bool, frames: u32, since: Instant }
impl Drop for Voice { fn drop(&mut self) { self.stop.store(true, Release) } }

fn feed(mut tx: RingTx, pad: Pad, mut from: f32, stop: Arc<AtomicBool>, eof: Arc<AtomicBool>) {
    let _c = Com::new();
    let Some(path) = inside(&pad.file) else { return eof.store(true, Release) };
    loop {
        let mut any = false;
        let to = pad.limit(from);
        // Quem corta no meio do som entra e sai em rampa, para não estalar.
        let (rise, cut) = (from > 0., to < pad.secs);
        let mut left = if cut { ((to - from) as f64 * 48_000.) as usize } else { usize::MAX };
        let (mut n, mut b) = (0usize, Vec::new());
        let r = decode(&path, from, |x| {
            any |= !x.is_empty();
            b.clear();
            b.extend_from_slice(&x[..x.len().min(left)]);
            for v in &mut b {
                if rise && n < 240 { *v *= n as f32 / 240. }
                if cut && left < 480 { *v *= left as f32 / 480. }
                n += 1;
                if cut { left -= 1 }
            }
            let mut x = &b[..];
            while !x.is_empty() && !stop.load(Acquire) {
                x = &x[tx.push(x)..];
                if !x.is_empty() { std::thread::sleep(Duration::from_millis(15)) }
            }
            left > 0 && !stop.load(Acquire)
        });
        from = pad.clip().0;
        if !pad.repeat || !any || r.is_err() || stop.load(Acquire) { break }
    }
    eof.store(true, Release);
}
fn start(mut pad: Pad, call: bool, from: f32) -> Voice {
    pad.repeat |= pad.back;
    let (tx, rx) = ring(16_384);
    let (stop, eof) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let v = Voice { id: pad.id, pad: pad.clone(), from, rx, stop: stop.clone(), eof: eof.clone(), gain: pad.level * pad.volume, call, fade: 1., leaving: false, ready: false, frames: 0, since: Instant::now() };
    if std::thread::Builder::new().name("ruitano-som".into()).spawn(move || feed(tx, pad, from, stop, eof)).is_err() { v.eof.store(true, Release) }
    v
}
/// Duas notas curtas: subindo = voz ligada, descendo = mudo.
fn beep(on: bool) -> Voice {
    let (mut tx, rx) = ring(16_384);
    let f = if on { [880., 587.] } else { [587., 880.] };
    let n = 3_600;
    let x: Vec<f32> = (0..n * 2).map(|i| { let (k, t) = (i / n, (i % n) as f32); (t * f[k] / 48_000. * std::f32::consts::TAU).sin() * 0.12 * (t / 240.).min(1.) * (1. - t / n as f32) }).collect();
    tx.push(&x);
    Voice { id: 0, pad: Pad::default(), from: 0., rx, stop: Default::default(), eof: Arc::new(AtomicBool::new(true)), gain: 1., call: false, fade: 1., leaving: false, ready: true, frames: 0, since: Instant::now() }
}

/// Um quadro de cada som. `call` e `ear` são as duas misturas; `note` é o bipe do mudo, só do fone. `gc` e `ge` são os
/// volumes dos sons da call em cada uma, e `gp` o de quem está só sendo ouvido antes.
fn blend(v: &mut Vec<Voice>, call: &mut [f32; HOP], ear: &mut [f32; HOP], note: &mut [f32; HOP], (gc, ge, gp): (f32, f32, f32)) {
    call.fill(0.);
    ear.fill(0.);
    note.fill(0.);
    v.retain_mut(|s| {
        let eof = s.eof.load(Acquire);
        // Espera ter 40 ms prontos, para não engasgar logo no começo.
        if !s.ready { s.ready = eof || s.rx.len() >= HOP * 4; if !s.ready { return !s.leaving && s.since.elapsed() < Duration::from_secs(5) } }
        let mut b = [0f32; HOP];
        let n = s.rx.pop(&mut b);
        for (i, x) in b[..n].iter().enumerate() {
            if s.leaving { s.fade = (s.fade - 1. / 960.).max(0.) }
            let x = x * s.gain * s.fade;
            if s.call { call[i] += x * gc }
            // O bipe do mudo é aviso, não música: tem volume fixo e nunca leva efeito.
            if s.id == 0 { note[i] += x } else { ear[i] += x * if s.call { ge } else { gp } }
        }
        s.frames += 1;
        !(eof && n < HOP && s.rx.is_empty()) && !(s.leaving && s.fade <= 0.)
    });
}

/// Aplica um pedido. Devolve `true` se há o que tocar.
fn apply(v: &mut Vec<Voice>, c: Cmd) {
    match c {
        Cmd::Play { pad, call } => {
            let mut was = false;
            for s in v.iter_mut().filter(|s| s.id == pad.id && !s.leaving) { s.leaving = true; was = true }
            if was && !pad.restart { return }
            // Um som de fundo por vez. Os outros não o tiram: passou do limite, sai o mais antigo deles.
            if pad.back && call { for s in v.iter_mut().filter(|s| s.pad.back) { s.leaving = true } }
            let on = |s: &Voice| s.id != 0 && !s.leaving;
            if v.iter().filter(|s| on(s)).count() >= PLAYING { if let Some(s) = v.iter_mut().find(|s| on(s) && !s.pad.back) { s.leaving = true } }
            if v.len() < PLAYING * 3 { v.push({ let from = pad.clip().0; start(pad, call, from) }) }
        }
        Cmd::Seek(id, at) => if v.len() < PLAYING * 3 { if let Some(s) = v.iter_mut().find(|s| s.id == id && !s.leaving) {
            s.leaving = true;
            let n = start(s.pad.clone(), s.call, at.clamp(0., (s.pad.secs - 0.05).max(0.)));
            v.push(n);
        } },
        Cmd::Stop(id) => for s in v.iter_mut().filter(|s| s.id != 0 && id.map_or(!s.pad.back, |i| i == s.id)) { s.leaving = true },
        Cmd::Beep(on) => { v.retain(|s| s.id != 0); v.push(beep(on)) }
    }
}
/// A mistura inteira: o efeito entra antes dos volumes gerais, senão o volume mudaria a distorção de Monstro, Rádio e
/// Megafone, e o fone soaria diferente da call.
struct Desk { fx: [Effects; 2], call: [f32; HOP], ear: [f32; HOP], note: [f32; HOP], /** já tocou algo desde a última limpeza */ used: bool }
impl Desk {
    fn new() -> Self { Self { fx: [Effects::new(), Effects::new()], call: [0.; HOP], ear: [0.; HOP], note: [0.; HOP], used: false } }
    /// `gc`, `ge`: volume na call e no fone.
    fn frame(&mut self, v: &mut Vec<Voice>, (gc, ge): (f32, f32), effect: u32, amount: f32) {
        self.used |= !v.is_empty();
        // O som ouvido antes de ir para a call toca mesmo com o fone no mudo.
        let gp = ge.max(0.5);
        let top = if v.iter().any(|x| x.id != 0 && !x.call) { gp } else { ge };
        let of = |g: f32| if top > 0. { g / top } else { 0. };
        blend(v, &mut self.call, &mut self.ear, &mut self.note, (1., of(ge), of(gp)));
        for (f, x) in self.fx.iter_mut().zip([&mut self.call, &mut self.ear]) { f.process(x, effect, amount) }
        for x in &mut self.call { *x *= gc }
        for (x, n) in self.ear.iter_mut().zip(&self.note) { *x = *x * top + n }
    }
    /// Silêncio há um tempo: o próximo som não herda o tom médio do anterior.
    fn rest(&mut self) { if std::mem::take(&mut self.used) { self.fx = [Effects::new(), Effects::new()] } }
}
fn publish(s: &Shared, v: &[Voice]) {
    let mut it = v.iter().filter(|s| s.id != 0 && !s.leaving);
    for (id, at) in s.playing.iter().zip(&s.playing_at) {
        let p = it.next();
        at.store(p.map_or(0, |p| (p.pad.at(p.from, p.frames as f32 / 100.) * 10.) as u32), Relaxed);
        id.store(p.map_or(0, |p| p.id), Relaxed);
    }
}

/// Thread do tocador. Termina quando o motor larga o outro lado de `rx`.
pub(super) fn player(s: &'static Shared, c: Arc<Ctl>, rx: mpsc::Receiver<Cmd>) {
    let _com = Com::new();
    publish(s, &[]);
    while let Ok(first) = rx.recv() {
        let mut v = Vec::new();
        apply(&mut v, first);
        if v.is_empty() { continue }
        c.casting.store(true, Release);
        let _ = session(s, &c, &rx, &mut v);
        c.casting.store(false, Release);
        c.pads.post(None);
        publish(s, &[]);
    }
}
fn session(s: &'static Shared, c: &Ctl, rx: &mpsc::Receiver<Cmd>, v: &mut Vec<Voice>) -> Result<()> {
    unsafe { let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST); }
    let open = || -> Result<Out> {
        let en = enumerator()?;
        let snap = scan(&en)?;
        // Protegida da captura do PC: quem assiste à sua tela ouviria o som duas vezes.
        let mut o = Out::open(&en, playable(&snap).ok_or(E_FAIL)?, true)?;
        o.start()?;
        Ok(o)
    };
    let hear = |v: &[Voice]| getf(&s.pads_monitor) > 0. || v.iter().any(|x| !x.call);
    let mut ear: Option<Out> = if hear(v) { open().ok() } else { None };
    let mut tried = Instant::now();
    let (mut tx, call_rx) = ring(16_384);
    c.pads.post(Some(App { rx: call_rx, fifo: DriftFifo::new(1440) }));
    let mut clock = Out::null()?;
    clock.start()?;
    let mut idle: Option<Instant> = None;
    let mut desk = Desk::new();
    loop {
        let mut h: [HANDLE; 2] = [clock.ev.0; 2];
        let n = if let Some(o) = &ear { h[1] = o.ev.0; 2 } else { 1 };
        unsafe { WaitForMultipleObjects(&h[..n], false, 100) };
        loop {
            match rx.try_recv() { Ok(k) => apply(v, k), Err(mpsc::TryRecvError::Empty) => break, Err(_) => return Ok(()) }
        }
        let g = (getf(&s.pads_volume).clamp(0., 2.), getf(&s.pads_monitor).clamp(0., 1.));
        Out::fill(&mut clock.sink, |_| {
            for f in &mut desk.fx { f.set_mine(s.mine()) }
            desk.frame(v, g, s.cast(), getf(&s.effect_amount));
            #[cfg(test)]
            tests::HEARD.lock().unwrap().extend_from_slice(&desk.call);
            tx.push(&desk.call);
            if let Some(o) = &mut ear { o.fifo.push(&desk.ear) }
        })?;
        // O fone saiu ou mudou: tenta de novo a cada segundo, sem parar o som da call.
        if ear.as_mut().is_some_and(|o| o.service().is_err()) { ear = None; tried = Instant::now(); }
        if ear.is_none() && hear(v) && tried.elapsed() > Duration::from_secs(1) { tried = Instant::now(); ear = open().ok(); }
        publish(s, v);
        // Fica aberto mais um pouco: o próximo som sai na hora.
        if !v.is_empty() { idle = None; continue }
        let quiet = idle.get_or_insert_with(Instant::now).elapsed();
        if quiet > Duration::from_secs(3) { return Ok(()) }
        if quiet > Duration::from_millis(1500) { desk.rest() }
    }
}

// ---------------------------------------------------------------- fotos

/// Qualquer imagem que o Windows abra → quadrado `PHOTO`×`PHOTO`, RGBA com alfa pré-multiplicado, cortando as sobras.
pub fn photo(path: &Path) -> Option<Vec<u8>> {
    let _c = Com::new();
    let go = || -> Result<Vec<u8>> {
        unsafe {
            let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let frame = f.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
            // Foto de celular: a posição certa vem escrita à parte.
            let turn = frame.GetMetadataQueryReader().and_then(|q| { let mut v = Default::default(); q.GetMetadataByName(w!("/app1/ifd/{ushort=274}"), &mut v)?; Ok(u16::try_from(&v).unwrap_or(1)) }).unwrap_or(1);
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h)?;
            if w == 0 || h == 0 { return Err(E_FAIL.into()) }
            let side = w.min(h);
            let clip = f.CreateBitmapClipper()?;
            clip.Initialize(&frame, &WICRect { X: ((w - side) / 2) as i32, Y: ((h - side) / 2) as i32, Width: side as i32, Height: side as i32 })?;
            let scale = f.CreateBitmapScaler()?;
            scale.Initialize(&clip, PHOTO as u32, PHOTO as u32, WICBitmapInterpolationModeFant)?;
            let conv = f.CreateFormatConverter()?;
            conv.Initialize(&scale, &GUID_WICPixelFormat32bppPRGBA as *const GUID, WICBitmapDitherTypeNone, None, 0., WICBitmapPaletteTypeCustom)?;
            let rot = f.CreateBitmapFlipRotator()?;
            rot.Initialize(&conv, match turn { 3 => WICBitmapTransformRotate180, 6 => WICBitmapTransformRotate90, 8 => WICBitmapTransformRotate270, _ => WICBitmapTransformRotate0 })?;
            let bmp = f.CreateBitmapFromSource(&rot, WICBitmapCacheOnLoad)?;
            let mut px = vec![0u8; PHOTO * PHOTO * 4];
            bmp.CopyPixels(std::ptr::null(), PHOTO as u32 * 4, &mut px)?;
            Ok(px)
        }
    };
    go().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    pub static HEARD: std::sync::Mutex<Vec<f32>> = std::sync::Mutex::new(Vec::new());
    fn wav(name: &str, rate: u32, ch: u16, secs: f32, amp: f32) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("ruitano-{}-{name}.wav", std::process::id()));
        let mut w = hound::WavWriter::create(&p, hound::WavSpec { channels: ch, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }).unwrap();
        for i in 0..(secs * rate as f32) as usize { for _ in 0..ch { w.write_sample(((i as f64 * 1000. / rate as f64 * std::f64::consts::TAU).sin() as f32 * amp * 32_767.) as i16).unwrap() } }
        w.finalize().unwrap();
        p
    }
    /// Taxas e canais diferentes viram o mesmo seno de 1 kHz em 48 kHz, limpo e com o tamanho certo.
    #[test]
    fn decodifica_e_iguala() {
        let _c = Com::new();
        for (rate, ch) in [(48_000, 1), (44_100, 2), (22_050, 1), (96_000, 2)] {
            let p = wav(&format!("d{rate}"), rate, ch, 1.5, 0.5);
            let mut y = vec![];
            decode(&p, 0., |x| { y.extend_from_slice(x); true }).unwrap();
            let t = &y[10_000..58_000];
            let (mut c, mut s) = (0f64, 0f64);
            for (i, v) in t.iter().enumerate() { let a = i as f64 / 48. * std::f64::consts::TAU; c += *v as f64 * a.cos(); s += *v as f64 * a.sin(); }
            let amp = 2. * (c * c + s * s).sqrt() / t.len() as f64;
            let tot = t.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / t.len() as f64;
            let noise = 10. * ((tot - amp * amp / 2.).max(1e-15) / tot).log10();
            println!("{rate} Hz {ch} canal(is): {} amostras, amplitude {amp:.4}, residuo {noise:.0} dB", y.len());
            assert!((amp - 0.5).abs() < 0.005 && noise < -55. && y.len().abs_diff(72_000) < 100);
            let _ = std::fs::remove_file(p);
        }
        let (a, b) = (wav("alto", 48_000, 1, 1., 0.9), wav("baixo", 48_000, 1, 1., 0.05));
        let (x, y) = (probe(&a).unwrap(), probe(&b).unwrap());
        println!("ganhos {x:?} {y:?}");
        assert!((x.1 * 0.9 - y.1 * 0.05).abs() < 0.01 && (x.0 - 1.).abs() < 0.01, "sons igualados");
        // so o trecho: metade baixa, metade alta
        let x: Vec<f32> = (0..96_000).map(|i| (i as f32 * 0.13).sin() * if i < 48_000 { 0.05 } else { 0.5 }).collect();
        std::fs::write(&a, wav_file(&x)).unwrap();
        let (lo, hi) = (loudness(&a, (0., 1.)).unwrap(), loudness(&a, (1., 2.)).unwrap());
        assert!((lo * 0.05 / (hi * 0.5) - 1.).abs() < 0.03, "{lo} {hi}");
        let quiet = [vec![0.; 48_000], x[60_000..80_000].to_vec(), vec![0.0005; 30_000]].concat();
        assert_eq!((trim(&quiet).unwrap().len().abs_diff(20_000 + 9_600) < 2 * HOP, trim(&quiet[..40_000])), (true, None));
        std::fs::write(&a, b"isto nao e som").unwrap();
        assert!(probe(&a).is_none());
        for p in [a, b] { let _ = std::fs::remove_file(p); }
    }
    /// O bipe do mudo sai limpo com qualquer efeito, e o volume geral não muda o timbre do efeito.
    #[test]
    fn efeito_nao_pega_o_bipe_nem_o_volume() {
        let run = |mut v: Vec<Voice>, g: (f32, f32), fx: u32| { let mut d = Desk::new(); let (mut c, mut e) = (vec![], vec![]); for _ in 0..30 { d.frame(&mut v, g, fx, 0.8); c.extend(d.call); e.extend(d.ear); } (c, e) };
        assert_eq!(run(vec![beep(true)], (1., 1.), 0).1, run(vec![beep(true)], (1., 0.), 3).1, "bipe com o Monstro ligado e o fone no mudo");
        let tone = |call: bool| { let (mut tx, rx) = ring(16_384); tx.push(&(0..14_400).map(|i| (i as f32 * 0.05).sin() * 0.3).collect::<Vec<_>>()); let mut v = beep(true); (v.id, v.rx, v.call) = (7, rx, call); vec![v] };
        for fx in [0, 3, 7, 8] {
            let ((full, ear), (half, _)) = (run(tone(true), (1., 0.25), fx), run(tone(true), (0.5, 1.), fx));
            assert!(full.iter().any(|x| x.abs() > 0.01));
            assert!(full.iter().zip(&half).all(|(a, b)| (a * 0.5 - b).abs() < 1e-5), "efeito {fx}: volume da call");
            assert!(full.iter().zip(&ear).all(|(a, b)| (a * 0.25 - b).abs() < 1e-5), "efeito {fx}: fone igual à call");
        }
        let (c, e) = run(tone(false), (1., 0.), 0);
        assert!(c.iter().all(|x| *x == 0.) && e.iter().any(|x| x.abs() > 0.1), "ouvir antes toca só no fone, mesmo no mudo");
    }
    /// Começar no meio cai no ponto certo: a amplitude do sinal diz em que segundo ele está.
    #[test]
    fn pula_para_o_ponto() {
        let _c = Com::new();
        let p = std::env::temp_dir().join(format!("ruitano-{}-rampa.wav", std::process::id()));
        let mut w = hound::WavWriter::create(&p, hound::WavSpec { channels: 2, sample_rate: 44_100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }).unwrap();
        for i in 0..44_100 * 8 { let v = (i as f32 / 44_100. / 8. * 30_000.) as i16; w.write_sample(v).unwrap(); w.write_sample(v).unwrap() }
        w.finalize().unwrap();
        for at in [0.1f32, 1.234, 5., 7.5] {
            let mut y = vec![];
            decode(&p, at, |x| { y.extend_from_slice(x); true }).unwrap();
            let got = y[100] / 30_000. * 32_768. * 8. - 100. / 48_000.;
            println!("pedido {at} s, veio {got:.4} s, {} amostras", y.len());
            assert!((got - at).abs() < 0.002 && (y.len() as f32 / 48_000. - (8. - at)).abs() < 0.01);
        }
        let (b, s) = peaks(&p, 40).unwrap();
        assert!(b.len() == 40 && b[0] < 0.05 && b[39] > 0.98 && (s - 8.).abs() < 0.01);
        // O trecho escolhido sai com o tamanho certo e sem estalo nas pontas.
        std::fs::create_dir_all(crate::sons::dir()).unwrap();
        std::fs::copy(&p, inside("som-trecho.wav").unwrap()).unwrap();
        let v = start(Pad { file: "som-trecho.wav".into(), secs: 8., start: 6., end: 6.2, ..Default::default() }, true, 6.);
        while !v.eof.load(Acquire) { std::thread::sleep(Duration::from_millis(2)) }
        let (mut v, mut y) = (v, vec![0f32; 16_384]);
        let n = v.rx.pop(&mut y);
        assert!(n.abs_diff(9_600) < 3 && y[0].abs() < 0.01 && y[n - 1].abs() < 0.01 && y[4_800] > 0.65, "{n}");
        let _ = std::fs::remove_file(p);
    }
    /// Pular em arquivo comprimido: o trecho tem que ser o mesmo da leitura corrida.
    #[test]
    #[ignore = "precisa de NITIDO_SONS=<pasta>"]
    fn pula_nos_formatos() {
        let _c = Com::new();
        for e in std::fs::read_dir(std::env::var("NITIDO_SONS").unwrap()).unwrap().flatten().filter(|e| !is_ogg(&e.path())) {
            let (mut all, mut y) = (vec![], vec![]);
            decode(&e.path(), 0., |x| { all.extend_from_slice(x); true }).unwrap();
            let at = all.len() / 2;
            decode(&e.path(), at as f32 / 48_000., |x| { y.extend_from_slice(x); y.len() < 24_000 }).unwrap();
            let dot = |l: i64| { let a = &all[(at as i64 + l) as usize..][..19_200]; let b = &y[2_400..21_600]; let a2 = &all[(at as i64 + l + 2_400) as usize..][..19_200]; let _ = a; a2.iter().zip(b).map(|(a, b)| a * b).sum::<f32>() / (a2.iter().map(|v| v * v).sum::<f32>() * b.iter().map(|v| v * v).sum::<f32>()).sqrt().max(1e-9) };
            let (l, c) = (-4_800..4_800).map(|l| (l, dot(l))).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
            println!("{:?}: erro {:.1} ms, semelhanca {c:.4}", e.file_name(), l as f32 / 48.);
            assert!(l.abs() < 4_800 && c > 0.95);
        }
    }
    /// Formatos que vêm com o Windows ou que estiverem em NITIDO_SONS.
    #[test]
    #[ignore = "precisa de NITIDO_SONS=<pasta>"]
    fn formatos() {
        for e in std::fs::read_dir(std::env::var("NITIDO_SONS").unwrap()).unwrap().flatten() {
            let t = Instant::now();
            let r = import(&e.path(), 900);
            println!("{:?}: {r:?} em {:?}", e.file_name(), t.elapsed());
            assert!(r.is_some());
        }
    }
    /// Tocar, sobrepor, parar e repetir, pela thread de verdade, sem abrir nenhuma saída de som.
    #[test]
    fn tocador() {
        let s: &'static Shared = Box::leak(Box::new(unsafe { std::mem::zeroed() }));
        crate::shared::setf(&s.pads_volume, 1.);
        let c = Arc::new(Ctl::new().unwrap());
        std::fs::create_dir_all(crate::sons::dir()).unwrap();
        let p = wav("t", 44_100, 2, 0.6, 0.5);
        std::fs::copy(&p, inside("som-teste.wav").unwrap()).unwrap();
        let pad = |id, repeat| Pad { id, file: "som-teste.wav".into(), secs: 0.6, repeat, ..Default::default() };
        let (tx, rx) = mpsc::channel();
        let cc = c.clone();
        let th = std::thread::spawn(move || player(s, cc, rx));
        let on = || s.playing.iter().filter(|p| p.load(Relaxed) != 0).count();
        let ms = |n| std::thread::sleep(Duration::from_millis(n));
        let t = Instant::now();
        tx.send(Cmd::Play { pad: pad(3, false), call: true }).unwrap();
        while on() == 0 && t.elapsed().as_secs() < 3 { ms(2) }
        println!("tocando em {:?}", t.elapsed());
        ms(250);
        assert_eq!((on(), s.playing[0].load(Relaxed)), (1, 3));
        // PC ocupado atrasa o relogio do teste: espera o fim, com folga
        for _ in 0..300 { if on() == 0 { break } ms(10) }
        assert_eq!(on(), 0, "acabou sozinho");
        let h = HEARD.lock().unwrap().clone();
        let loud = h.iter().filter(|v| v.abs() > 1e-4).count();
        println!("{loud} amostras com som (28800 menos os zeros do seno, 1 em 24)");
        assert!(loud > 27_500 && h.windows(2).all(|w| (w[1] - w[0]).abs() < 0.08), "falhou ou estalou");
        tx.send(Cmd::Play { pad: pad(4, true), call: true }).unwrap();
        tx.send(Cmd::Play { pad: pad(5, false), call: false }).unwrap();
        for _ in 0..300 { ms(10); if s.playing.iter().all(|p| p.load(Relaxed) != 5) && s.playing_at[0].load(Relaxed) > 0 { break } }
        ms(700);
        assert_eq!((on(), s.playing[0].load(Relaxed)), (1, 4), "o que repete continua");
        tx.send(Cmd::Seek(4, 0.1)).unwrap();
        ms(60);
        assert_eq!((on(), s.playing[0].load(Relaxed)), (1, 4), "pular nao para");
        let at = s.playing_at[0].load(Relaxed);
        assert!((1..=3).contains(&at), "posicao {at}");
        tx.send(Cmd::Seek(99, 0.1)).unwrap();
        tx.send(Cmd::Play { pad: pad(4, true), call: true }).unwrap();
        ms(120);
        assert_eq!(on(), 0, "apertar de novo para");
        for i in 10..30 { tx.send(Cmd::Play { pad: pad(i, true), call: true }).unwrap(); }
        ms(400);
        assert_eq!(on(), PLAYING, "nunca mais que o limite");
        tx.send(Cmd::Stop(None)).unwrap();
        ms(150);
        assert_eq!(on(), 0);
        // som de fundo: um por vez, e nem "parar tudo" nem muitos sons juntos o tiram
        for id in [50, 51] { tx.send(Cmd::Play { pad: Pad { back: true, ..pad(id, false) }, call: true }).unwrap(); }
        for i in 10..30 { tx.send(Cmd::Play { pad: pad(i, true), call: true }).unwrap(); }
        ms(400);
        assert_eq!((on(), s.playing[0].load(Relaxed)), (PLAYING, 51));
        tx.send(Cmd::Stop(None)).unwrap();
        ms(900);
        assert_eq!((on(), s.playing[0].load(Relaxed)), (1, 51), "o fundo continua, repetindo");
        tx.send(Cmd::Stop(Some(51))).unwrap();
        ms(150);
        assert_eq!(on(), 0);
        drop(tx);
        th.join().unwrap();
        let _ = std::fs::remove_file(p);
    }
    #[test]
    fn foto_quadrada() {
        // BMP 24 bits, 4x2: metade esquerda vermelha, direita azul; o corte pega o meio.
        let mut b: Vec<u8> = b"BM".to_vec();
        b.extend(78u32.to_le_bytes()); b.extend(0u32.to_le_bytes()); b.extend(54u32.to_le_bytes());
        b.extend(40u32.to_le_bytes()); b.extend(4i32.to_le_bytes()); b.extend(2i32.to_le_bytes()); b.extend(1u16.to_le_bytes()); b.extend(24u16.to_le_bytes());
        b.extend([0u8; 24]);
        for _ in 0..2 { for x in 0..4 { b.extend(if x < 2 { [0u8, 0, 255] } else { [255u8, 0, 0] }) } }
        let p = std::env::temp_dir().join(format!("ruitano-{}.bmp", std::process::id()));
        std::fs::write(&p, &b).unwrap();
        let v = photo(&p).unwrap();
        assert_eq!((v.len(), &v[..4], &v[PHOTO * 4 - 4..PHOTO * 4]), (PHOTO * PHOTO * 4, &[255u8, 0, 0, 255][..], &[0u8, 0, 255, 255][..]));
        std::fs::write(&p, b"nada").unwrap();
        assert!(photo(&p).is_none());
        let _ = std::fs::remove_file(p);
    }
}
