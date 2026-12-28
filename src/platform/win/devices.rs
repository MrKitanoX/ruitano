//! Enumeração de microfones e do microfone virtual (o "Nítido" próprio primeiro, depois VB-CABLE).
//! Nunca muda dispositivo padrão nem volume. A única escrita é o nome do cabo, a pedido do usuário (`rename_cable`).
use super::*;
use windows::core::{Result, GUID, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{PropVariantToStringAlloc, PROPVARIANT};
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_MULTI_SZ};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

/// COM (MTA) nesta thread enquanto o valor existir. Se a thread já for STA (janela), usa o que há.
pub(super) struct Com(bool);
impl Com {
    pub fn new() -> Self { Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok()) }
}
impl Drop for Com {
    fn drop(&mut self) { if self.0 { unsafe { CoUninitialize() } } }
}

pub(super) fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn take(p: PWSTR) -> String {
    unsafe {
        let s = if p.is_null() { String::new() } else { p.to_string().unwrap_or_default() };
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

const fn key(g: u128, pid: u32) -> PROPERTYKEY { PROPERTYKEY { fmtid: GUID::from_u128(g), pid } }
const K_NAME: PROPERTYKEY = key(0xa45c254e_df1c_4efd_8020_67d146a850e0, 14); // "Microfone (USB Audio)"
const K_LABEL: PROPERTYKEY = key(0xa45c254e_df1c_4efd_8020_67d146a850e0, 2); // "Microfone", a parte que o usuário renomeia
const K_ENUMERATOR: PROPERTYKEY = key(0xa45c254e_df1c_4efd_8020_67d146a850e0, 24); // USB, HDAUDIO, ROOT...
const K_ADAPTER: PROPERTYKEY = key(0xb3f8fa53_0004_438e_9003_51a46e139bfc, 6); // nome do driver; o usuário não renomeia
const K_DEVNODE: PROPERTYKEY = key(0xb3f8fa53_0004_438e_9003_51a46e139bfc, 2); // "{1}.ROOT\MEDIA\0000"
const K_FORM: PROPERTYKEY = key(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e, 0);

fn prop(s: &IPropertyStore, k: &PROPERTYKEY) -> String {
    unsafe { s.GetValue(k).and_then(|v| PropVariantToStringAlloc(&v)).map(take).unwrap_or_default() }
}

/// Minúsculas e sem acentos, para comparar nomes.
fn fold(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).filter(|c| !('\u{300}'..='\u{36f}').contains(c)).map(|c| match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' => 'a', 'é' | 'è' | 'ê' | 'ë' => 'e', 'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o', 'ú' | 'ù' | 'û' | 'ü' => 'u', 'ç' => 'c', c => c,
    }).collect()
}

/// HardwareID do driver dono do dispositivo (o usuário pode renomear o dispositivo, mas não isto).
fn hardware_id(devnode: &str) -> String {
    let path = devnode.split_once('.').map_or(devnode, |x| x.1);
    if path.is_empty() { return String::new() }
    let mut b = [0u16; 512];
    let mut n = std::mem::size_of_val(&b) as u32;
    let sub = HSTRING::from(format!("SYSTEM\\CurrentControlSet\\Enum\\{path}"));
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &sub, windows::core::w!("HardwareID"), RRF_RT_REG_MULTI_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)) };
    if r.is_err() { return String::new() }
    fold(&String::from_utf16_lossy(&b[..(n as usize / 2).min(b.len())]).replace('\0', ";"))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind { Real, Own, VbCable, OtherVirtual }

#[derive(Clone, Debug)]
struct Endpoint { id: String, name: String, node: String, form: u32, kind: Kind, wireless: bool }

