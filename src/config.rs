use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
pub const VOICE_MIN: f32 = 0.5;
pub const VOICE_MAX: f32 = 4.0;
/// Persistido em %APPDATA%\Nitido\config.json. So a UI/bandeja grava; o motor rele quando
/// `Shared::config_gen` muda.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Volume da voz filtrada, VOICE_MIN..=VOICE_MAX. 1 = como sai do filtro; acima disso, quao perto de uma voz
    /// alta de call ela fica (ver `dsp::mix::Volume`).
    pub voice_volume: f32,
    /// mantem a voz sempre na mesma altura; `voice_volume` espera guardado
    pub auto_volume: bool,
    /// apertar para falar: o microfone so abre com a tecla `sons::Board::talk` apertada
    pub push_talk: bool,
    /// o efeito "Minha voz": tom (semitons), corpo (-10..=10), tremor, rouquidao e eco (0..=1)
    pub my_voice: [f32; 5],
    pub enabled: bool,
    /// identificador em `timbre::PRESETS`, e os tres controles em dB (o preset os preenche, a pessoa ajusta)
    pub tone: String,
    pub tone_low: f32,
    pub tone_clear: f32,
    pub tone_air: f32,
    /// None = microfone padrao do Windows (nunca um cabo virtual).
    pub mic_id: Option<String>,
    pub intensity: f32, // 0..=1
    pub echo_cancel: bool,
    pub app_audio: bool,
    /// Nome do executavel (ex.: "Spotify.exe"); o PID muda, o nome nao.
    pub app_exe: Option<String>,
    pub app_volume: f32, // 0..=2
    pub autostart: bool,
    /// identificador em `EFFECTS`: o ultimo escolhido, para o atalho poder religar
    pub effect: String,
    pub effect_on: bool,
    pub effect_amount: f32, // 0..=1
    pub duck: bool,
    /// o efeito da voz vale tambem para os sons e o aplicativo transmitidos
    pub cast_fx: bool,
    pub pads_volume: f32,  // 0..=2
    pub pads_monitor: f32, // 0..=1
    /// procurar versao nova ao abrir a janela
    pub check_updates: bool,
    /// amacia os estouros de P e os chiados de S
    pub soft_s: bool,
    /// a tecla de um efeito (ou de uma voz montada) so vale enquanto esta apertada
    pub effect_hold: bool,
    /// aviso na tela ao silenciar ou trocar de perfil
    pub toast: bool,
    /// trocar de perfil sozinho conforme o programa na frente
    pub auto_profile: bool,
    /// aparencia da janela: "auto", "claro" ou "escuro"; a cor; e o tamanho de tudo (1 = 100%)
    pub theme: String,
    pub accent: String,
    pub zoom: f32,
    /// a janela pequena, sempre na frente
    pub compact: bool,
    /// a lista "Tudo certo" ja foi dispensada
    pub setup_done: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self { voice_volume: 1.0, auto_volume: false, push_talk: false, my_voice: [0.; 5], enabled: true, tone: "natural".into(), tone_low: 0., tone_clear: 0., tone_air: 0., mic_id: None, intensity: 0.85, echo_cancel: false, app_audio: false, app_exe: None, app_volume: 0.8, autostart: false, effect: String::new(), effect_on: false, effect_amount: 0.6, duck: false, cast_fx: false, pads_volume: 0.8, pads_monitor: 0.5, check_updates: true, soft_s: false, effect_hold: false, toast: true, auto_profile: true, theme: "auto".into(), accent: "roxo".into(), zoom: 1., compact: false, setup_done: false }
    }
}
pub const ZOOM: (f32, f32) = (0.8, 1.6);
/// Faixa de cada controle de `Config::my_voice`.
pub const MY_RANGE: [(f32, f32); 5] = [(-12., 12.), (-10., 10.), (0., 1.), (0., 1.), (0., 1.)];
/// O que um perfil guarda: como a voz sai. Aparelhos, aplicativo escolhido e preferencias da janela ficam de fora.
macro_rules! settings { ($($f:ident: $t:ty),* $(,)?) => {
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct Settings { $(pub $f: $t),* }
    impl Default for Settings { fn default() -> Self { Config::default().settings() } }
    impl Config {
        pub fn settings(&self) -> Settings { Settings { $($f: self.$f.clone()),* } }
        /// Um perfil que nao usa a voz montada deixa a que a pessoa montou como esta: ela so existe aqui.
        pub fn wear(&mut self, s: &Settings) {
            let mine = self.my_voice;
            $(self.$f = s.$f.clone();)*
            if !s.own_voice() { self.my_voice = mine; }
            self.tidy();
        }
    }
    impl Settings {
        fn own_voice(&self) -> bool { self.effect == "minha" }
        /// Soam iguais? A voz montada so conta em quem a usa.
        pub fn same(&self, o: &Self) -> bool { *self == Self { my_voice: if self.own_voice() { o.my_voice } else { self.my_voice }, ..o.clone() } }
    }
} }
settings! { voice_volume: f32, auto_volume: bool, push_talk: bool, my_voice: [f32; 5], enabled: bool, tone: String, tone_low: f32, tone_clear: f32, tone_air: f32, intensity: f32, echo_cancel: bool,
    soft_s: bool, effect: String, effect_on: bool, effect_amount: f32, duck: bool, cast_fx: bool, app_volume: f32, pads_volume: f32, pads_monitor: f32 }
