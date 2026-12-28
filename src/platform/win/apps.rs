//! Lista de apps com som e captura do som de UM app (process loopback do WASAPI).
//!
//! Retorno na call: apps de call e o próprio RUITANO nunca aparecem na lista. Navegadores aparecem de
//! propósito (Spotify Web, YouTube), mas Meet, WhatsApp Web e Discord Web rodam dentro deles: nesse
//! caso a voz dos outros voltaria para a call. A interface deve avisar quando [`is_browser`] for
//! verdadeiro. A captura inclui a árvore de processos inteira do app; não dá para separar abas.
use super::*;
use super::devices::{enumerator, open_device};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::*};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{implement, w, Interface, HRESULT, HSTRING, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::*;
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Variant::VT_BLOB;

const APP_OFF: u32 = 0;
const APP_SEARCHING: u32 = 1;
const APP_CAPTURING: u32 = 2;
const APP_ERROR: u32 = 3;

/// Fecha o handle ao sair de escopo.
pub(super) struct OwnedHandle(pub HANDLE);
unsafe impl Send for OwnedHandle {}
unsafe impl Sync for OwnedHandle {}
impl Drop for OwnedHandle {
    fn drop(&mut self) { unsafe { let _ = CloseHandle(self.0); } }
}

/// COM na thread atual. Na thread da janela já existe um apartamento STA: usa o que houver.
struct ComGuard(bool);
impl ComGuard {
    fn new() -> Self { Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok()) }
}
impl Drop for ComGuard {
    fn drop(&mut self) { if self.0 { unsafe { CoUninitialize() } } }
}

// ---------------------------------------------------------------- processos

struct Proc { parent: u32, exe: String }
struct Procs(HashMap<u32, Proc>);

impl Procs {
    fn snapshot() -> Self {
        let mut map = HashMap::new();
        unsafe {
            if let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
                let h = OwnedHandle(h);
                let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
                let mut ok = Process32FirstW(h.0, &mut e).is_ok();
                while ok {
                    map.insert(e.th32ProcessID, Proc { parent: e.th32ParentProcessID, exe: from_wide(&e.szExeFile) });
                    ok = Process32NextW(h.0, &mut e).is_ok();
                }
            }
        }
        Self(map)
    }
    fn exe(&self, pid: u32) -> &str { self.0.get(&pid).map_or("", |p| &p.exe) }
    /// Pai ainda vivo. O PID do pai pode ter sido reciclado: um "pai" mais novo que o filho não vale.
    fn parent(&self, pid: u32) -> Option<u32> {
        let p = self.0.get(&pid)?.parent;
        if p == 0 || p == pid || !self.0.contains_key(&p) { return None; }
        match (created(p), created(pid)) { (Some(a), Some(b)) if a > b => None, _ => Some(p) }
    }
    /// Processo que representa o app inteiro: sai do WebView2 para o app que o hospeda e sobe
    /// enquanto o pai for o mesmo executável (Chrome, Spotify, Electron...).
    fn root(&self, pid: u32) -> u32 {
        let mut cur = pid;
        for _ in 0..64 {
            let Some(p) = self.parent(cur) else { break };
            if !is_webview(self.exe(cur)) && !self.exe(p).eq_ignore_ascii_case(self.exe(cur)) { break; }
            cur = p;
        }
        cur
    }
    /// Que processo capturar para pegar o som deste. O Windows não põe o WebView2 na árvore do app que o hospeda:
    /// capturar o app devolve silêncio puro, então o alvo é o WebView2 dele (o de cima, que tem os outros dentro).
    fn part(&self, pid: u32) -> u32 {
        if !is_webview(self.exe(pid)) { return self.root(pid); }
        let mut cur = pid;
        for _ in 0..64 {
            match self.parent(cur) { Some(p) if is_webview(self.exe(p)) => cur = p, _ => break }
        }
        cur
    }
    /// Quem tem o RUITANO ou um app de call na árvore levaria esse som junto na captura.
    fn risky(&self) -> Vec<u32> {
        let mut v = self.ancestors(std::process::id());
        for (&pid, p) in &self.0 { if is_call_app(&p.exe) { v.extend(self.ancestors(pid)); } }
        v
    }
    fn ancestors(&self, pid: u32) -> Vec<u32> {
        let (mut v, mut cur) = (vec![], pid);
        while let Some(p) = self.parent(cur) {
            if v.len() > 64 { break; }
            v.push(p);
            cur = p;
        }
        v
    }
}