/// Tudo em `fold`. `hw` vem do driver; os nomes são a segunda pista.
fn classify(name: &str, adapter: &str, bus: &str, hw: &str) -> Kind {
    if hw.contains("nitido") || adapter.contains("nitido") || name.starts_with("nitido entrada") || name.starts_with("nitido microfone") { return Kind::Own }
    if hw.contains("vbaudiovac") || adapter.contains("vb-audio virtual cable") || adapter.contains("vb-audio cable") || name.starts_with("cable input") || name.starts_with("cable output") { return Kind::VbCable }
    // Dispositivos de áudio criados por software ficam no enumerador ROOT; os físicos em USB, HDAUDIO, BTH*, INTELAUDIO...
    const NOMES: [&str; 14] = ["stereo mix", "stereomix", "mixagem estereo", "mezcla estereo", "mixage stereo", "what u hear", "wave out mix", "voicemeeter", "vb-audio", "nvidia broadcast", "virtual cable", "virtual microphone", "krisp", "voicemod"];
    if bus == "root" || NOMES.iter().any(|n| name.contains(n) || adapter.contains(n)) { return Kind::OtherVirtual }
    Kind::Real
}

fn endpoints(en: &IMMDeviceEnumerator, flow: EDataFlow) -> Result<Vec<Endpoint>> { endpoints_in(en, flow, DEVICE_STATE_ACTIVE) }
fn endpoints_in(en: &IMMDeviceEnumerator, flow: EDataFlow, state: DEVICE_STATE) -> Result<Vec<Endpoint>> {
    unsafe {
        let c = en.EnumAudioEndpoints(flow, state)?;
        let mut v = Vec::new();
        for i in 0..c.GetCount()? {
            // Um dispositivo pode sumir no meio da enumeração: pula só ele.
            let Ok(d) = c.Item(i) else { continue };
            let (Ok(id), Ok(s)) = (d.GetId().map(take), d.OpenPropertyStore(STGM_READ)) else { continue };
            let (name, node) = (prop(&s, &K_NAME), prop(&s, &K_DEVNODE));
            let (bus, adapter) = (fold(&prop(&s, &K_ENUMERATOR)), fold(&prop(&s, &K_ADAPTER)));
            let hw = if bus == "root" { hardware_id(&node) } else { String::new() };
            let kind = classify(&fold(&name), &adapter, &bus, &hw);
            v.push(Endpoint { wireless: bus.starts_with("bth"), id, name, node, form: prop(&s, &K_FORM).parse().unwrap_or(10), kind });
        }
        Ok(v)
    }
}

