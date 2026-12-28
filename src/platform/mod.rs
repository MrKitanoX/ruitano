#[derive(Clone, Debug, PartialEq)]
pub struct Device { pub id: String, pub name: String, pub is_default: bool, /** Bluetooth: com o microfone aberto, o fone inteiro toca com som de telefone */ pub wireless: bool }
#[derive(Clone, Debug, PartialEq)]
pub struct AppInfo { pub exe: String, pub title: String, pub pid: u32, pub playing: bool }
#[derive(Clone, Debug, PartialEq)]
pub struct CableInfo { pub installed: bool, /** identificador do Windows */ pub mic_id: String, /** nome que o usuario escolhe no Discord etc. */ pub mic_name: String, /** cabo virou a saida padrao: PC fica mudo */ pub is_default_output: bool, /** so a de comunicacoes */ pub only_comm: bool, /** VB-CABLE com o nome RUITANO? None = nao da para trocar */ pub renamed: Option<bool>, /** instalado, mas este lado esta desativado no Windows: (nome, e a saida?) */ pub off: Option<(String, bool)> }
/// Quem esta com um microfone aberto agora. `clean` = pega a voz ja tratada, pelo microfone virtual.
#[derive(Clone, Debug, PartialEq)]
pub struct Listener { pub title: String, pub clean: bool }
#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;
#[cfg(not(windows))]
mod fake;
#[cfg(not(windows))]
pub use fake::*;