fn created(pid: u32) -> Option<u64> {
    unsafe {
        let h = OwnedHandle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let (mut c, mut a, mut b, mut d) = Default::default();
        GetProcessTimes(h.0, &mut c, &mut a, &mut b, &mut d).ok()?;
        Some((c.dwHighDateTime as u64) << 32 | c.dwLowDateTime as u64)
    }
}

/// Caminho completo do executável de um processo.
pub(super) fn image_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OwnedHandle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).ok()?;
        Some(String::from_utf16_lossy(&buf[..n as usize]))
    }
}

fn from_wide(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|c| *c == 0).unwrap_or(w.len())])
}

fn stem(exe: &str) -> String {
    let e = exe.to_lowercase();
    e.strip_suffix(".exe").map(str::to_string).unwrap_or(e)
}

fn is_webview(exe: &str) -> bool { exe.eq_ignore_ascii_case("msedgewebview2.exe") }

/// Apps de call e programas que repassam o microfone: mandar o som deles devolveria a voz de alguém.
fn is_call_app(exe: &str) -> bool {
    const PREFIX: [&str; 13] = ["discord", "whatsapp", "ms-teams", "skype", "telegram", "ts3client", "teamspeak", "webex", "facetime", "voicemeeter", "nvidia broadcast", "krisp", "jitsi"];
    const EXACT: [&str; 33] = [
        "teams", "msteams", "zoom", "cpthost", "slack", "signal", "vesktop", "legcord", "armcord", "webcord", "ripcord", "guilded",
        "ciscocollabhost", "atmgr", "lync", "viber", "mumble", "element", "messenger", "line", "ayugram", "gotomeeting",
        "goofcord", "equibop", "wechat", "weixin", "kakaotalk", "zalo", "wire", "ringcentral", "beeper", "ferdium", "rambox",
    ];
    let s = stem(exe);
    PREFIX.iter().any(|p| s.starts_with(p)) || EXACT.contains(&s.as_str())
}

/// Processos do Windows. O explorer é pai de quase tudo: a árvore dele seria o PC inteiro.
fn is_system(exe: &str) -> bool {
    ["", "[system process]", "system", "explorer", "svchost", "audiodg", "sihost", "shellexperiencehost", "rundll32", "dllhost", "runtimebroker", "applicationframehost"]
        .contains(&stem(exe).as_str())
}

fn is_self(exe: &str) -> bool {
    let me = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    stem(exe).starts_with("nitido") || stem(exe).starts_with("ruitano") || me.is_some_and(|m| m.eq_ignore_ascii_case(exe))
}

/// Nunca capturar, nem que o nome venha de um config.json editado à mão.
fn forbidden(exe: &str) -> bool { is_system(exe) || is_self(exe) || is_call_app(exe) }

/// Navegadores podem estar com uma call aberta (Meet, WhatsApp Web): a interface avisa do retorno.
pub fn is_browser(exe: &str) -> bool {
    ["chrome", "msedge", "firefox", "brave", "opera", "opera_gx", "vivaldi", "arc", "zen", "chromium", "librewolf", "waterfox", "thorium", "comet", "floorp"]
        .contains(&stem(exe).as_str())
}

/// Nome amigável (FileDescription, ou ProductName quando a descrição é um slogan). Fica em cache: ler o recurso toca o disco.
fn friendly_title(pid: u32, exe: &str) -> String {
    static CACHE: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
    let fallback = || exe.strip_suffix(".exe").or(exe.strip_suffix(".EXE")).unwrap_or(exe).to_string();
    let Some(path) = image_path(pid) else { return fallback() };
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(HashMap::new).entry(path).or_insert_with_key(|p| file_title(p, &stem(exe)).unwrap_or_else(fallback)).clone()
}

