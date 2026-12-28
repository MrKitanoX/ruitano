//! Os sons do usuario e os atalhos: `sons.json` e a pasta `sons` ao lado da config. So a janela grava; o motor
//! rele quando ela avisa. Audio e foto sao copias: mover ou apagar o arquivo original nao estraga nada.
use crate::dsp::efeitos::EFFECTS;
use crate::config::lenient;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// Lado da foto guardada (quadrada, RGBA com alfa pre-multiplicado, sem cabecalho).
pub const PHOTO: usize = 192;
pub const MAX_PADS: usize = 200;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pad {
    /// Nunca reaproveitado: o Stream Deck guarda este numero.
    pub id: u32,
    pub name: String,
    /// nomes dentro da pasta `sons`
    pub file: String,
    pub photo: Option<String>,
    /// volume escolhido, 0..=2
    pub volume: f32,
    /// ganho que iguala os sons entre si, medido ao adicionar
    pub level: f32,
    pub secs: f32,
    /// trecho que toca, em segundos do arquivo; `end` 0 = ate o fim
    pub start: f32,
    pub end: f32,
    /// tecla: modificadores << 16 | codigo do Windows; 0 = nenhuma
    pub key: u32,
    pub repeat: bool,
    /// apertar de novo recomeca, em vez de parar
    pub restart: bool,
    /// fica no comeco da grade
    pub fav: bool,
    /// som de fundo: repete, nao conta no limite de sons juntos e "Parar todos os sons" nao o tira
    pub back: bool,
    /// nome da categoria; vazio = nenhuma
    pub group: String,
    /// campos de uma versao mais nova: voltam para o arquivo como vieram
    #[serde(flatten)]
    pub more: Map<String, Value>,
}
impl Default for Pad {
    fn default() -> Self { Self { id: 0, name: String::new(), file: String::new(), photo: None, volume: 1., level: 1., secs: 0., start: 0., end: 0., key: 0, repeat: false, restart: false, fav: false, back: false, group: String::new(), more: Map::new() } }
}
/// O menor trecho que da para escolher.
pub const MIN_CLIP: f32 = 0.2;
impl Pad {
    /// (comeco, fim) do trecho, sempre validos.
    pub fn clip(&self) -> (f32, f32) {
        let end = if self.end > 0. && self.end < self.secs { self.end } else { self.secs };
        (self.start.clamp(0., (end - MIN_CLIP).max(0.)), end)
    }
    /// Ate onde vai quem comecou em `from`: pular para depois do trecho toca ate o fim do arquivo.
    pub fn limit(&self, from: f32) -> f32 { let e = self.clip().1; if from < e { e } else { self.secs } }
    /// Ponto do arquivo depois de `t` segundos tocando desde `from`.
    pub fn at(&self, from: f32, t: f32) -> f32 {
        let (s, e) = self.clip();
        let lim = self.limit(from);
        if from + t < lim { from + t } else if self.repeat && e > s { s + (from + t - lim) % (e - s) } else { lim }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act { Mute = 0, Stop = 1, Effect = 2, Filter = 3 }
pub const ACTS: [(Act, &str, &str); 4] = [
    (Act::Mute, "Silenciar o microfone", "--mudo"), (Act::Stop, "Parar todos os sons", "--parar"),
    (Act::Effect, "Ligar ou desligar o efeito", "--efeito"), (Act::Filter, "Ligar ou desligar o filtro", "--filtro"),
];
/// Um conjunto de ajustes com nome, para trocar de uma vez.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile { pub id: u32, pub name: String, pub key: u32, pub set: crate::config::Settings, /** programa que o liga sozinho ("jogo.exe"); vazio = nenhum */ pub app: String, #[serde(flatten)] pub more: Map<String, Value> }
pub const MAX_PROFILES: usize = 8;
/// Uma "Minha voz" guardada: os controles de `Config::my_voice` com nome e tecla.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Voice { pub id: u32, pub name: String, pub key: u32, pub set: [f32; 5], #[serde(flatten)] pub more: Map<String, Value> }
pub const MAX_VOICES: usize = 12;
/// Passos de cada controle da voz montada: de meio em meio nos dois primeiros, de 1% nos outros.
const STEPS: [(f32, u64); 5] = [(0.5, 49), (0.5, 41), (0.01, 101), (0.01, 101), (0.01, 101)];
/// Sem letras que se confundem ao ditar (I, L, O e U).
const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
fn check(n: u64) -> u64 { (n.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 55) & 0x1FF }
/// A voz em um codigo curto, para mandar por mensagem: "VOZ-7K2M-Q0AB".
pub fn voice_code(set: &[f32; 5]) -> String {
    let n = set.iter().zip(STEPS).zip(crate::config::MY_RANGE).fold(0u64, |n, ((v, (step, count)), (lo, _))| n * count + (((v - lo) / step).round().max(0.) as u64).min(count - 1));
    let all = n << 9 | check(n);
    let s: String = (0..8).rev().map(|k| LETTERS[(all >> (5 * k) & 31) as usize] as char).collect();
    format!("VOZ-{}-{}", &s[..4], &s[4..])
}
/// O contrario. Aceita minusculas, espacos e sem tracos; um erro de digitacao nao vira outra voz.
pub fn voice_from_code(s: &str) -> Option<[f32; 5]> {
    let s: String = s.to_uppercase().chars().filter(char::is_ascii_alphanumeric).collect();
    let s = if s.len() == 11 { s.strip_prefix("VOZ")? } else { &s };
    if s.len() != 8 { return None }
    let all = s.bytes().try_fold(0u64, |n, c| { let c = match c { b'O' => b'0', b'I' | b'L' => b'1', c => c }; Some(n << 5 | LETTERS.iter().position(|l| *l == c)? as u64) })?;
    let mut n = all >> 9;
    if check(n) != all & 0x1FF { return None }
    let mut set = [0.; 5];
    for i in (0..5).rev() { let (step, count) = STEPS[i]; set[i] = crate::config::MY_RANGE[i].0 + (n % count) as f32 * step; n /= count; }
    (n == 0).then_some(set)
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Board { /** tecla de falar (um codigo do Windows, sem Ctrl nem Alt); 0 = nenhuma */ pub talk: u32, pub profiles: Vec<Profile>, /** o numero de um perfil excluido nao volta: um botao do Stream Deck ainda pode aponta-lo */ pub next_profile: u32, pub next_id: u32, pub pads: Vec<Pad>, /** teclas na ordem de `ACTS` */ pub keys: [u32; 4], /** efeito (identificador) -> tecla */ pub effect_keys: std::collections::BTreeMap<String, u32>, pub voices: Vec<Voice>, pub next_voice: u32, /** categoria -> tecla que sorteia um som dela */ pub group_keys: std::collections::BTreeMap<String, u32>, #[serde(flatten)] pub more: Map<String, Value>, #[serde(skip)] pub disk: Disk }
/// De onde a lista veio. So uma lista lida por inteiro pode dizer que arquivo da pasta esta sobrando.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Disk { /** ainda nao havia lista */ #[default] New, Whole, /** existe, mas outro programa a segurava: nao gravar por cima */ Unread }

pub fn dir() -> PathBuf { crate::config::Config::path().with_file_name("sons") }
fn path() -> PathBuf { crate::config::Config::path().with_file_name("sons.json") }
/// So nomes simples: um arquivo editado a mao nao pode apontar para fora da pasta.
pub fn inside(name: &str) -> Option<PathBuf> {
    let plain = !name.is_empty() && !name.contains(['/', '\\', ':']) && name != "." && name != "..";
    plain.then(|| dir().join(name))
}
/// Para buscar: sem maiusculas nem acentos.
fn plain(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).filter(|c| !('\u{300}'..='\u{36f}').contains(c)).map(|c| match c {
        'á' | 'à' | 'â' | 'ã' | 'ä' => 'a', 'é' | 'è' | 'ê' | 'ë' => 'e', 'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o', 'ú' | 'ù' | 'û' | 'ü' => 'u', 'ç' => 'c', c => c,
    }).collect()
}
/// Os arquivos do programa na pasta `sons` ao lado da lista: (nome, caminho).
fn files(at: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    std::fs::read_dir(at.with_file_name("sons")).into_iter().flatten().flatten().map(|f| (f.file_name().to_string_lossy().into_owned(), f.path())).filter(|(n, _)| n.starts_with("som-") || n.starts_with("foto-"))
}
impl Board {
    /// Antivirus ou backup podem segurar o arquivo: espera ate 1 s.
    pub fn load() -> Self { Self::load_at(&path(), true) }
    /// Mais uma tentativa depois de `Disk::Unread`, sem esperar.
    pub fn again() -> Self { Self::load_at(&path(), false) }
    fn load_at(at: &Path, wait: bool) -> Self {
        let read = |p: &Path| if wait { crate::config::retry(|| std::fs::read(p)) } else { std::fs::read(p) };
        let parse = |b: Vec<u8>| serde_json::from_slice(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&b)).ok().and_then(Self::from_map).map(|v| Self { disk: Disk::Whole, ..v });
        // Sumiu ou estragou: vale a copia da ultima lista gravada.
        let copy = || read(&at.with_extension("bak")).ok().and_then(parse).unwrap_or_default();
        let mut v = match read(at) {
            Ok(b) => parse(b).unwrap_or_else(|| {
                let bad = at.with_extension("ruim");
                if !bad.exists() { let _ = std::fs::copy(at, bad); } // nunca perde o que havia
                copy()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => copy(),
            Err(_) => Self { disk: Disk::Unread, ..Self::default() },
        };
        v.pads.retain(|p| p.id != 0 && inside(&p.file).is_some());
        v.pads.truncate(MAX_PADS);
        v.voices.retain(|p| p.id != 0);
        v.voices.truncate(MAX_VOICES);
        for p in &mut v.voices { for (x, (lo, hi)) in p.set.iter_mut().zip(crate::config::MY_RANGE) { *x = if x.is_finite() { x.clamp(lo, hi) } else { 0. } } }
        v.profiles.retain(|p| p.id != 0);
        v.profiles.truncate(MAX_PROFILES);
        if v.talk > 255 { v.talk = 0 }
        for p in &mut v.pads {
            let ok = |x: f32, max: f32, or: f32| if x.is_finite() { x.clamp(0., max) } else { or };
            (p.volume, p.level, p.secs) = (ok(p.volume, 2., 1.), ok(p.level, 8., 1.), ok(p.secs, 1e6, 0.));
            (p.start, p.end) = (ok(p.start, 1e6, 0.), ok(p.end, 1e6, 0.));
        }
        // Um numero novo nunca cai em cima de um arquivo que ja esta na pasta, mesmo sem a lista.
        let used = files(at).filter_map(|(n, _)| n.split_once('-')?.1.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u32>().ok()).filter(|n| *n < u32::MAX);
        if let Some(m) = v.pads.iter().map(|p| p.id).chain(used).max() { v.next_id = v.next_id.max(m.saturating_add(1)); }
        v
    }
    /// Um som, perfil ou voz com um campo estranho perde so o campo, e nunca leva os outros. `None` = nao e uma lista nossa.
    pub(crate) fn from_map(mut m: Map<String, Value>) -> Option<Self> {
        let mut list = |k: &str| match m.remove(k) { None => Some(vec![]), Some(Value::Array(a)) => Some(a.into_iter().filter_map(|v| if let Value::Object(o) = v { Some(o) } else { None }).collect::<Vec<_>>()), _ => None };
        let (pads, profiles, voices) = (list("pads")?, list("profiles")?, list("voices")?);
        let mut b: Self = lenient(m);
        b.pads = pads.into_iter().map(lenient).collect();
        b.voices = voices.into_iter().map(lenient).collect();
        b.profiles = profiles.into_iter().map(|mut o| {
            let set = match o.remove("set") { Some(Value::Object(s)) => lenient(s), _ => Default::default() };
            Profile { set, ..lenient(o) }
        }).collect();
        Some(b)
    }
    /// Junta o que foi feito enquanto a lista do disco nao podia ser lida.
    pub fn join(mut self, new: Self) -> Self {
        self.next_id = self.next_id.max(new.next_id);
        self.pads.extend(new.pads);
        for (a, b) in self.keys.iter_mut().zip(new.keys) { if b != 0 { *a = b } }
        self.effect_keys.extend(new.effect_keys);
        self.group_keys.extend(new.group_keys);
        for mut v in new.voices { v.id = self.new_voice_id(); self.voices.push(v); }
        self.voices.truncate(MAX_VOICES);
        if new.talk != 0 { self.talk = new.talk }
        for mut p in new.profiles { p.id = self.new_profile_id(); self.profiles.push(p); }
        self.profiles.truncate(MAX_PROFILES);
        self
    }
    /// Apaga da pasta o que nenhum som usa mais: excluidos com o arquivo ainda em uso, fotos trocadas.
    pub fn sweep(&self) { self.sweep_at(&path()) }
    fn sweep_at(&self, at: &Path) {
        // Lista que faltou, nao abriu ou ja estragou um dia nao prova que um arquivo sobrou: nao apaga nada.
        if self.disk != Disk::Whole || at.with_extension("ruim").exists() { return }
        for (n, f) in files(at) {
            if !self.pads.iter().any(|p| p.file == n || p.photo.as_deref() == Some(&n)) { let _ = std::fs::remove_file(f); }
        }
    }
    pub fn save(&self) -> std::io::Result<()> { self.save_at(&path()) }
    fn save_at(&self, at: &Path) -> std::io::Result<()> {
        let b = serde_json::to_vec_pretty(self)?;
        crate::config::write_file(at, &b)?;
        let _ = crate::config::write_file(&at.with_extension("bak"), &b);
        Ok(())
    }
    pub fn pad(&self, id: u32) -> Option<&Pad> { self.pads.iter().find(|p| p.id == id) }
    /// A grade: favoritos primeiro, cada grupo na ordem do usuario. `find` filtra por pedacos do nome, em qualquer ordem.
    pub fn shown(&self, find: &str) -> Vec<u32> {
        let find = plain(find);
        let ok = |p: &&Pad| { let n = plain(&p.name); find.split_whitespace().all(|w| n.contains(w)) };
        let of = |fav: bool| self.pads.iter().filter(move |p| p.fav == fav).filter(ok).map(|p| p.id);
        of(true).chain(of(false)).collect()
    }
    /// Com quem o som `i` troca de lugar para andar uma casa na grade: o vizinho do mesmo grupo.
    pub fn beside(&self, i: usize, after: bool) -> Option<usize> {
        let same = |k: &usize| self.pads[*k].fav == self.pads[i].fav;
        if after { (i + 1..self.pads.len()).find(same) } else { (0..i).rev().find(same) }
    }
    /// Numero ou nome (sem diferenciar maiusculas), como vem da linha de comando.
    pub fn find(&self, s: &str) -> Option<&Pad> {
        let low = s.trim().to_lowercase();
        self.pads.iter().find(|p| p.name.to_lowercase() == low).or_else(|| s.trim().parse().ok().and_then(|n| self.pad(n)))
    }
    pub fn profile(&self, id: u32) -> Option<&Profile> { self.profiles.iter().find(|p| p.id == id) }
    pub fn find_profile(&self, s: &str) -> Option<&Profile> {
        let low = plain(s.trim());
        self.profiles.iter().find(|p| plain(&p.name) == low).or_else(|| s.trim().parse().ok().and_then(|n| self.profile(n)))
    }
    pub fn new_profile_id(&mut self) -> u32 {
        let id = self.profiles.iter().map(|p| p.id + 1).max().unwrap_or(1).max(self.next_profile);
        self.next_profile = id + 1;
        id
    }
    pub fn voice(&self, id: u32) -> Option<&Voice> { self.voices.iter().find(|v| v.id == id) }
    pub fn find_voice(&self, s: &str) -> Option<&Voice> {
        let low = plain(s.trim());
        self.voices.iter().find(|v| plain(&v.name) == low).or_else(|| s.trim().parse().ok().and_then(|n| self.voice(n)))
    }
    pub fn new_voice_id(&mut self) -> u32 {
        let id = self.voices.iter().map(|v| v.id + 1).max().unwrap_or(1).max(self.next_voice);
        self.next_voice = id + 1;
        id
    }
    /// As categorias em uso, na ordem em que aparecem.
    pub fn groups(&self) -> Vec<&str> {
        let mut v: Vec<&str> = vec![];
        for p in &self.pads { if !p.group.is_empty() && !v.contains(&p.group.as_str()) { v.push(&p.group) } }
        v
    }
    pub fn find_group(&self, s: &str) -> Option<usize> { let low = plain(s.trim()); self.groups().iter().position(|g| plain(g) == low) }
    /// Um som qualquer da categoria (todas, se vazia), menos `last` quando ha outro. `r` = numero ao acaso.
    pub fn draw(&self, group: &str, last: u32, r: u32) -> Option<u32> {
        let g = plain(group.trim());
        let all: Vec<u32> = self.pads.iter().filter(|p| !p.back && (g.is_empty() || plain(&p.group) == g)).map(|p| p.id).collect();
        let v: Vec<u32> = if all.len() > 1 { all.into_iter().filter(|i| *i != last).collect() } else { all };
        (!v.is_empty()).then(|| v[r as usize % v.len()])
    }
    pub fn effect_key(&self, id: &str) -> u32 { self.effect_keys.get(id).copied().unwrap_or(0) }
    /// Quem ja usa a tecla.
    pub fn owner(&self, key: u32) -> Option<String> {
        if key == 0 { return None }
        if key == self.talk { return Some("Tecla para falar".into()) }
        if let Some(p) = self.profiles.iter().find(|p| p.key == key) { return Some(p.name.clone()) }
        if let Some(p) = self.voices.iter().find(|p| p.key == key) { return Some(p.name.clone()) }
        if let Some(g) = self.group_keys.iter().find(|g| *g.1 == key) { return Some(format!("Sortear {}", g.0)) }
        self.keys.iter().position(|k| *k == key).map(|i| ACTS[i].1.to_string()).or_else(|| EFFECTS.iter().find(|e| self.effect_key(e.0) == key).map(|e| e.1.to_string()))
            .or_else(|| self.pads.iter().find(|p| p.key == key).map(|p| p.name.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codigo_da_voz() {
        for set in [[0.; 5], [12., 10., 1., 1., 1.], [-12., -10., 0., 0., 0.], [3.5, -2., 0.07, 0.25, 0.99]] {
            let c = voice_code(&set);
            let back = voice_from_code(&c).unwrap();
            assert!(set.iter().zip(back).all(|(a, b)| (a - b).abs() < 1e-4), "{c}: {back:?}");
            assert_eq!(voice_from_code(&c.to_lowercase().replace('-', " ")), Some(back));
            // cada letra trocada e percebida (ou da no mesmo, quando so muda para a gemea dela)
            let ruim = (4..c.len()).filter(|i| *i != 8).filter(|i| { let mut b = c.clone().into_bytes(); b[*i] = if b[*i] == b'7' { b'8' } else { b'7' }; voice_from_code(&String::from_utf8(b).unwrap()).is_some() }).count();
            assert_eq!(ruim, 0, "{c}");
        }
        for s in ["", "VOZ", "VOZ-0000", "nada a ver com isso", "ÇÇÇÇÇÇÇÇ"] { assert_eq!(voice_from_code(s), None); }
    }
    #[test]
    fn trecho_e_posicao() {
        let p = Pad { secs: 10., start: 2., end: 5., repeat: true, ..Default::default() };
        assert_eq!((p.clip(), p.at(2., 1.), p.at(2., 4.), p.at(8., 1.), p.at(8., 3.)), ((2., 5.), 3., 3., 9., 3.));
        assert_eq!(Pad { repeat: false, ..p.clone() }.at(2., 9.), 5.);
        assert_eq!(Pad { start: 50., end: 60., ..p }.clip(), (10. - MIN_CLIP, 10.), "arquivo editado a mao");
    }
    #[test]
    fn arquivo_e_busca() {
        let b = Board { voices: vec![], next_voice: 0, group_keys: Default::default(), more: Map::new(), next_profile: 2, talk: 0x56, profiles: vec![Profile { id: 1, name: "Reunião".into(), key: 0x7A, ..Default::default() }], disk: Disk::Whole, next_id: 2, keys: [0x2_0070, 0, 0, 0], effect_keys: [("robo".to_string(), 0x7E)].into(), pads: vec![Pad { id: 7, name: "Buzina".into(), file: "som-7.mp3".into(), volume: 9., key: 0x7C, ..Default::default() }, Pad { id: 8, file: "..\\fora.mp3".into(), ..Default::default() }] };
        std::fs::create_dir_all(dir()).unwrap();
        b.save().unwrap();
        let r = Board::load();
        assert_eq!((r.pads.len(), r.next_id, r.pads[0].volume), (1, 8, 2.), "caminho para fora descartado, id nunca repete");
        assert_eq!((r.find("BUZINA").unwrap().id, r.find("7").unwrap().id), (7, 7));
        assert_eq!((r.effect_key("robo"), r.effect_key("fina"), r.owner(0x7E).as_deref()), (0x7E, 0, Some("Robô")));
        assert_eq!((r.owner(0x7C).as_deref(), r.owner(0x2_0070).as_deref(), r.owner(0)), (Some("Buzina"), Some("Silenciar o microfone"), None));
        for e in ["json", "bak"] { let _ = std::fs::remove_file(path().with_extension(e)); }
    }
    #[test]
    fn perfis_por_nome_e_numero() {
        let p = |id, name: &str| Profile { id, name: name.into(), key: id, ..Default::default() };
        let mut b = Board { profiles: vec![p(3, "Reunião"), p(5, "Jogo")], talk: 0x56, ..Default::default() };
        assert_eq!(["reuniao", "JOGO ", "5", "9", ""].map(|s| b.find_profile(s).map(|p| p.id)), [Some(3), Some(5), Some(5), None, None]);
        assert_eq!((b.new_profile_id(), b.owner(5).as_deref(), b.owner(0x56).as_deref()), (6, Some("Jogo"), Some("Tecla para falar")));
        let j = b.clone().join(Board { profiles: vec![p(3, "Novo")], ..Default::default() });
        assert_eq!((j.profiles.iter().map(|p| p.id).collect::<Vec<_>>(), j.talk), (vec![3, 5, 7], 0x56), "o 6 ja foi de alguem");
        assert_eq!(serde_json::from_str::<Board>(r#"{"next_id":2,"keys":[1,2,3,4]}"#).unwrap().talk, 0, "lista antiga");
    }
    /// Lista de outra versao: mais teclas, campos novos e um som com campo estranho.
    #[test]
    fn lista_de_outra_versao() {
        let m = serde_json::from_str(r#"{"next_id":9,"futuro":{"a":1},"keys":[1,2,3,4,5,6],"talk":"x","pads":[{"id":3,"name":"A","file":"som-3.mp3","volume":"alto","cor":7},5],"profiles":[{"id":2,"name":"P","set":{"intensity":0.5,"my_voice":[1.0,2.0],"tone":4}}],"voices":[{"id":1,"set":[1,2,3,4,5,6]}]}"#).unwrap();
        let b = Board::from_map(m).unwrap();
        assert_eq!((b.keys, b.talk, b.pads.len(), b.pads[0].volume, b.pads[0].name.as_str()), ([1, 2, 3, 4], 0, 1, 1., "A"));
        assert_eq!((b.profiles[0].set.intensity, b.profiles[0].set.my_voice, b.profiles[0].set.tone.as_str(), b.voices[0].set), (0.5, [1., 2., 0., 0., 0.], "natural", [1., 2., 3., 4., 5.]));
        let s = serde_json::to_value(&b).unwrap();
        assert_eq!((s["futuro"]["a"].as_i64(), s["pads"][0]["cor"].as_i64()), (Some(1), Some(7)), "o que nao conhecemos volta para o arquivo");
        assert!(Board::from_map(serde_json::from_str(r#"{"pads":3}"#).unwrap()).is_none());
    }
    #[test]
    fn sorteio_por_categoria() {
        let pad = |id, g: &str, back| Pad { id, group: g.into(), back, ..Default::default() };
        let b = Board { pads: vec![pad(1, "Memes", false), pad(2, "Memes", false), pad(3, "Chuva", true), pad(4, "", false)], ..Default::default() };
        assert_eq!((b.groups(), b.draw("memes", 1, 7), b.draw("MEMES", 2, 7), b.draw("Chuva", 0, 1), b.draw("nada", 0, 1)), (vec!["Memes", "Chuva"], Some(2), Some(1), None, None));
        assert!((0..9).all(|r| b.draw("", 4, r).is_some_and(|i| i < 3)));
    }
    #[test]
    fn busca_e_favoritos() {
        let pad = |id, name: &str, fav| Pad { id, name: name.into(), fav, ..Default::default() };
        let b = Board { pads: vec![pad(1, "Buzina", false), pad(2, "Risada de Fundo", true), pad(3, "Canção ÁRABE", false), pad(4, "Fundo do mar", true)], ..Default::default() };
        assert_eq!(b.shown(""), [2, 4, 1, 3]);
        assert_eq!(b.shown("  FUNDO "), [2, 4]);
        assert_eq!(b.shown("fun ris"), [2]);
        assert_eq!((b.shown("cancao arabe"), b.shown("çã"), b.shown("xyz")), (vec![3], vec![3], vec![]));
        assert_eq!((b.beside(0, true), b.beside(0, false), b.beside(1, true), b.beside(3, false), b.beside(2, true)), (Some(2), None, Some(3), Some(1), None));
        assert!(!serde_json::from_str::<Pad>(r#"{"id":1}"#).unwrap().fav, "lista antiga");
    }
    /// A lista presa, sumida ou estragada nunca leva os sons junto.
    #[test]
    fn sons_nunca_somem() {
        let d = std::env::temp_dir().join(format!("ruitano-lista-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sons")).unwrap();
        let (at, som) = (d.join("sons.json"), |n: u32| d.join("sons").join(format!("som-{n}.mp3")));
        let pad = |n: u32| Pad { id: n, file: format!("som-{n}.mp3"), ..Default::default() };
        let all = || (1..=3).all(|n| som(n).exists());
        for n in 1..=3 { std::fs::write(som(n), b"x").unwrap(); }
        Board { pads: vec![pad(1), pad(2), pad(3)], ..Default::default() }.save_at(&at).unwrap();
        #[cfg(windows)]
        {
            // presa por outro programa
            use std::os::windows::fs::OpenOptionsExt;
            let hold = std::fs::OpenOptions::new().read(true).share_mode(0).open(&at).unwrap();
            let mut b = Board::load_at(&at, false);
            assert_eq!((b.disk, b.pads.len(), b.next_id), (Disk::Unread, 0, 4), "numero novo nao cai em cima dos antigos");
            b.sweep_at(&at);
            assert!(all());
            drop(hold);
            b.pads.push(pad(4));
            b.keys[0] = 9;
            let j = Board::load_at(&at, false).join(b);
            assert_eq!((j.pads.iter().map(|p| p.id).collect::<Vec<_>>(), j.keys[0], j.disk), (vec![1, 2, 3, 4], 9, Disk::Whole));
        }
        // sumiu, ou estragou: volta pela copia
        std::fs::remove_file(&at).unwrap();
        let b = Board::load_at(&at, false);
        b.sweep_at(&at);
        assert!(b.pads.len() == 3 && all());
        std::fs::write(&at, "{estragado").unwrap();
        assert_eq!(Board::load_at(&at, false).pads.len(), 3);
        assert_eq!(std::fs::read(at.with_extension("ruim")).unwrap(), b"{estragado");
        // sem lista e sem copia: nada e apagado, nem depois de adicionar um som novo
        std::fs::remove_file(at.with_extension("bak")).unwrap();
        let mut b = Board::load_at(&at, false);
        assert_eq!((b.pads.len(), b.next_id), (0, 4));
        b.sweep_at(&at);
        std::fs::write(som(4), b"x").unwrap();
        b.pads.push(pad(4));
        b.save_at(&at).unwrap();
        Board::load_at(&at, false).sweep_at(&at);
        assert!(all() && som(4).exists());
        // lista boa: so o que sobrou de verdade sai
        std::fs::remove_file(at.with_extension("ruim")).unwrap();
        Board { pads: vec![pad(1)], ..Default::default() }.save_at(&at).unwrap();
        Board::load_at(&at, false).sweep_at(&at);
        assert!(som(1).exists() && !som(2).exists());
        let _ = std::fs::remove_dir_all(d);
    }
}
