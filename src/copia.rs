//! Copias de seguranca: a que fica no PC a cada versao nova, e o arquivo unico que a pessoa leva para outro PC.
use crate::{config::{Config, Settings}, sons::{self, Board, Pad, MAX_PADS, MAX_PROFILES, MAX_VOICES}};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::io::{self, Read, Write};
use std::path::Path;

const MAGIC: &[u8; 10] = b"RUITANO-1\n";
/// Quantas copias de versoes anteriores ficam.
const KEEP: usize = 3;

/// Na primeira vez que uma versao abre, guarda os ajustes e a lista de sons como a anterior os deixou.
pub fn before_update() {
    let from = Config::path();
    if let Some(home) = from.parent() { let _ = keep(home, env!("CARGO_PKG_VERSION")); }
}
fn keep(home: &Path, version: &str) -> io::Result<()> {
    let all = home.join("copias");
    let to = all.join(format!("antes-da-{version}"));
    if to.exists() { return Ok(()) }
    let files: Vec<_> = ["config.json", "sons.json"].into_iter().filter(|f| home.join(f).exists()).collect();
    if files.is_empty() { return Ok(()) }
    std::fs::create_dir_all(&to)?;
    for f in files { std::fs::copy(home.join(f), to.join(f))?; }
    // So as pastas que este programa criou, da mais velha para a mais nova.
    let mut old: Vec<_> = std::fs::read_dir(&all)?.flatten().filter(|d| d.file_name().to_string_lossy().starts_with("antes-da-")).filter_map(|d| Some((d.metadata().ok()?.created().ok()?, d.path()))).collect();
    old.sort();
    let n = old.len().saturating_sub(KEEP);
    for (_, d) in &old[..n] {
        for f in ["config.json", "sons.json"] { let _ = std::fs::remove_file(d.join(f)); }
        let _ = std::fs::remove_dir(d);
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Piece { name: String, size: u64 }
/// O que o arquivo leva: ajustes, lista e, logo depois, os sons e as fotos um atras do outro.
#[derive(Serialize, Deserialize)]
struct Head { config: Map<String, Value>, board: Map<String, Value>, files: Vec<Piece> }

fn map<T: Serialize>(v: &T) -> Map<String, Value> { match serde_json::to_value(v) { Ok(Value::Object(m)) => m, _ => Map::new() } }
fn bad(s: &str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, s) }

/// Grava tudo em um arquivo so. Nome provisorio ate o fim: um PC desligado no meio nao deixa uma copia pela metade.
pub fn export(to: &Path, c: &Config, b: &Board) -> io::Result<()> { export_from(to, c, b, &sons::dir()) }
fn export_from(to: &Path, c: &Config, b: &Board, dir: &Path) -> io::Result<()> {
    let names = b.pads.iter().flat_map(|p| [Some(&p.file), p.photo.as_ref()]).flatten();
    let files: Vec<Piece> = names.filter_map(|n| Some(Piece { name: n.clone(), size: std::fs::metadata(dir.join(n)).ok()?.len() })).collect();
    let tmp = { let mut t = to.as_os_str().to_owned(); t.push(".parcial"); std::path::PathBuf::from(t) };
    let go = || -> io::Result<()> {
        let mut o = io::BufWriter::new(std::fs::File::create(&tmp)?);
        let head = serde_json::to_vec(&Head { config: map(c), board: map(b), files })?;
        o.write_all(MAGIC)?;
        o.write_all(&(head.len() as u32).to_le_bytes())?;
        o.write_all(&head)?;
        let head: Head = serde_json::from_slice(&head)?;
        for f in &head.files {
            if io::copy(&mut std::fs::File::open(dir.join(&f.name))?.take(f.size), &mut o)? != f.size { return Err(bad("um som mudou durante a copia")) }
        }
        o.flush()?;
        o.get_ref().sync_all()
    };
    go().and_then(|()| std::fs::rename(&tmp, to)).inspect_err(|_| { let _ = std::fs::remove_file(&tmp); })
}

/// O que veio de uma copia, pronto para juntar.
pub struct Restored { pub config: Config, pub board: Board }
/// Le uma copia. Os sons entram com numeros a partir de `first` e nomes novos: nada do que ja existe e tocado.
/// `have` = os sons daqui, para nao repetir os que ja estao.
pub fn import(from: &Path, first: u32, have: &[Pad]) -> io::Result<Restored> { import_to(from, first, have, &sons::dir()) }
fn import_to(from: &Path, first: u32, have: &[Pad], dir: &Path) -> io::Result<Restored> {
    let mut i = io::BufReader::new(std::fs::File::open(from)?);
    let (mut magic, mut len) = ([0u8; 10], [0u8; 4]);
    i.read_exact(&mut magic).map_err(|_| bad("nao e uma copia do RUITANO"))?;
    if magic != *MAGIC { return Err(bad("nao e uma copia do RUITANO")) }
    i.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > 64 << 20 { return Err(bad("copia estragada")) }
    let mut head = vec![0; len];
    i.read_exact(&mut head)?;
    let head: Head = serde_json::from_slice(&head)?;
    let mut board = Board::from_map(head.board).ok_or_else(|| bad("copia estragada"))?;
    let same = |p: &Pad| have.iter().any(|h| h.name == p.name && (h.secs - p.secs).abs() < 0.05);
    board.pads.retain(|p| p.id != 0 && !same(p));
    board.pads.truncate(MAX_PADS.saturating_sub(have.len()));
    std::fs::create_dir_all(dir)?;
    let mut made = vec![];
    let mut go = || -> io::Result<()> {
        let mut got: std::collections::HashMap<String, String> = Default::default();
        for f in head.files {
            // De quem e o arquivo; o nome novo sai daqui, nunca do que esta escrito na copia.
            let ext: String = f.name.rsplit('.').next().unwrap_or("").chars().filter(char::is_ascii_alphanumeric).take(5).collect();
            let owner = board.pads.iter().enumerate().find_map(|(k, p)| if p.file == f.name { Some(format!("som-{}.{ext}", first + k as u32)) } else if p.photo.as_ref() == Some(&f.name) { Some(format!("foto-{}-0.rgba", first + k as u32)) } else { None });
            let mut part = i.by_ref().take(f.size);
            let n = match owner.filter(|_| !got.contains_key(&f.name)) {
                None => io::copy(&mut part, &mut io::sink())?,
                Some(new) => {
                    let to = dir.join(&new);
                    let mut o = std::fs::OpenOptions::new().write(true).create_new(true).open(&to)?;
                    made.push(to);
                    got.insert(f.name.clone(), new);
                    io::copy(&mut part, &mut o)?
                }
            };
            if n != f.size { return Err(bad("a copia termina antes do fim")) }
        }
        for (k, p) in board.pads.iter_mut().enumerate() {
            p.id = first + k as u32;
            p.file = got.get(&p.file).cloned().unwrap_or_default();
            p.photo = p.photo.as_ref().and_then(|f| got.get(f).cloned());
        }
        board.pads.retain(|p| !p.file.is_empty());
        Ok(())
    };
    if let Err(e) = go() { for f in made { let _ = std::fs::remove_file(f); } return Err(e) }
    Ok(Restored { config: Config::from_map(head.config), board })
}
impl Restored {
    /// Junta ao que ja existe aqui. Vem da copia: os ajustes da voz e da janela, sons, perfis, vozes e as teclas que
    /// estiverem livres. Fica daqui: aparelhos, inicio com o Windows e tudo o que ja estava nas listas.
    pub fn merge(self, c: &mut Config, b: &mut Board) {
        let Restored { config: n, board: o } = self;
        let set: Settings = n.settings();
        let mine = n.my_voice;
        c.wear(&set);
        if mine != [0.; 5] { c.my_voice = mine; }
        (c.theme, c.accent, c.zoom, c.toast, c.effect_hold, c.auto_profile) = (n.theme, n.accent, n.zoom, n.toast, n.effect_hold, n.auto_profile);
        let free = |b: &Board, k: u32| if k != 0 && b.owner(k).is_none() { k } else { 0 };
        for i in 0..b.keys.len() { if b.keys[i] == 0 { b.keys[i] = free(b, o.keys[i]); } }
        if b.talk == 0 { b.talk = free(b, o.talk); }
        for (id, k) in o.effect_keys { if b.effect_key(&id) == 0 && free(b, k) != 0 { b.effect_keys.insert(id, k); } }
        for (id, k) in o.group_keys { if !b.group_keys.contains_key(&id) && free(b, k) != 0 { b.group_keys.insert(id, k); } }
        for mut p in o.pads { p.key = free(b, p.key); b.next_id = b.next_id.max(p.id + 1); b.pads.push(p); }
        for mut p in o.profiles {
            if b.profiles.len() >= MAX_PROFILES || b.profiles.iter().any(|q| q.name == p.name && q.set.same(&p.set)) { continue }
            (p.key, p.id) = (free(b, p.key), b.new_profile_id());
            b.profiles.push(p);
        }
        for mut p in o.voices {
            if b.voices.len() >= MAX_VOICES || b.voices.iter().any(|q| q.name == p.name && q.set == p.set) { continue }
            (p.key, p.id) = (free(b, p.key), b.new_voice_id());
            b.voices.push(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sons::{Profile, Voice};
    fn dir(n: &str) -> std::path::PathBuf { let d = std::env::temp_dir().join(format!("ruitano-copia-{n}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); d }
    #[test]
    fn vai_e_volta() {
        let (a, z) = (dir("a"), dir("z"));
        std::fs::write(a.join("som-1.mp3"), b"primeiro").unwrap();
        std::fs::write(a.join("som-2.wav"), vec![7u8; 200_000]).unwrap();
        std::fs::write(a.join("foto-2-9.rgba"), b"foto").unwrap();
        let pad = |id, name: &str, file: &str, key| Pad { id, name: name.into(), file: file.into(), key, secs: id as f32, ..Default::default() };
        let b = Board { keys: [0x70, 0x71, 0, 0], pads: vec![pad(1, "Um", "som-1.mp3", 0x72), Pad { photo: Some("foto-2-9.rgba".into()), ..pad(2, "Dois", "som-2.wav", 0x73) }, pad(3, "Sumiu", "som-3.mp3", 0)],
            profiles: vec![Profile { id: 1, name: "Jogo".into(), ..Default::default() }], voices: vec![Voice { id: 1, name: "Gigante".into(), set: [-5., 0., 0., 0., 0.], ..Default::default() }], ..Default::default() };
        let c = Config { intensity: 0.3, my_voice: [2., 0., 0., 0., 0.], mic_id: Some("la".into()), accent: "azul".into(), ..Default::default() };
        let f = a.join("tudo.ruitano");
        export_from(&f, &c, &b, &a).unwrap();
        // outro PC, que ja tem o som "Um" e usa F4
        std::fs::write(z.join("som-1.mp3"), b"o daqui").unwrap();
        let mut here = Board { keys: [0, 0x73, 0, 0], next_id: 2, pads: vec![pad(1, "Um", "som-1.mp3", 0)], ..Default::default() };
        let mut mine = Config { mic_id: Some("aqui".into()), autostart: true, ..Default::default() };
        let r = import_to(&f, here.next_id, &here.pads, &z).unwrap();
        r.merge(&mut mine, &mut here);
        assert_eq!((mine.intensity, mine.mic_id.as_deref(), mine.autostart, mine.my_voice[0], mine.accent.as_str()), (0.3, Some("aqui"), true, 2., "azul"));
        assert_eq!(here.pads.iter().map(|p| (p.id, p.name.as_str(), p.file.as_str(), p.key)).collect::<Vec<_>>(), [(1, "Um", "som-1.mp3", 0), (2, "Dois", "som-2.wav", 0)], "F4 ja tem dono; o que ja existe nao repete");
        assert_eq!((here.keys[0], here.keys[1], here.profiles.len(), here.voices.len(), here.next_id), (0x70, 0x73, 1, 1, 3));
        assert_eq!((std::fs::read(z.join("som-1.mp3")).unwrap(), std::fs::read(z.join("som-2.wav")).unwrap().len(), std::fs::read(z.join(here.pads[1].photo.as_ref().unwrap())).unwrap()), (b"o daqui".to_vec(), 200_000, b"foto".to_vec()));
        // cortado ou de outro programa: erro, e nada fica para tras
        let whole = std::fs::read(&f).unwrap();
        let e = dir("e");
        for bytes in [&whole[..whole.len() - 5], &whole[..40], b"PK\x03\x04 outro tipo de arquivo", b""] {
            std::fs::write(&f, bytes).unwrap();
            assert!(import_to(&f, 1, &[], &e).is_err());
            assert_eq!(std::fs::read_dir(&e).unwrap().count(), 0);
        }
        for d in [a, z, e] { let _ = std::fs::remove_dir_all(d); }
    }
    #[test]
    fn uma_copia_por_versao() {
        let d = dir("v");
        keep(&d, "1.0.0").unwrap();
        assert!(!d.join("copias").exists(), "nada para guardar na primeira instalacao");
        std::fs::write(d.join("sons.json"), "um").unwrap();
        keep(&d, "1.0.0").unwrap();
        std::fs::write(d.join("sons.json"), "dois").unwrap();
        keep(&d, "1.0.0").unwrap();
        assert_eq!(std::fs::read_to_string(d.join("copias/antes-da-1.0.0/sons.json")).unwrap(), "um", "so a primeira vez");
        for v in ["1.0.1", "1.0.2", "1.0.3"] { std::thread::sleep(std::time::Duration::from_millis(20)); keep(&d, v).unwrap(); }
        assert!(!d.join("copias/antes-da-1.0.0").exists() && d.join("copias/antes-da-1.0.3").exists());
        let _ = std::fs::remove_dir_all(d);
    }
}
