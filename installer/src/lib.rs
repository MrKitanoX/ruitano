//! Lógica do instalador do RUITANO, separada da janela para poder ser testada em pasta temporária.
#![cfg(windows)]
pub mod app;
pub mod driver;
pub mod install;
pub mod payload;
pub mod registry;
pub mod ui;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Erro já escrito para o usuário ler.
#[derive(Debug, Clone)]
pub struct Error(pub String);
pub type Result<T> = std::result::Result<T, Error>;
impl std::fmt::Display for Error { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(&self.0) } }

/// Acrescenta "o que eu estava fazendo" a qualquer erro.
pub trait Why<T> { fn why(self, what: impl std::fmt::Display) -> Result<T>; }
impl<T, E: std::fmt::Display> Why<T> for std::result::Result<T, E> {
    fn why(self, what: impl std::fmt::Display) -> Result<T> { self.map_err(|e| Error(format!("{what}: {e}"))) }
}
