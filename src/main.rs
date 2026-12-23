#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if nitido::platform::from_args(&args) { return; }
    if args.iter().any(|a| a == nitido::platform::update::AFTER) { nitido::platform::update::wait_old(); }
    // Dois processos: o motor (audio + bandeja, minusculo) e a janela, que so existe enquanto aberta.
    if std::env::args().any(|a| a == "--ui") {
        nitido::ui::run();
    } else {
        nitido::platform::run_engine(std::env::args().any(|a| a == "--hidden"));
    }
}