fn defaults<T: Serialize + Default>() -> Map<String, Value> {
    match serde_json::to_value(T::default()) { Ok(Value::Object(m)) => m, _ => Map::new() }
}
/// Um campo estragado (ou de tipo trocado por outra versao) volta ao padrao sozinho, sem levar os outros. Lista de
/// tamanho fixo que cresceu ou encolheu entre versoes aproveita o que da.
pub(crate) fn lenient<T: Serialize + serde::de::DeserializeOwned + Default>(m: Map<String, Value>) -> T {
    let mut good = defaults::<T>();
    for (k, v) in m {
        let Some(old) = good.get(&k).cloned() else { good.insert(k, v); continue };
        let v = match (v, &old) {
            (Value::Array(mut a), Value::Array(d)) if !d.is_empty() && a.len() != d.len() => { a.truncate(d.len()); let n = a.len(); a.extend_from_slice(&d[n..]); Value::Array(a) }
            (v, _) => v,
        };
        good.insert(k.clone(), v);
        if serde_json::from_value::<T>(Value::Object(good.clone())).is_err() { good.insert(k, old); }
    }
    serde_json::from_value(Value::Object(good)).unwrap_or_default()
}
/// Antivirus, backup ou o outro processo do Nitido podem segurar o arquivo por um instante. "Em uso" (32)
/// se resolve logo e espera ate 1 s; falta de permissao quase nunca se resolve.
pub(crate) fn retry<T>(mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut left = 60;
    loop {
        match f() {
            Err(e) if left > 0 && e.kind() != std::io::ErrorKind::NotFound => left -= if e.raw_os_error() == Some(32) { 1 } else { 10 },
            r => return r,
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}
impl Config {
    pub fn path() -> PathBuf {
        // Testes nunca chegam perto das preferencias de verdade.
        if cfg!(test) { return std::env::temp_dir().join(format!("nitido-teste-{}", std::process::id())).join("config.json"); }
        // Vazia ou relativa cairia na pasta atual do programa.
        let var = |n: &str| std::env::var_os(n).map(PathBuf::from).filter(|p| p.is_absolute());
        let base = var("APPDATA").or_else(|| Some(var("USERPROFILE")?.join("AppData").join("Roaming"))).or_else(|| var("XDG_CONFIG_HOME")).unwrap_or_else(std::env::temp_dir);
        base.join("Nitido").join("config.json")
    }
    pub fn load() -> Self { Self::from_map(read(&Self::path())) }
    /// Ha escolhas gravadas, mas nem elas nem a copia puderam ser lidas: o que `load` devolve e so o padrao.
    pub fn lost() -> bool { let p = Self::path(); !matches!(peek(&p), Read::New | Read::Whole(_)) && !matches!(peek(&copy_of(&p)), Read::Whole(_)) }
    pub(crate) fn from_map(m: Map<String, Value>) -> Self {
        // quem ja usava antes dos primeiros passos existirem nao precisa deles
        let old = !m.is_empty() && !m.contains_key("setup_done");
        let mut c: Self = lenient(m);
        c.setup_done |= old;
        c.tidy();
        c
    }
    /// Valores fora da faixa (arquivo editado a mao, outra versao) voltam para ela.
    fn tidy(&mut self) {
        let c = self;
        for (v, (lo, hi)) in c.my_voice.iter_mut().zip(MY_RANGE) { *v = v.clamp(lo, hi); }
        c.zoom = c.zoom.clamp(ZOOM.0, ZOOM.1);
        c.intensity = c.intensity.clamp(0., 1.);
        c.app_volume = c.app_volume.clamp(0., 2.);
        c.voice_volume = c.voice_volume.clamp(VOICE_MIN, VOICE_MAX);
        (c.effect_amount, c.pads_volume, c.pads_monitor) = (c.effect_amount.clamp(0., 1.), c.pads_volume.clamp(0., 2.), c.pads_monitor.clamp(0., 1.));
        for v in [&mut c.tone_low, &mut c.tone_clear, &mut c.tone_air] { *v = v.clamp(-crate::dsp::timbre::RANGE, crate::dsp::timbre::RANGE); }
        c.mic_id = c.mic_id.take().filter(|s| !s.is_empty());
        c.app_exe = c.app_exe.take().filter(|s| !s.is_empty());
    }
    pub fn save(&self) -> std::io::Result<()> { self.save_to(&Self::path()) }
    fn save_to(&self, p: &Path) -> std::io::Result<()> {
        /// Campos de uma versao mais nova continuam no arquivo.
        #[derive(Serialize)]
        struct File<'a> { #[serde(flatten)] c: &'a Config, #[serde(flatten)] extra: Map<String, Value> }
        let known = defaults::<Self>();
        let mut extra = match peek(p) {
            Read::Whole(m) => m,
            // presa por outro programa: quem chamou tenta de novo, em vez de perder campos que nao vimos
            Read::Held(e) => return Err(e),
            Read::New => Map::new(),
            Read::Broken => {
                let bad = p.with_extension("ruim");
                if !bad.exists() { let _ = std::fs::copy(p, bad); }
                read(p)
            }
        };
        extra.retain(|k, _| !known.contains_key(k));
        let data = serde_json::to_vec_pretty(&File { c: self, extra })?;
        write_file(p, &data)?;
        let _ = write_file(&copy_of(p), &data);
        Ok(())
    }
}
enum Read { New, Whole(Map<String, Value>), /** existe e nao abriu */ Held(std::io::Error), /** abriu, mas nao da para entender */ Broken }
fn copy_of(p: &Path) -> PathBuf { p.with_extension("bak") }
fn peek(p: &Path) -> Read {
    match retry(|| std::fs::read(p)) {
        Ok(b) => serde_json::from_slice(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&b)).map_or(Read::Broken, Read::Whole),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Read::New,
        Err(e) => Read::Held(e),
    }
}
/// Troca o arquivo por inteiro: quem le ve o antigo ou o novo, nunca a metade.
pub(crate) fn write_file(p: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(d) = p.parent() { std::fs::create_dir_all(d)?; }
    let tmp = p.with_extension("tmp");
    retry(|| {
        write_alone(&tmp, data)?;
        // Se o outro processo gravou e ja renomeou o mesmo temporario, grava o nosso de novo.
        std::fs::rename(&tmp, p).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { std::io::Error::other(e) } else { e })
    })
}
/// O que esta gravado; se nao der para ler, a copia da ultima gravacao.
fn read(p: &Path) -> Map<String, Value> {
    match peek(p) { Read::Whole(m) => m, _ => match peek(&copy_of(p)) { Read::Whole(m) => m, _ => Map::new() } }
}
/// Janela e bandeja usam o mesmo temporario: so um por vez, para nunca misturar dois textos. Vai ate o
/// disco antes da troca de nome; senao uma queda de energia deixaria o arquivo cheio de zeros.
fn write_alone(tmp: &Path, data: &[u8]) -> std::io::Result<()> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(windows)]
    { use std::os::windows::fs::OpenOptionsExt; o.share_mode(0); }
    let mut f = o.open(tmp)?;
    std::io::Write::write_all(&mut f, data)?;
    f.sync_all()
}
#[cfg(test)]
mod tests {
    use super::*;
    fn dir(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nitido-config-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("config.json")
    }
    fn parse(s: &str) -> Config { Config::from_map(serde_json::from_str(s).unwrap()) }
    #[test]
    fn campo_ruim_nao_leva_os_outros() {
        let c = parse(r#"{"enabled":false,"intensity":"alta","mic_id":7,"app_volume":1e9,"app_exe":"Spotify.exe","echo_cancel":true,"novo":[1]}"#);
        assert_eq!(c, Config { enabled: false, app_exe: Some("Spotify.exe".into()), echo_cancel: true, app_volume: 2., setup_done: true, ..Default::default() });
        assert_eq!(parse(r#"{"intensity":null,"app_volume":-3,"mic_id":""}"#), Config { app_volume: 0., setup_done: true, ..Default::default() });
    }
    #[test]
    fn perfil_troca_a_voz_e_nao_os_aparelhos() {
        let jogo = Config { intensity: 0.4, effect: "robo".into(), effect_on: true, my_voice: [3.5, -2., 0.1, 0.33, 0.2], push_talk: true, mic_id: Some("a".into()), ..Default::default() }.settings();
        let lido: Settings = serde_json::from_str(&serde_json::to_string(&jogo).unwrap()).unwrap();
        assert_eq!(lido, jogo, "gravar e ler nao muda nada: e assim que a janela sabe qual esta em uso");
        let mut c = Config { mic_id: Some("b".into()), autostart: true, app_exe: Some("x.exe".into()), tone: "clara".into(), ..Default::default() };
        c.my_voice = [1., 2., 0., 0., 0.];
        c.wear(&lido);
        assert!(c.settings().same(&jogo) && jogo.same(&c.settings()));
        assert_eq!(c.my_voice, [1., 2., 0., 0., 0.], "um perfil sem a voz montada nao a apaga");
        let montada = Settings { effect: "minha".into(), ..jogo.clone() };
        assert!(!montada.same(&Settings { my_voice: [0.; 5], ..montada.clone() }));
        c.wear(&montada);
        assert_eq!(c.my_voice, jogo.my_voice);
        assert_eq!((c.mic_id.as_deref(), c.autostart, c.app_exe.as_deref()), (Some("b"), true, Some("x.exe")));
        c.wear(&Settings { intensity: 9., my_voice: [99., -99., 2., -1., 0.5], ..montada });
        assert_eq!((c.intensity, c.my_voice), (1., [12., -10., 1., 0., 0.5]));
    }
    #[test]
    fn arquivo_estragado_e_versao_futura() {
        let p = dir("ruim");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        for b in [&b""[..], b"{", b"[]", b"null", &[0u8; 300], b"\xFF\xFE{\0}\0"] {
            std::fs::write(&p, b).unwrap();
            assert_eq!(Config::from_map(read(&p)), Config::default());
        }
        std::fs::write(&p, "\u{feff}{\"intensity\":0.25,\"versao\":9,\"equalizador\":{\"graves\":2}}").unwrap();
        let c = Config::from_map(read(&p));
        assert_eq!(c.intensity, 0.25);
        Config { enabled: false, ..c.clone() }.save_to(&p).unwrap();
        let m = read(&p);
        assert_eq!((m["equalizador"]["graves"].as_i64(), m["versao"].as_i64(), m["enabled"].as_bool()), (Some(2), Some(9), Some(false)));
        // estragou depois: vale a copia, e gravar por cima guarda o estragado e nao perde nada
        std::fs::write(&p, "{\"inten").unwrap();
        assert_eq!(Config::from_map(read(&p)), Config { enabled: false, ..c.clone() });
        Config { enabled: false, echo_cancel: true, ..c.clone() }.save_to(&p).unwrap();
        assert_eq!((read(&p)["versao"].as_i64(), std::fs::read(p.with_extension("ruim")).unwrap()), (Some(9), b"{\"inten".to_vec()));
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let hold = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
            assert!(Config::from_map(read(&p)).echo_cancel, "presa: vale a copia");
            assert!(c.save_to(&p).is_err());
            drop(hold);
            assert!(Config::from_map(read(&p)).echo_cancel);
        }
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
    #[test]
    fn gravacoes_simultaneas() {
        let p = dir("juntas");
        Config::default().save_to(&p).unwrap();
        std::thread::scope(|s| {
            for k in 0..4 {
                let p = &p;
                s.spawn(move || for i in 0..40 {
                    // Tamanhos bem diferentes: uma mistura de dois textos nao passaria na leitura.
                    let c = Config { app_exe: Some("x".repeat(1 + 700 * k)), intensity: i as f32 / 40., ..Default::default() };
                    c.save_to(p).unwrap();
                });
            }
            for _ in 0..300 {
                let b = retry(|| std::fs::read(&p)).unwrap();
                assert!(serde_json::from_slice::<Config>(&b).is_ok(), "leu pela metade: {} bytes", b.len());
            }
        });
        assert!(!p.with_extension("tmp").exists());
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
    #[test]
    fn somente_leitura() {
        let p = dir("leitura");
        Config::default().save_to(&p).unwrap();
        let mut a = std::fs::metadata(&p).unwrap().permissions();
        a.set_readonly(true);
        std::fs::set_permissions(&p, a).unwrap();
        let r = Config { enabled: false, ..Default::default() }.save_to(&p);
        println!("gravar por cima de somente leitura: {r:?}");
        let c = Config::from_map(read(&p));
        assert_eq!(c.enabled, r.is_err(), "o arquivo tem de ficar inteiro nos dois casos");
        let mut a = std::fs::metadata(&p).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        a.set_readonly(false);
        let _ = std::fs::set_permissions(&p, a);
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
}
