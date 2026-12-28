//! Memoria compartilhada entre motor e janela. So atomicos, sem travas: o audio nunca espera a UI.
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
#[repr(C)]
pub struct Shared {
    pub magic: AtomicU32,
    // UI -> motor (valem na hora, sem reler config)
    pub enabled: AtomicU32,
    pub intensity: AtomicU32,  // bits f32 0..1
    pub echo: AtomicU32,
    pub app_on: AtomicU32,
    pub app_volume: AtomicU32, // bits f32 0..2
    pub config_gen: AtomicU32, // ++ apos salvar: motor rele mic_id/app_exe
    pub quit: AtomicU32,
    /// PID+1 da janela aberta; 0 = fechada (motor pula medidores).
    pub ui_alive: AtomicU32,
    // motor -> UI
    pub status: AtomicU32, // enum Status
    pub mic_level: AtomicU32,  // rms linear, bits f32
    pub out_level: AtomicU32,
    pub app_level: AtomicU32,
    pub app_state: AtomicU32, // 0 desligado, 1 procurando app, 2 capturando, 3 erro
    pub load: AtomicU32,       // ms de CPU por quadro de 10 ms, bits f32
    pub glitches: AtomicU32,
    pub engine_beat: AtomicU32, // ++ a cada quadro
    /// "Testar minha voz". A UI incrementa `test_start` para comecar (ou recomecar) e `test_stop` para parar.
    pub test_start: AtomicU32,
    pub test_stop: AtomicU32,
    /// motor -> UI: 0 parado, 1 gravando, 2 tocando original, 3 tocando filtrado, 4 nao deu para tocar
    pub test_state: AtomicU32,
    pub test_progress: AtomicU32, // 0..1 da etapa atual, bits f32
    /// UI -> motor: ganho linear da voz, depois do filtro e antes do limitador. Bits f32; leia com `voice_gain()`.
    pub voice_volume: AtomicU32,
    /// microfone mudo; nao e gravado: o programa sempre abre com a voz ligada
    pub muted: AtomicU32,
    /// indice em `dsp::efeitos::EFFECTS`; 0 = nenhum
    pub effect: AtomicU32,
    pub effect_amount: AtomicU32, // bits f32 0..1
    /// abaixar o som do app enquanto a pessoa fala
    pub duck: AtomicU32,
    pub pads_volume: AtomicU32,  // na call, bits f32 0..2
    pub pads_monitor: AtomicU32, // no fone do usuario, bits f32 0..1; 0 = nao abre a saida
    /// motor -> UI: id de cada som tocando (0 = livre) e quanto ja tocou, em decimos de segundo
    pub playing: [AtomicU32; PLAYING],
    pub playing_at: [AtomicU32; PLAYING],
    /// indice em `dsp::timbre::PRESETS`, e grave, clareza e brilho em dB (bits f32)
    pub tone: AtomicU32,
    pub tone_eq: [AtomicU32; 3],
    /// proximo teste: 0 = original e depois filtrado; 1 = so o filtrado, repetindo ate parar, para comparar timbres
    pub test_loop: AtomicU32,
    /// ouvir a propria voz ao vivo: a janela pede (0/1); o motor responde 0 = desligado, 1 = tocando, 2 = nao deu
    pub listen: AtomicU32,
    pub listen_state: AtomicU32,
    /// 1 = o efeito vale tambem para os sons e o aplicativo transmitidos
    pub cast_fx: AtomicU32,
    /// motor -> UI: teclas que outro programa ja tomou, no formato de `sons::Pad::key` (0 = vazio)
    pub keys_bad: [AtomicU32; 16],
    pub auto_volume: AtomicU32,
    /// `Config::my_voice` (bits f32)
    pub my_voice: [AtomicU32; 5],
    /// apertar para falar: ligado, codigo da tecla (0 = nenhuma; `NO_KEY` = ainda nao se sabe) e, do motor, se esta falando
    pub push_talk: AtomicU32,
    pub talk_key: AtomicU32,
    pub talking: AtomicU32,
    /// motor -> UI: ++ a cada quadro em que a voz bateu no maximo do microfone
    pub clipped: AtomicU32,
    /// motor -> UI: o microfone escolhido sumiu e o padrao do Windows esta no lugar dele
    pub other_mic: AtomicU32,
    /// amaciar P e S
    pub soft_s: AtomicU32,
}
/// A lista de teclas nao pode ser lida ainda: com apertar para falar ligado, o microfone espera fechado.
pub const NO_KEY: u32 = u32::MAX;
pub const PLAYING: usize = 8;
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status { Starting = 0, Running = 1, NoCable = 2, NoMic = 3, Error = 4, Bypass = 5, MicBlocked = 6, /** outro programa pegou o microfone so para ele */ MicBusy = 7 }
impl Status {
    pub fn from_u32(v: u32) -> Self {
        match v { 1 => Self::Running, 2 => Self::NoCable, 3 => Self::NoMic, 4 => Self::Error, 5 => Self::Bypass, 6 => Self::MicBlocked, 7 => Self::MicBusy, _ => Self::Starting }
    }
}
pub const MAGIC: u32 = 0x4E49_5432;
pub fn getf(a: &AtomicU32) -> f32 { f32::from_bits(a.load(Relaxed)) }
pub fn setf(a: &AtomicU32, v: f32) { a.store(v.to_bits(), Relaxed) }
impl Shared {
    pub fn apply(&self, c: &crate::config::Config) {
        self.enabled.store(c.enabled as u32, Relaxed);
        setf(&self.intensity, c.intensity);
        self.echo.store(c.echo_cancel as u32, Relaxed);
        self.app_on.store(c.app_audio as u32, Relaxed);
        setf(&self.app_volume, c.app_volume);
        setf(&self.voice_volume, c.voice_volume);
        self.effect.store(if c.effect_on { crate::dsp::efeitos::index_of(&c.effect) } else { 0 }, Relaxed);
        setf(&self.effect_amount, c.effect_amount);
        self.tone.store(crate::dsp::timbre::index_of(&c.tone), Relaxed);
        for (a, v) in self.tone_eq.iter().zip([c.tone_low, c.tone_clear, c.tone_air]) { setf(a, v); }
        self.auto_volume.store(c.auto_volume as u32, Relaxed);
        self.push_talk.store(c.push_talk as u32, Relaxed);
        for (a, v) in self.my_voice.iter().zip(c.my_voice) { setf(a, v); }
        self.soft_s.store(c.soft_s as u32, Relaxed);
        self.duck.store(c.duck as u32, Relaxed);
        self.cast_fx.store(c.cast_fx as u32, Relaxed);
        setf(&self.pads_volume, c.pads_volume);
        setf(&self.pads_monitor, c.pads_monitor);
    }
    /// Guarda as teclas que nao funcionam, para a janela avisar. Um atalho que falha calado engana: parece mudo e nao esta.
    pub fn set_keys_bad(&self, v: impl Iterator<Item = u32>) { for (a, k) in self.keys_bad.iter().zip(v.chain(std::iter::repeat(0))) { a.store(k, Relaxed) } }
    pub fn key_bad(&self, k: u32) -> bool { k != 0 && self.keys_bad.iter().any(|a| a.load(Relaxed) == k) }
    pub fn mine(&self) -> [f32; 5] { std::array::from_fn(|i| getf(&self.my_voice[i])) }
    /// Tecla de falar, se o modo estiver valendo. Ligado sem tecla nenhuma nao vale: o microfone nunca abriria.
    pub fn talk(&self) -> Option<u32> { Some(self.talk_key.load(Relaxed)).filter(|k| *k != 0 && self.push_talk.load(Relaxed) != 0) }
    /// O timbre pronto para `Timbre::process`.
    pub fn tone(&self) -> (u32, [f32; 3]) { (self.tone.load(Relaxed), std::array::from_fn(|i| getf(&self.tone_eq[i]))) }
    /// Efeito dos sons e do aplicativo transmitidos; 0 = nenhum.
    pub fn cast(&self) -> u32 { if self.cast_fx.load(Relaxed) != 0 { self.effect.load(Relaxed) } else { 0 } }
    /// Volume da voz pronto para usar: 0,5 a 4 (+12 dB). Zero (memoria recem-criada) ou lixo valem 1.
    pub fn voice_gain(&self) -> f32 {
        let v = getf(&self.voice_volume);
        if v.is_finite() && v > 0. { v.clamp(crate::config::VOICE_MIN, crate::config::VOICE_MAX) } else { 1. }
    }
}
/// Nome de objeto do Windows. NITIDO_INSTANCE isola instancias de teste umas das outras.
pub fn object_name(base: &str) -> String {
    match std::env::var("NITIDO_INSTANCE") { Ok(v) if !v.is_empty() => format!("Local\\{base}-{v}"), 
        // Testes nunca tocam no Nitido que o usuario tem aberto.
        _ if cfg!(test) => format!("Local\\{base}-teste{}", std::process::id()),
        _ => format!("Local\\{base}") }
}
/// Seguranca dos objetos nomeados: quem esta logado nesta sessao pode usar, mesmo que o Nitido tenha sido
/// aberto como administrador. Com a padrao, a janela comum nem abriria nesse caso ("acesso negado").
/// Alocada uma vez e mantida ate o fim do processo.
#[cfg(windows)]
pub fn security() -> Option<*const windows::Win32::Security::SECURITY_ATTRIBUTES> {
    use windows::{core::{w, PCWSTR}, Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES}};
    windows_core::link!("advapi32.dll" "system" fn ConvertStringSecurityDescriptorToSecurityDescriptorW(s: PCWSTR, rev: u32, sd: *mut PSECURITY_DESCRIPTOR, len: *mut u32) -> i32);
    static SA: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let p = *SA.get_or_init(|| unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SY = sistema, BA = administradores, OW = quem criou, IU = usuarios com sessao interativa.
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;OW)(A;;GA;;;IU)"), 1, &mut sd, std::ptr::null_mut()) == 0 { return 0 }
        Box::into_raw(Box::new(SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: false.into() })) as usize
    });
    (p != 0).then_some(p as *const _)
}
// Versoes diferentes dividem a regiao durante a atualizacao, e o instalador a usa para fechar a antiga: campos
// novos so no fim, e dentro da mesma pagina de memoria.
const _: () = assert!(std::mem::size_of::<Shared>() <= 4096);
/// Abre (ou cria, zerada) a regiao "Local\\NitidoShared3". Vive ate o fim do processo.
#[cfg(windows)]
pub fn open() -> &'static Shared {
    use windows::{core::HSTRING, Win32::{Foundation::INVALID_HANDLE_VALUE, System::Memory::*}};
    unsafe {
        let n = std::mem::size_of::<Shared>();
        let s: &'static Shared = match CreateFileMappingW(INVALID_HANDLE_VALUE, security(), PAGE_READWRITE, 0, n as u32, &HSTRING::from(object_name("NitidoShared3"))) {
            Ok(h) => match MapViewOfFile(h, FILE_MAP_ALL_ACCESS, 0, 0, n) { v if v.Value.is_null() => alone(), v => &*(v.Value as *const Shared) },
            Err(_) => alone(),
        };
        s.magic.store(MAGIC, Relaxed);
        s
    }
}
/// Sem a regiao do Windows (memoria esgotada, nome tomado por outro programa) cada processo fica com a
/// sua: a janela mostra "motor parado" e o audio continua. Melhor que sumir sem explicacao.
#[cfg(windows)]
fn alone() -> &'static Shared {
    static S: std::sync::OnceLock<Box<Shared>> = std::sync::OnceLock::new();
    S.get_or_init(|| unsafe { Box::new(std::mem::zeroed()) })
}
#[cfg(not(windows))]
pub fn open() -> &'static Shared {
    static S: std::sync::OnceLock<Box<Shared>> = std::sync::OnceLock::new();
    S.get_or_init(|| unsafe { Box::new(std::mem::zeroed()) })
}