fn file_title(path: &str, stem: &str) -> Option<String> {
    unsafe {
        let path = HSTRING::from(path);
        let n = GetFileVersionInfoSizeW(&path, None);
        if n == 0 { return None; }
        let mut data = vec![0u32; n as usize / 4 + 1];
        GetFileVersionInfoW(&path, None, n, data.as_mut_ptr() as _).ok()?;
        let query = |sub: &str| {
            let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
            (VerQueryValueW(data.as_ptr() as _, &HSTRING::from(sub), &mut p, &mut len).as_bool() && !p.is_null() && len > 0).then_some((p, len as usize))
        };
        // Idiomas declarados no arquivo; depois, os mais comuns.
        let mut langs = vec![];
        if let Some((p, bytes)) = query("\\VarFileInfo\\Translation") {
            for k in std::slice::from_raw_parts(p as *const [u16; 2], bytes / 4) { langs.push(*k); }
        }
        langs.extend([[0x0409, 1200], [0x0409, 1252], [0, 1200]]);
        let text = |key: &str| langs.iter().find_map(|[l, c]| {
            let (p, len) = query(&format!("\\StringFileInfo\\{l:04x}{c:04x}\\{key}"))?;
            let s = from_wide(std::slice::from_raw_parts(p as *const u16, len)).trim().to_string();
            (!s.is_empty()).then_some(s)
        });
        // Ex.: stremio-shell-ng.exe tem descrição "Freedom to Stream" e produto "Stremio".
        let word = stem.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
        let named = |s: &String| s.to_lowercase().contains(word);
        let (desc, product) = (text("FileDescription"), text("ProductName"));
        if desc.as_ref().is_some_and(named) { return desc; }
        product.filter(named).or(desc)
    }
}

// ---------------------------------------------------------------- sessões de áudio

const IDLE: u8 = 0; // sessão parada
const ACTIVE: u8 = 1; // sessão aberta, talvez tocando silêncio
const AUDIBLE: u8 = 2; // com som neste instante

/// (pid, IDLE/ACTIVE/AUDIBLE) de cada sessão em todas as saídas ativas. Um aparelho com defeito não derruba os outros.
fn audio_sessions() -> Vec<(u32, u8)> {
    let mut out = vec![];
    unsafe {
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return out };
        let Ok(devs) = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else { return out };
        for i in 0..devs.GetCount().unwrap_or(0) {
            let _ = (|| -> windows::core::Result<()> {
                let list = devs.Item(i)?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?.GetSessionEnumerator()?;
                for k in 0..list.GetCount()? {
                    let Ok(c) = list.GetSession(k).and_then(|c| c.cast::<IAudioSessionControl2>()) else { continue };
                    let st = c.GetState().unwrap_or(AudioSessionStateExpired);
                    if c.IsSystemSoundsSession() == S_OK || st == AudioSessionStateExpired { continue; }
                    // Sessão de vários processos devolve AUDCLNT_S_NO_SINGLE_PROCESS com um PID válido.
                    let Ok(pid) = c.GetProcessId() else { continue };
                    if pid == 0 { continue; }
                    let peak = || c.cast::<IAudioMeterInformation>().and_then(|m| m.GetPeakValue()).unwrap_or(0.0);
                    out.push((pid, if st != AudioSessionStateActive { IDLE } else if peak() > 0.0 { AUDIBLE } else { ACTIVE }));
                }
                Ok(())
            })();
        }
    }
    out
}

/// (pid) de quem está gravando agora de um microfone. Só vale sessão ativa: o Discord fora de uma call não conta.
fn recorders(en: &IMMDeviceEnumerator, mic: &str) -> Vec<u32> {
    let mut out = vec![];
    unsafe {
        let _ = (|| -> windows::core::Result<()> {
            let list = open_device(en, mic)?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?.GetSessionEnumerator()?;
            for k in 0..list.GetCount()? {
                let Ok(c) = list.GetSession(k).and_then(|c| c.cast::<IAudioSessionControl2>()) else { continue };
                if c.GetState() != Ok(AudioSessionStateActive) { continue; }
                if let Ok(pid) = c.GetProcessId() { if pid != 0 { out.push(pid); } }
            }
            Ok(())
        })();
    }
    out
}

