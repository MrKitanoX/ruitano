//! Os sons do usuario e os atalhos: `sons.json` e a pasta `sons` ao lado da config. So a janela grava; o motor
//! rele quando ela avisa. Audio e foto sao copias: mover ou apagar o arquivo original nao estraga nada.
use crate::dsp::efeitos::EFFECTS;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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
}
impl Default for Pad {
    fn default() -> Self { Self { id: 0, name: String::new(), file: String::new(), photo: None, volume: 1., level: 1., secs: 0., start: 0., end: 0., key: 0, repeat: false, restart: false } }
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
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Board { pub next_id: u32, pub pads: Vec<Pad>, /** teclas na ordem de `ACTS` */ pub keys: [u32; 4], /** efeito (identificador) -> tecla */ pub effect_keys: std::collections::BTreeMap<String, u32> }

pub fn dir() -> PathBuf { crate::config::Config::path().with_file_name("sons") }
fn path() -> PathBuf { crate::config::Config::path().with_file_name("sons.json") }
/// So nomes simples: um arquivo editado a mao nao pode apontar para fora da pasta.
pub fn inside(name: &str) -> Option<PathBuf> {
    let plain = !name.is_empty() && !name.contains(['/', '\\', ':']) && name != "." && name != "..";
    plain.then(|| dir().join(name))
}
impl Board {
    pub fn load() -> Self {
        let Ok(b) = std::fs::read(path()) else { return Self::default() };
        let mut v: Self = match serde_json::from_slice(&b) {
            Ok(v) => v,
            Err(_) => { let _ = std::fs::copy(path(), path().with_extension("ruim")); return Self::default() } // nunca perde o que havia
        };
        v.pads.retain(|p| p.id != 0 && inside(&p.file).is_some());
        v.pads.truncate(MAX_PADS);
        for p in &mut v.pads {
            let ok = |x: f32, max: f32, or: f32| if x.is_finite() { x.clamp(0., max) } else { or };
            (p.volume, p.level, p.secs) = (ok(p.volume, 2., 1.), ok(p.level, 8., 1.), ok(p.secs, 1e6, 0.));
            (p.start, p.end) = (ok(p.start, 1e6, 0.), ok(p.end, 1e6, 0.));
        }
        v.next_id = v.next_id.max(v.pads.iter().map(|p| p.id).max().unwrap_or(0) + 1);
        v
    }
    /// Apaga da pasta o que nenhum som usa mais: excluidos com o arquivo ainda em uso, fotos trocadas.
    pub fn sweep(&self) {
        // lista ilegivel nao e lista vazia: nao apaga nada
        if self.pads.is_empty() && path().with_extension("ruim").exists() { return }
        for f in std::fs::read_dir(dir()).into_iter().flatten().flatten() {
            let n = f.file_name().to_string_lossy().into_owned();
            let ours = n.starts_with("som-") || n.starts_with("foto-");
            if ours && !self.pads.iter().any(|p| p.file == n || p.photo.as_deref() == Some(&n)) { let _ = std::fs::remove_file(f.path()); }
        }
    }
    pub fn save(&self) -> std::io::Result<()> { crate::config::write_file(&path(), &serde_json::to_vec_pretty(self)?) }
    pub fn pad(&self, id: u32) -> Option<&Pad> { self.pads.iter().find(|p| p.id == id) }
    /// Numero ou nome (sem diferenciar maiusculas), como vem da linha de comando.
    pub fn find(&self, s: &str) -> Option<&Pad> {
        let low = s.trim().to_lowercase();
        self.pads.iter().find(|p| p.name.to_lowercase() == low).or_else(|| s.trim().parse().ok().and_then(|n| self.pad(n)))
    }
    pub fn effect_key(&self, id: &str) -> u32 { self.effect_keys.get(id).copied().unwrap_or(0) }
    /// Quem ja usa a tecla.
    pub fn owner(&self, key: u32) -> Option<String> {
        if key == 0 { return None }
        self.keys.iter().position(|k| *k == key).map(|i| ACTS[i].1.to_string()).or_else(|| EFFECTS.iter().find(|e| self.effect_key(e.0) == key).map(|e| e.1.to_string()))
            .or_else(|| self.pads.iter().find(|p| p.key == key).map(|p| p.name.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trecho_e_posicao() {
        let p = Pad { secs: 10., start: 2., end: 5., repeat: true, ..Default::default() };
        assert_eq!((p.clip(), p.at(2., 1.), p.at(2., 4.), p.at(8., 1.), p.at(8., 3.)), ((2., 5.), 3., 3., 9., 3.));
        assert_eq!(Pad { repeat: false, ..p.clone() }.at(2., 9.), 5.);
        assert_eq!(Pad { start: 50., end: 60., ..p }.clip(), (10. - MIN_CLIP, 10.), "arquivo editado a mao");
    }
    #[test]
    fn arquivo_e_busca() {
        let b = Board { next_id: 2, keys: [0x2_0070, 0, 0, 0], effect_keys: [("robo".to_string(), 0x7E)].into(), pads: vec![Pad { id: 7, name: "Buzina".into(), file: "som-7.mp3".into(), volume: 9., key: 0x7C, ..Default::default() }, Pad { id: 8, file: "..\\fora.mp3".into(), ..Default::default() }] };
        std::fs::create_dir_all(dir()).unwrap();
        b.save().unwrap();
        let r = Board::load();
        assert_eq!((r.pads.len(), r.next_id, r.pads[0].volume), (1, 8, 2.), "caminho para fora descartado, id nunca repete");
        assert_eq!((r.find("BUZINA").unwrap().id, r.find("7").unwrap().id), (7, 7));
        assert_eq!((r.effect_key("robo"), r.effect_key("fina"), r.owner(0x7E).as_deref()), (0x7E, 0, Some("Robô")));
        assert_eq!((r.owner(0x7C).as_deref(), r.owner(0x2_0070).as_deref(), r.owner(0)), (Some("Buzina"), Some("Silenciar o microfone"), None));
        std::fs::write(path(), "{estragado").unwrap();
        assert_eq!(Board::load(), Board::default());
        assert!(path().with_extension("ruim").exists());
        let _ = std::fs::remove_file(path());
    }
}
