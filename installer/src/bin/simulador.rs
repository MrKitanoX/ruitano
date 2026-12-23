//! Instalador de mentira: mesma janela e mesma lógica, sobre a pasta indicada e um registro em arquivo.
//! simulador <pasta> [--desinstalar] [--silencioso] [--falhar passo] [--tema claro|escuro]
use nitido_setup::{install::Ctx, registry::Root, ui};
use std::{path::PathBuf, time::Duration};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let after = |a: &str| args.iter().position(|x| x == a).and_then(|i| args.get(i + 1)).cloned();
    let base = PathBuf::from(args.first().filter(|a| !a.starts_with("--")).expect("uso: simulador <pasta temporária>"));
    for d in ["Arquivos", "Menu", "AppData", "Temp"] { std::fs::create_dir_all(base.join(d)).unwrap(); }
    let hive = Root::private(&base.join("registro.dat")).unwrap();
    let ctx = Ctx {
        dir: base.join("Arquivos\\Ruitano"), menu: base.join("Menu"), appdata: base.join("AppData\\Nitido"), trash: base.join("Temp"),
        machine: hive, user: hive, shared: format!("Local\\NitidoSimulado-{}", std::process::id()), wait: Duration::from_secs(3),
        real: false, fail_at: after("--falhar"), driver: nitido_setup::payload::DRIVER,
    };
    ui::force_theme(after("--tema").as_deref());
    let mode = if args.iter().any(|a| a == "--desinstalar") { ui::Mode::Uninstall } else { ui::Mode::Install };
    std::process::exit(if args.iter().any(|a| a == "--silencioso") { ui::silent(&ctx, mode) } else { ui::run(ctx, mode) });
}