/// Quem ouve a voz tratada (`cable`) e que app de call ou navegador pega o microfone direto, sem passar pelo RUITANO.
/// Quem faz os dois conta como tratado. Custa alguns milissegundos; não chamar a cada quadro.
pub fn listeners(cable: &str, mics: &[Device]) -> Vec<Listener> {
    let _com = ComGuard::new();
    let Ok(en) = enumerator() else { return vec![] };
    let mut found: Vec<(u32, bool)> = recorders(&en, cable).into_iter().map(|p| (p, true)).collect();
    for m in mics { found.extend(recorders(&en, &m.id).into_iter().map(|p| (p, false))); }
    if found.is_empty() { return vec![]; }
    let procs = Procs::snapshot();
    let mut v: Vec<Listener> = vec![];
    for (pid, clean) in found {
        let root = procs.root(pid);
        let exe = procs.exe(root);
        if !counts(exe, clean) { continue; }
        let title = call_title(exe).unwrap_or_else(|| friendly_title(root, exe));
        if !v.iter().any(|l| l.title == title) { v.push(Listener { title, clean }); } // os tratados vêm primeiro
    }
    v.sort_by_cached_key(|l| (!l.clean, l.title.to_lowercase()));
    v
}
/// Gravar do microfone de verdade é normal para muita coisa; só avisa de quem costuma fazer call.
fn counts(exe: &str, clean: bool) -> bool {
    let relay = ["voicemeeter", "nvidia broadcast", "krisp"].iter().any(|p| stem(exe).starts_with(p));
    !is_system(exe) && !is_self(exe) && !is_webview(exe) && (clean || (is_call_app(exe) && !relay) || is_browser(exe))
}
/// Nomes que o arquivo do programa traz errados ("WhatsApp.Root").
fn call_title(exe: &str) -> Option<String> {
    let s = stem(exe);
    [("whatsapp", "WhatsApp"), ("ms-teams", "Microsoft Teams"), ("discord", "Discord")].iter().find(|(p, _)| s.starts_with(p)).map(|(_, t)| t.to_string())
}

/// Apps com sessão de áudio, um por executável, tocando primeiro. Pode ser chamada de qualquer
/// thread; custa alguns milissegundos, então a interface deve chamar só com a lista aberta.
pub fn list_apps() -> Vec<AppInfo> {
    let _com = ComGuard::new();
    let sessions = audio_sessions();
    let procs = Procs::snapshot();
    let risky = procs.risky();
    let mut apps: HashMap<String, AppInfo> = HashMap::new();
    for (pid, level) in sessions {
        let playing = level >= ACTIVE;
        let root = procs.root(pid);
        let exe = procs.exe(root);
        if forbidden(exe) || is_webview(exe) || risky.contains(&root) { continue; }
        let a = apps.entry(exe.to_lowercase()).or_insert_with(|| AppInfo { exe: exe.into(), title: friendly_title(root, exe), pid: root, playing });
        if playing && !a.playing { a.pid = root; a.playing = true; }
    }
    let mut v: Vec<_> = apps.into_values().collect();
    v.sort_by_cached_key(|a| (!a.playing, a.title.to_lowercase()));
    v
}

/// Programas com janela aberta: (nome do arquivo, título). Para ligar um perfil a um jogo.
pub fn windows_open() -> Vec<(String, String)> {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> windows::core::BOOL {
        let v = &mut *(l.0 as *mut Vec<u32>);
        let tool = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
        if IsWindowVisible(h).as_bool() && !tool && GetWindowTextLengthW(h) > 0 && GetWindow(h, GW_OWNER).is_err() {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid != 0 && !v.contains(&pid) { v.push(pid) }
        }
        true.into()
    }
    let mut pids: Vec<u32> = vec![];
    unsafe { let _ = EnumWindows(Some(each), LPARAM(&mut pids as *mut _ as isize)); }
    let mut v: Vec<(String, String)> = vec![];
    for pid in pids.into_iter().filter(|p| *p != std::process::id()) {
        let Some(exe) = image_path(pid).and_then(|p| p.rsplit(['\\', '/']).next().map(str::to_string)) else { continue };
        // peças do próprio Windows, que estão sempre abertas
        if ["explorer.exe", "applicationframehost.exe", "textinputhost.exe", "systemsettings.exe", "ruitano.exe"].contains(&exe.to_lowercase().as_str()) || v.iter().any(|x| x.0.eq_ignore_ascii_case(&exe)) { continue }
        let title = friendly_title(pid, &exe);
        v.push((exe, title));
    }
    v.sort_by_cached_key(|a| a.1.to_lowercase());
    v
}

