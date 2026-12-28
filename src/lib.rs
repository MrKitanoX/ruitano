pub mod config;
pub mod copia;
pub mod dsp;
pub mod platform;
pub mod shared;
pub mod sons;
pub mod ui;
/// Formato interno unico: mono, 48 kHz, f32, quadros de 480 amostras (10 ms).
pub const SR: usize = 48_000;
pub const HOP: usize = 480;
