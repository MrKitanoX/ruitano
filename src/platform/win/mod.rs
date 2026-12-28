use super::*;
pub mod apps;    // lista de apps com som + captura por processo
pub mod assinatura; // confere quem publicou a versão nova
pub mod aviso;   // aviso rápido no canto da tela
pub mod devices; // enumeracao, cabo virtual
pub mod sounds;  // sons do usuario e fotos
pub mod engine;  // threads de audio
pub mod update;  // versao nova pelo GitHub
pub mod tray;    // bandeja, instancia unica, autostart
pub use apps::{is_browser, list_apps, listeners, windows_open};
pub use devices::{cable_info, list_mics, mic_volume_step, rename_cable};
pub use tray::{autostart_enabled, ensure_engine, end_stuck_engine, open_after_restart, open_url, seek, Ask, run_engine, set_autostart, send, from_args};
pub use sounds::{import, loudness, peaks, photo, record, store};