/// Processo a capturar: a raiz do app ou o WebView2 dele. Com vários (ou várias instâncias), prefere o que está com
/// som; no empate fica no atual, para não ficar pulando entre calados.
fn find_target(exe: &str, current: Option<u32>) -> Option<u32> {
    if forbidden(exe) { return None; }
    choose(&Procs::snapshot(), exe, current, audio_sessions)
}
fn choose(procs: &Procs, exe: &str, current: Option<u32>, sessions: impl FnOnce() -> Vec<(u32, u8)>) -> Option<u32> {
    let mut roots: Vec<u32> = procs.0.iter().filter(|(_, p)| p.exe.eq_ignore_ascii_case(exe)).map(|(&pid, _)| procs.root(pid)).collect();
    roots.sort_unstable();
    roots.dedup();
    if !roots.is_empty() { let risky = procs.risky(); roots.retain(|r| !risky.contains(r) && !forbidden(procs.exe(*r))); }
    let mut parts: Vec<u32> = procs.0.iter().filter(|(_, p)| is_webview(&p.exe)).map(|(&pid, _)| pid).filter(|&pid| roots.contains(&procs.root(pid))).map(|pid| procs.part(pid)).collect();
    parts.extend(&roots);
    parts.sort_unstable();
    parts.dedup();
    if parts.len() < 2 { return parts.first().copied(); }
    let sessions = sessions();
    let level = |r: u32| sessions.iter().filter(|(pid, _)| procs.part(*pid) == r).map(|(_, l)| *l as i32).max().unwrap_or(-1);
    // Ninguém com som ainda: o WebView2, que é quem costuma tocar. Por último, o mais antigo.
    parts.into_iter().max_by_key(|&r| (level(r), Some(r) == current, is_webview(procs.exe(r)), std::cmp::Reverse(created(r).unwrap_or(u64::MAX))))
}

// ---------------------------------------------------------------- captura

/// Só a captura mais recente escreve em `state`: trocar de app cria a nova antes de soltar a velha.
static OWNER: AtomicUsize = AtomicUsize::new(0);

/// Captura o som de um app (e filhos) numa thread própria. Procura e reconecta sozinha quando o app
/// some e volta. Entrega mono 48 kHz f32, SEM volume aplicado. `Drop` para e espera a thread.
pub struct AppCapture { stop: Arc<OwnedHandle>, thread: Option<std::thread::JoinHandle<()>>, state: State }

