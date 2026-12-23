#![windows_subsystem = "windows"]
use nitido_setup::{install::Ctx, ui};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |a: &str| args.iter().any(|x| x.eq_ignore_ascii_case(a));
    // Desinstalar.exe é uma cópia deste arquivo: aberto direto, ele desinstala.
    let named = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.eq_ignore_ascii_case(nitido_setup::install::UNINSTALLER))).unwrap_or(false);
    let mode = if has("--desinstalar") || named { ui::Mode::Uninstall } else { ui::Mode::Install };
    let ctx = match Ctx::real() { Ok(c) => c, Err(e) => return ui::fatal(&e.0) };
    let exe = ctx.exe();
    let code = if has("--silencioso") { ui::silent(&ctx, mode) } else { ui::run(ctx, mode) };
    // Atualização pedida pelo próprio RUITANO: abre de novo quando termina.
    if has("--abrir") && matches!(code, 0 | 3010) { nitido_setup::app::launch(&exe); }
    std::process::exit(code);
}