pub(super) fn default_id(en: &IMMDeviceEnumerator, flow: EDataFlow, role: ERole) -> Option<String> {
    unsafe { en.GetDefaultAudioEndpoint(flow, role).ok()?.GetId().ok().map(take) }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Cable { pub render_id: String, pub mic_id: String, pub mic_name: String }

#[derive(Clone, Debug, Default)]
pub(super) struct Snapshot { pub mics: Vec<Device>, pub cable: Option<Cable>, pub default_render: Option<String> }

/// Começo dos nomes que `rename_cable` dá, já em `fold`.
const OURS: &str = "ruitano";

/// Nomes (saída, microfone) do VB-CABLE. O Windows mostra o do driver entre parênteses depois deles.
/// `now` = nome atual, de onde sai se é o cabo comum ou o A/B/C/D.
fn cable_names(now: &str, ours: bool) -> (String, String) {
    if ours { return ("RUITANO Entrada".into(), "RUITANO Microfone".into()) }
    let f = fold(now);
    let c = f.split_once("vb-audio cable ").and_then(|x| x.1.chars().next()).map_or("CABLE".into(), |c| format!("CABLE-{}", c.to_ascii_uppercase()));
    (format!("{c} Input"), format!("{c} Output"))
}

/// Texto do tipo VT_LPWSTR. O `PROPVARIANT::from(&str)` da biblioteca faz um BSTR: o Windows grava, mas
/// passa a mostrar o dispositivo sem nome nenhum (visto no PC do usuário).
fn wide_text(s: &str) -> Result<PROPVARIANT> {
    let w: Vec<u16> = s.encode_utf16().chain([0]).collect();
    unsafe {
        let p = CoTaskMemAlloc(w.len() * 2) as *mut u16;
        if p.is_null() { return Err(windows::Win32::Foundation::E_OUTOFMEMORY.into()) }
        std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
        let mut v = PROPVARIANT::default();
        // o PROPVARIANT libera a memória sozinho ao sair de cena
        let i = &mut *v.Anonymous.Anonymous;
        i.vt = VT_LPWSTR;
        i.Anonymous.pwszVal = PWSTR(p);
        Ok(v)
    }
}

/// Só o nome que aparece para o usuário: o driver, o padrão do Windows e quem já usa o cabo ficam como estão.
fn set_name(en: &IMMDeviceEnumerator, id: &str, name: &str) -> Result<()> {
    unsafe {
        let s = open_device(en, id)?.OpenPropertyStore(STGM_READWRITE)?;
        s.SetValue(&K_LABEL, &wide_text(name)?)?;
        s.Commit()
    }
}

/// Troca o nome do VB-CABLE no Windows inteiro para RUITANO, ou volta ao original. Se só um dos dois lados
/// der certo, desfaz: metade renomeado confunde mais do que ajuda.
pub fn rename_cable(ours: bool) -> bool {
    let _c = Com::new();
    let go = || -> Result<bool> {
        let en = enumerator()?;
        let (r, c) = (endpoints(&en, eRender)?, endpoints(&en, eCapture)?);
        let Some(k) = pick_cable(&r, &c) else { return Ok(false) };
        if !r.iter().any(|e| e.id == k.render_id && e.kind == Kind::VbCable) { return Ok(false) }
        let ((a, b), (old, _)) = (cable_names(&k.mic_name, ours), cable_names(&k.mic_name, !ours));
        set_name(&en, &k.render_id, &a)?;
        set_name(&en, &k.mic_id, &b).inspect_err(|_| { let _ = set_name(&en, &k.render_id, &old); })?;
        Ok(true)
    };
    go().unwrap_or(false)
}

/// Volume do microfone no Windows, em dB. Só a pedido da pessoa, por um botão.
fn mic_volume(id: Option<&str>) -> Result<windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume> {
    let en = enumerator()?;
    let id = match id { Some(i) => i.to_string(), None => scan(&en)?.mics.into_iter().find(|m| m.is_default).map(|m| m.id).ok_or(windows::Win32::Foundation::E_FAIL)? };
    unsafe { open_device(&en, &id)?.Activate(CLSCTX_ALL, None) }
}
/// Move o volume do microfone `db` para cima ou para baixo, dentro do que ele aceita. Devolve quanto andou de verdade:
/// é o que desfaz.
pub fn mic_volume_step(id: Option<&str>, db: f32) -> Option<f32> {
    let _c = Com::new();
    let go = || -> Result<f32> { unsafe {
        let v = mic_volume(id)?;
        let (mut lo, mut hi, mut step) = (0f32, 0f32, 0f32);
        v.GetVolumeRange(&mut lo, &mut hi, &mut step)?;
        let was = v.GetMasterVolumeLevel()?;
        v.SetMasterVolumeLevel((was + db).clamp(lo.max(was.min(-30.)), hi), std::ptr::null())?;
        Ok(v.GetMasterVolumeLevel()? - was)
    } };
    go().ok().filter(|d| d.abs() > 0.2)
}

/// Cabo utilizável = saída E microfone ativos do mesmo driver.
fn pick_cable(render: &[Endpoint], capture: &[Endpoint]) -> Option<Cable> {
    let mut best: Option<(u32, Cable)> = None;
    for r in render.iter().filter(|r| matches!(r.kind, Kind::Own | Kind::VbCable)) {
        let same = |c: &&Endpoint| c.kind == r.kind && c.node == r.node;
        let mic = capture.iter().find(same).or_else(|| capture.iter().find(|c| r.kind == Kind::Own && c.kind == Kind::Own));
        let Some(m) = mic else { continue };
        let f = fold(&r.name);
        let rank = match r.kind {
            Kind::Own => !f.starts_with("nitido entrada") as u32,
            _ if f.starts_with(OURS) => 9,
            _ if f.starts_with("cable input") => 10, // e não "CABLE In 16 Ch" nem os cabos A/B
            _ if f.contains("16ch") || f.contains("16 ch") => 12,
            _ => 11,
        };
        if best.as_ref().is_none_or(|b| rank < b.0) { best = Some((rank, Cable { render_id: r.id.clone(), mic_id: m.id.clone(), mic_name: m.name.clone() })) }
    }
    best.map(|b| b.1)
}

/// Microfones reais; `is_default` marca o que o motor usa quando nenhum foi escolhido. É o padrão do
/// Windows, salvo se ele for um cabo/microfone virtual: aí vale o de comunicações ou o melhor real.
fn pick_mics(capture: &[Endpoint], defaults: [Option<String>; 2]) -> Vec<Device> {
    let real: Vec<_> = capture.iter().filter(|e| e.kind == Kind::Real).collect();
    let by_id = |id: &Option<String>| real.iter().position(|e| Some(&e.id) == id.as_ref());
    // EndpointFormFactor: 4 = microfone, 5 = headset, 6 = handset.
    let def = by_id(&defaults[0]).or_else(|| by_id(&defaults[1])).or_else(|| real.iter().position(|e| (4..=6).contains(&e.form))).unwrap_or(0);
    real.iter().enumerate().map(|(i, e)| Device { id: e.id.clone(), name: e.name.clone(), is_default: i == def, wireless: e.wireless }).collect()
}

/// Cabo instalado que não funciona porque alguém desativou um dos lados no Windows: (nome, é a saída?).
/// `on` = ativos, `off` = desativados; cada par é (saídas, microfones).
fn disabled_side(on: [&[Endpoint]; 2], off: [&[Endpoint]; 2]) -> Option<(String, bool)> {
    if pick_cable(on[0], on[1]).is_some() { return None }
    let c = pick_cable(&[on[0], off[0]].concat(), &[on[1], off[1]].concat())?;
    let find = |l: &[Endpoint], id: &str| l.iter().find(|e| e.id == id).map(|e| e.name.split(" (").next().unwrap_or("").to_string());
    find(off[0], &c.render_id).map(|n| (n, true)).or_else(|| find(off[1], &c.mic_id).map(|n| (n, false)))
}
fn find_disabled(en: &IMMDeviceEnumerator) -> Option<(String, bool)> {
    let l = |flow, st| endpoints_in(en, flow, st).ok();
    let (a, b) = (DEVICE_STATE_ACTIVE, DEVICE_STATE_DISABLED);
    disabled_side([&l(eRender, a)?, &l(eCapture, a)?], [&l(eRender, b)?, &l(eCapture, b)?])
}

pub(super) fn scan(en: &IMMDeviceEnumerator) -> Result<Snapshot> {
    let (r, c) = (endpoints(en, eRender)?, endpoints(en, eCapture)?);
    Ok(Snapshot {
        mics: pick_mics(&c, [default_id(en, eCapture, eConsole), default_id(en, eCapture, eCommunications)]),
        cable: pick_cable(&r, &c),
        default_render: default_id(en, eRender, eConsole),
    })
}

pub(super) fn open_device(en: &IMMDeviceEnumerator, id: &str) -> Result<IMMDevice> {
    let h = HSTRING::from(id);
    unsafe { en.GetDevice(PCWSTR(h.as_ptr())) }
}

/// Alguns ms de trabalho: a janela não deve chamar a cada quadro.
pub fn list_mics() -> Vec<Device> {
    let _c = Com::new();
    enumerator().and_then(|e| scan(&e)).map(|s| s.mics).unwrap_or_default()
}

pub fn cable_info() -> CableInfo {
    let _c = Com::new();
    let none = CableInfo { installed: false, mic_id: String::new(), mic_name: String::new(), is_default_output: false, only_comm: false, renamed: None, off: None };
    let Ok(en) = enumerator() else { return none };
    let Some(c) = scan(&en).ok().and_then(|s| s.cable) else { return CableInfo { off: find_disabled(&en), ..none } };
    let f = fold(&c.mic_name);
    let renamed = (!f.contains("nitido")).then(|| f.starts_with(OURS));
    let id = Some(c.render_id);
    // O padrão de comunicações também conta: a voz dos outros iria para o cabo e voltaria para a call.
    let is = |r| default_id(&en, eRender, r) == id;
    let (main, comm) = (is(eConsole) || is(eMultimedia), is(eCommunications));
    CableInfo { installed: true, mic_id: c.mic_id, mic_name: c.mic_name, is_default_output: main || comm, only_comm: comm && !main, renamed, off: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ep(id: &str, name: &str, node: &str, form: u32, bus: &str, hw: &str) -> Endpoint {
        let ad = name.split_once('(').map_or("", |x| x.1).trim_end_matches(')');
        Endpoint { wireless: bus.starts_with("bth"), id: id.into(), name: name.into(), node: node.into(), form, kind: classify(&fold(name), &fold(ad), bus, hw) }
    }
    #[test]
    fn classifica() {
        let k = |n, bus, hw| ep("x", n, "", 4, bus, hw).kind;
        assert_eq!(k("Microfone (MCHOSE V9 PRO)", "usb", ""), Kind::Real);
        assert_eq!(k("Mic (7.1 Virtual Surround Headset)", "usb", ""), Kind::Real);
        assert_eq!(k("Mixagem estéreo (Realtek(R) Audio)", "hdaudio", ""), Kind::OtherVirtual);
        assert_eq!(k("Microphone (NVIDIA Broadcast)", "root", ""), Kind::OtherVirtual);
        assert_eq!(k("Microfone Nitido (I\u{301})", "root", "root\\nitidoaudio;"), Kind::Own);
        assert_eq!(k("Ni\u{301}tido Microfone (X)", "root", ""), Kind::Own);
        assert_eq!(k("Nítido Entrada (Nítido)", "root", ""), Kind::Own);
        assert_eq!(k("Renomeado (Qualquer)", "root", "vbaudiovacwdm;"), Kind::VbCable);
        assert_eq!(k("VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)", "root", "vbaudiovmvaiowdm;"), Kind::OtherVirtual);
    }
    #[test]
    fn cabo_desativado() {
        let (r, m) = (ep("r", "RUITANO Entrada (VB-Audio Virtual Cable)", "v", 1, "root", ""), ep("m", "RUITANO Microfone (VB-Audio Virtual Cable)", "v", 4, "root", ""));
        let (r, m) = (std::slice::from_ref(&r), std::slice::from_ref(&m));
        assert_eq!(disabled_side([r, m], [&[], &[]]), None);
        assert_eq!(disabled_side([&[], m], [r, &[]]), Some(("RUITANO Entrada".into(), true)));
        assert_eq!(disabled_side([r, &[]], [&[], m]), Some(("RUITANO Microfone".into(), false)));
        assert_eq!(disabled_side([&[], &[]], [r, m]), Some(("RUITANO Entrada".into(), true)));
        assert_eq!(disabled_side([&[], &[]], [&[], &[]]), None, "sem cabo: falta instalar");
        let mic = ep("x", "Mixagem estéreo (Realtek(R) Audio)", "h", 4, "hdaudio", "");
        assert_eq!(disabled_side([&[], &[]], [&[], &[mic]]), None);
    }
    /// Só lê a lista de dispositivos deste PC.
    #[test]
    #[ignore = "depende do PC"]
    fn cabo_deste_pc() { println!("{:?}", cable_info()); }
    #[test]
    fn prefere_o_proprio() {
        let vb = [ep("r16", "CABLE In 16 Ch (VB-Audio Virtual Cable)", "v", 1, "root", ""), ep("rv", "CABLE Input (VB-Audio Virtual Cable)", "v", 1, "root", "")];
        let vbm = ep("cv", "CABLE Output (VB-Audio Virtual Cable)", "v", 4, "root", "");
        let (or, om) = (ep("ro", "Nítido Entrada (Nítido)", "n", 1, "root", ""), ep("co", "Nítido Microfone (Nítido)", "n", 4, "root", ""));
        assert_eq!(pick_cable(&vb, &[vbm.clone()]).unwrap().render_id, "rv");
        assert_eq!(pick_cable(&vb, &[]), None);
        let mut all = vb.to_vec(); all.push(or);
        let c = pick_cable(&all, &[vbm.clone(), om.clone()]).unwrap();
        assert_eq!((c.render_id.as_str(), c.mic_name.as_str()), ("ro", "Nítido Microfone (Nítido)"));
        assert_eq!(pick_cable(&all, &[vbm.clone()]).unwrap().render_id, "rv"); // microfone próprio desativado
        // O microfone virtual virou o padrão do Windows: usa um real, preferindo form factor de microfone.
        let m = pick_mics(&[om, vbm, ep("spdif", "Interface digital (USB)", "", 7, "usb", ""), ep("m", "Microfone (USB)", "", 4, "usb", "")], [Some("co".into()), Some("cv".into())]);
        assert_eq!(m.iter().map(|d| (d.id.as_str(), d.is_default)).collect::<Vec<_>>(), [("spdif", false), ("m", true)]);
    }
    #[test]
    fn cabo_renomeado() {
        let r = [ep("r16", "CABLE In 16ch (VB-Audio Virtual Cable)", "v", 1, "root", ""), ep("rv", "RUITANO Entrada (VB-Audio Virtual Cable)", "v", 1, "root", "")];
        let m = ep("cv", "RUITANO Microfone (VB-Audio Virtual Cable)", "v", 4, "root", "");
        assert_eq!(m.kind, Kind::VbCable); // nunca vira microfone de entrada
        assert_eq!(pick_cable(&r, &[m.clone()]).unwrap().render_id, "rv");
        // renomeado à mão para outra coisa: ainda não o de 16 canais
        let r = [r[0].clone(), ep("rv", "Minha voz (VB-Audio Virtual Cable)", "v", 1, "root", "")];
        assert_eq!(pick_cable(&r, &[m]).unwrap().render_id, "rv");
        assert_eq!(cable_names("RUITANO Microfone (VB-Audio Virtual Cable)", false), ("CABLE Input".into(), "CABLE Output".into()));
        assert_eq!(cable_names("RUITANO Microfone (VB-Audio Cable A)", false).1, "CABLE-A Output");
    }
    /// Cabo de verdade. Regrava os nomes que já estão lá; com NITIDO_RENOMEIA=1 troca, confere e devolve.
    #[test]
    #[ignore = "mexe no nome do cabo real"]
    fn hw_renomeia() {
        let _c = Com::new();
        let en = enumerator().unwrap();
        let k = scan(&en).unwrap().cable.expect("sem cabo");
        let label = |id: &str| prop(&unsafe { open_device(&en, id).unwrap().OpenPropertyStore(STGM_READ).unwrap() }, &K_LABEL);
        let was = [(k.render_id.clone(), label(&k.render_id)), (k.mic_id.clone(), label(&k.mic_id))];
        let full = |id: &str| prop(&unsafe { open_device(&en, id).unwrap().OpenPropertyStore(STGM_READ).unwrap() }, &K_NAME);
        println!("antes {was:?}");
        for (id, n) in &was { println!("regravar o mesmo nome: {:?}", set_name(&en, id, n)); assert_eq!(&label(id), n); assert!(full(id).starts_with(&format!("{n} (")), "nome completo: {:?}", full(id)); }
        if std::env::var("NITIDO_RENOMEIA").as_deref() != Ok("1") { return }
        let ok = rename_cable(true);
        let (seen, same) = (cable_info(), scan(&en).unwrap().cable.unwrap());
        for (id, n) in &was { set_name(&en, id, n).unwrap(); }
        println!("trocou {ok}: {seen:?}\ndevolvido: {:?}", cable_info());
        assert!(ok && seen.renamed == Some(true) && same.render_id == k.render_id && same.mic_id == k.mic_id && seen.mic_name.starts_with("RUITANO Microfone ("));
        assert!(was.iter().all(|(id, n)| &label(id) == n && full(id).starts_with(&format!("{n} ("))));
    }
    #[test]
    fn hw_lista_real() {
        let t = std::time::Instant::now();
        let m = list_mics();
        println!("{m:#?}\n{:?} em {:?}", cable_info(), t.elapsed());
        assert!(m.iter().filter(|d| d.is_default).count() <= 1);
        assert!(m.iter().all(|d| !fold(&d.name).contains("mixagem")));
    }
}