#[derive(Clone, Copy)]
struct State { cell: &'static AtomicU32, id: usize }
impl State {
    fn set(self, v: u32) { if OWNER.load(Acquire) == self.id { self.cell.store(v, Relaxed); } }
}

impl AppCapture {
    /// `state` recebe os valores de Shared::app_state (1 procurando, 2 capturando, 3 erro; 0 ao soltar).
    /// `sink` roda na thread de captura: não pode bloquear nem alocar. Recebe blocos de até 480
    /// amostras; com o app parado pode não ser chamado (quem consome completa com silêncio).
    pub fn start(exe: &str, state: &'static AtomicU32, mut sink: Box<dyn FnMut(&[f32]) + Send>) -> Self {
        let state = State { cell: state, id: OWNER.fetch_add(1, AcqRel) + 1 };
        state.set(APP_SEARCHING);
        let stop = Arc::new(OwnedHandle(unsafe { CreateEventW(None, true, false, None) }.unwrap_or_default()));
        let (exe, stop2) = (exe.to_string(), stop.clone());
        let thread = std::thread::Builder::new().name("nitido-app".into()).spawn(move || run(&exe, state, stop2.0, &mut *sink)).ok();
        if thread.is_none() { state.set(APP_ERROR); }
        Self { stop, thread, state }
    }
}
impl Drop for AppCapture {
    fn drop(&mut self) {
        unsafe { let _ = SetEvent(self.stop.0); }
        if let Some(t) = self.thread.take() { let _ = t.join(); }
        self.state.set(APP_OFF);
    }
}

enum End { Stop, Lost }

fn run(exe: &str, state: State, stop: HANDLE, sink: &mut dyn FnMut(&[f32])) {
    let _com = ComGuard::new();
    let stopped = |ms| unsafe { WaitForSingleObject(stop, ms) } != WAIT_TIMEOUT;
    let mut fails = 0u32;
    while !stopped(0) {
        let Some(pid) = find_target(exe, None) else {
            state.set(APP_SEARCHING);
            fails = 0;
            if stopped(1000) { return; }
            continue;
        };
        match capture(exe, pid, state, stop, sink) {
            Ok(End::Stop) => return,
            Ok(End::Lost) => { fails = 0; state.set(APP_SEARCHING); if stopped(100) { return; } }
            // Pode ser só o app fechando no meio da ativação: a primeira falha não vira erro na tela.
            Err(_) => {
                fails += 1;
                state.set(if fails > 1 { APP_ERROR } else { APP_SEARCHING });
                if stopped((300 * fails).min(3000)) { return; }
            }
        }
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(Arc<OwnedHandle>);
impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _op: windows::core::Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        unsafe { SetEvent(self.0 .0) }
    }
}

/// Mesmo layout de um PROPVARIANT com VT_BLOB. O tipo do crate tentaria liberar o bloco no Drop.
#[repr(C)]
struct BlobVariant { vt: u16, reserved: [u16; 3], len: u32, data: *const AUDIOCLIENT_ACTIVATION_PARAMS }

fn activate(pid: u32, stop: HANDLE) -> windows::core::Result<Option<IAudioClient>> {
    const { assert!(size_of::<BlobVariant>() == size_of::<PROPVARIANT>()) };
    unsafe {
        let params = Box::new(AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS { TargetProcessId: pid, ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE },
            },
        });
        let var = Box::new(BlobVariant { vt: VT_BLOB.0, reserved: [0; 3], len: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32, data: &*params });
        let done = Arc::new(OwnedHandle(CreateEventW(None, true, false, None)?));
        let handler: IActivateAudioInterfaceCompletionHandler = Activated(done.clone()).into();
        let op = ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*var as *const BlobVariant as *const PROPVARIANT), &handler)?;
        let r = WaitForMultipleObjects(&[done.0, stop], false, 5000);
        if r != WAIT_OBJECT_0 {
            // Ainda em andamento: o Windows pode estar lendo os parâmetros, então não os libera.
            std::mem::forget((params, var));
            return if r == WAIT_TIMEOUT { Err(HRESULT::from_win32(WAIT_TIMEOUT.0).into()) } else { Ok(None) };
        }
        let (mut hr, mut unk) = (HRESULT(0), None);
        op.GetActivateResult(&mut hr, &mut unk)?;
        hr.ok()?;
        unk.ok_or_else(|| windows::core::Error::from(E_FAIL))?.cast().map(Some)
    }
}

struct Mmcss(Option<HANDLE>);
impl Mmcss {
    fn new() -> Self { Self(unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &mut 0) }.ok()) }
}
impl Drop for Mmcss {
    fn drop(&mut self) { if let Some(h) = self.0 { unsafe { let _ = AvRevertMmThreadCharacteristics(h); } } }
}

fn capture(exe: &str, pid: u32, state: State, stop: HANDLE, sink: &mut dyn FnMut(&[f32])) -> windows::core::Result<End> {
    /// Com o app calado, de quanto em quanto tempo conferir se é outra parte ou instância que está tocando.
    const RECHECK: Duration = Duration::from_secs(2);
    unsafe {
        // Avisa na hora quando o app fecha; o loopback sozinho só ficaria em silêncio.
        let process = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).ok().map(OwnedHandle);
        let Some(client) = activate(pid, stop)? else { return Ok(End::Stop) };
        let fmt = WAVEFORMATEX { wFormatTag: 3 /* IEEE float */, nChannels: 2, nSamplesPerSec: crate::SR as u32, nAvgBytesPerSec: crate::SR as u32 * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
        let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200_000, 0, &fmt, None)?;
        let ready = OwnedHandle(CreateEventW(None, false, false, None)?);
        client.SetEventHandle(ready.0)?;
        let cap: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        state.set(APP_CAPTURING);
        let _prio = Mmcss::new();
        let handles = [stop, ready.0, process.as_ref().map_or(stop, |p| p.0)];
        let handles = &handles[..if process.is_some() { 3 } else { 2 }];
        let mut mono = [0f32; crate::HOP];
        let mut quiet_since = Instant::now();
        let end = 'main: loop {
            let r = WaitForMultipleObjects(handles, false, RECHECK.as_millis() as u32).0;
            if r == WAIT_OBJECT_0.0 { break End::Stop; }
            if r == WAIT_OBJECT_0.0 + 2 { break End::Lost; }
            if r == WAIT_FAILED.0 { return Err(windows::core::Error::from_thread()); }
            let mut loud = false;
            while r == WAIT_OBJECT_0.0 + 1 {
                let (mut p, mut n, mut fl) = (std::ptr::null_mut(), 0u32, 0u32);
                cap.GetBuffer(&mut p, &mut n, &mut fl, None, None)?;
                if n == 0 { break; } // AUDCLNT_S_BUFFER_EMPTY
                let silent = fl & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || p.is_null();
                let mut left = n as usize;
                let mut src = p as *const [f32; 2];
                while left > 0 {
                    let k = left.min(mono.len());
                    if silent {
                        mono[..k].fill(0.0);
                    } else {
                        for (o, s) in mono[..k].iter_mut().zip(std::slice::from_raw_parts(src, k)) {
                            *o = 0.5 * (s[0] + s[1]);
                            loud |= *o != 0.0;
                        }
                        src = src.add(k);
                    }
                    sink(&mono[..k]);
                    left -= k;
                }
                cap.ReleaseBuffer(n)?;
            }
            if loud { quiet_since = Instant::now(); }
            else if quiet_since.elapsed() >= RECHECK {
                // Só em silêncio: aqui pode alocar, não há som para perder.
                if find_target(exe, Some(pid)) != Some(pid) { break 'main End::Lost; }
                quiet_since = Instant::now();
            }
        };
        let _ = client.Stop();
        Ok(end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn procs(v: &[(u32, u32, &str)]) -> Procs {
        Procs(v.iter().map(|&(pid, parent, exe)| (pid, Proc { parent, exe: exe.into() })).collect())
    }
    // PIDs não múltiplos de 4 não existem no Windows: `created` devolve None e vale só a árvore.
    #[test]
    fn raiz_do_app() {
        let p = procs(&[(1001, 0, "explorer.exe"), (1003, 1001, "chrome.exe"), (1005, 1003, "Chrome.exe"), (1007, 1005, "chrome.exe"),
            (1009, 1001, "WhatsApp.Root.exe"), (1011, 1009, "msedgewebview2.exe"), (1013, 1011, "msedgewebview2.exe"),
            (1015, 9999, "msedgewebview2.exe"), (1017, 1019, "a.exe"), (1019, 1017, "a.exe")]);
        assert_eq!(p.root(1007), 1003);
        assert_eq!(p.root(1013), 1009);
        assert_eq!(p.root(1015), 1015);
        p.root(1017); // ciclo não trava
        assert!(p.ancestors(1017).len() < 100);
        assert_eq!(p.ancestors(1007), [1005, 1003, 1001]);
    }
    #[test]
    fn webview_e_o_alvo() {
        let p = procs(&[(1001, 0, "explorer.exe"), (1003, 1001, "grind.exe"), (1005, 1003, "msedgewebview2.exe"), (1007, 1005, "msedgewebview2.exe"),
            (1009, 1001, "outro.exe"), (1011, 1009, "msedgewebview2.exe"), (1013, 1001, "vlc.exe"), (1015, 1001, "vlc.exe"), (1021, 1001, "WhatsApp.Root.exe"), (1023, 1021, "msedgewebview2.exe")]);
        let go = |exe, cur, s: &[(u32, u8)]| choose(&p, exe, cur, || s.to_vec());
        assert_eq!(go("grind.exe", None, &[(1007, AUDIBLE)]), Some(1005), "o som sai do WebView2");
        assert_eq!(go("grind.exe", None, &[]), Some(1005), "ainda calado");
        assert_eq!(go("grind.exe", Some(1005), &[(1003, AUDIBLE), (1007, IDLE)]), Some(1003), "o proprio app toca");
        assert_eq!(go("grind.exe", Some(1003), &[(1003, ACTIVE), (1007, ACTIVE)]), Some(1003), "empate nao pula");
        assert_eq!(go("grind.exe", None, &[(1011, AUDIBLE)]), Some(1005), "WebView2 de outro app nao conta");
        assert_eq!(go("vlc.exe", None, &[(1015, AUDIBLE)]), Some(1015), "varias instancias");
        assert_eq!(go("WhatsApp.Root.exe", None, &[(1023, AUDIBLE)]), None, "app de call nunca");
    }
    #[test]
    fn quem_conta_como_ouvinte() {
        for e in ["Discord.exe", "chrome.exe", "obs64.exe", "GravadorDeSom.exe"] { assert!(counts(e, true), "{e}"); }
        for e in ["Discord.exe", "WhatsApp.Root.exe", "msedge.exe"] { assert!(counts(e, false), "{e}"); }
        // gravar direto do microfone é normal para estes; e o RUITANO nunca ouve a si mesmo
        for e in ["obs64.exe", "NVIDIA Broadcast.exe", "voicemeeter8x64.exe", "Ruitano.exe", "svchost.exe"] { assert!(!counts(e, false), "{e}"); }
        assert!(!counts("Ruitano.exe", true) && !counts("audiodg.exe", true));
        assert_eq!(call_title("WhatsApp.Root.exe").as_deref(), Some("WhatsApp"));
    }
    /// Grava do microfone virtual (só escuta) e confere que a lista do Windows mostra este processo, e só enquanto grava.
    #[test]
    #[ignore = "usa o VB-CABLE de verdade"]
    fn hw_quem_ouve() {
        let _com = ComGuard::new();
        let cable = cable_info();
        assert!(cable.installed);
        let mics = list_mics();
        let t = Instant::now();
        println!("ouvindo agora: {:?} em {:?}", listeners(&cable.mic_id, &mics), t.elapsed());
        let en = enumerator().unwrap();
        let me = || recorders(&en, &cable.mic_id).contains(&std::process::id());
        assert!(!me());
        unsafe {
            let c: IAudioClient = open_device(&en, &cable.mic_id).unwrap().Activate(CLSCTX_ALL, None).unwrap();
            let f = c.GetMixFormat().unwrap();
            c.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, f, None).unwrap();
            c.Start().unwrap();
            std::thread::sleep(Duration::from_millis(200));
            assert!(me(), "gravando");
            c.Stop().unwrap();
            std::thread::sleep(Duration::from_millis(200));
            assert!(!me(), "parou");
        }
    }
    #[test]
    fn classificacao() {
        for e in ["Discord.exe", "DiscordCanary.exe", "WhatsApp.Root.exe", "ms-teams.exe", "Zoom.exe", "slack.exe", "Telegram.exe"] { assert!(is_call_app(e), "{e}"); }
        for e in ["Spotify.exe", "chrome.exe", "vlc.exe", "ZoomIt64.exe", "Linear.exe"] { assert!(!is_call_app(e), "{e}"); }
        assert!(is_browser("Chrome.EXE") && !is_browser("Spotify.exe"));
        assert!(is_self("Nitido-final.exe") && is_self("Ruitano.exe") && !is_self("Spotify.exe") && is_system("explorer.exe"));
        for e in ["explorer.exe", "Discord.exe", "nitido.exe", "voicemeeter8x64.exe"] { assert!(find_target(e, None).is_none(), "{e}"); }
    }
    /// `ALVOS=pid,app.exe`: nível que chega de cada um ao mesmo tempo. Só lê o nível.
    #[test]
    #[ignore = "usa o som do PC"]
    fn hw_nivel_por_processo() {
        let pids: Vec<u32> = std::env::var("ALVOS").unwrap_or_default().split(',').filter_map(|v| v.trim().parse().ok().or_else(|| find_target(v.trim(), None))).collect();
        let ts: Vec<_> = pids.into_iter().map(|pid| std::thread::spawn(move || {
            let _com = ComGuard::new();
            static CELL: AtomicU32 = AtomicU32::new(0);
            let stop = Arc::new(OwnedHandle(unsafe { CreateEventW(None, true, false, None) }.unwrap()));
            let s2 = stop.clone();
            let timer = std::thread::spawn(move || { std::thread::sleep(Duration::from_secs(8)); unsafe { let _ = SetEvent(s2.0); } });
            let (mut peak, mut n) = (0f32, 0usize);
            let r = capture("teste.exe", pid, State { cell: &CELL, id: usize::MAX }, stop.0, &mut |b| { n += b.len(); peak = b.iter().fold(peak, |m, v| m.max(v.abs())); });
            let _ = timer.join();
            println!("pid {pid}: pico {peak:.4}, amostras {n}, {:?}", r.err());
        })).collect();
        let _com = ComGuard::new();
        for _ in 0..6 { println!("sessoes com som: {:?}", audio_sessions().iter().filter(|s| s.1 > IDLE).collect::<Vec<_>>()); std::thread::sleep(Duration::from_secs(1)); }
        for t in ts { t.join().unwrap(); }
    }
}
